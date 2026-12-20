//! SQLite engine configuration, schema migrations, and orphaned-job recovery.
//!
//! Port of `backend/mathmind/knowledge/db.py`:
//!
//! - every connection runs in WAL mode with `foreign_keys=ON` and a 5 s busy
//!   timeout;
//! - the six domain tables (plus the migration ledger) are created by the
//!   embedded `001_initial` migration;
//! - `uq_knowledge_dedup_version` makes repository deduplication race-safe;
//! - jobs carry PID-scoped ownership columns so a restarted process can fail
//!   only the jobs whose owners are gone.

use std::collections::HashSet;
use std::path::Path;

use rusqlite::{Connection, TransactionBehavior, params};

use crate::error::Result;
use crate::time::{now_iso, parse_iso_timestamp, unix_now_seconds};

/// Embedded migrations, applied in order and tracked in `schema_migrations`.
///
/// `002_fts5` is optional: SQLite builds without the FTS5 module skip it (see
/// [`apply_migrations`]) and search falls back to in-memory scoring.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_initial", include_str!("schema/001_initial.sql")),
    (
        crate::fts::FTS5_MIGRATION_VERSION,
        include_str!("schema/002_fts5.sql"),
    ),
];

/// Ownership columns added to `jobs` idempotently.
const JOB_OWNER_COLUMNS: &[(&str, &str)] = &[
    ("owner_pid", "INTEGER"),
    ("owner_instance", "TEXT"),
    ("heartbeat_at", "TEXT"),
];

/// A job may run for a few minutes; older heartbeats are reported as stale.
const STALE_JOB_HEARTBEAT_SECONDS: i64 = 900;

/// Name of the race-safety dedup index.
pub const KNOWLEDGE_DEDUP_INDEX: &str = "uq_knowledge_dedup_version";

/// Columns (in order) the dedup index must cover.
const KNOWLEDGE_DEDUP_INDEX_COLUMNS: [&str; 4] = [
    "structural_fingerprint",
    "canonical_form",
    "tier",
    "version",
];

/// Checkpoint the write-ahead log back into the main database file.
///
/// Connections run with `journal_mode=WAL` and the default autocheckpoint
/// (1000 pages). A long-lived server should call this on graceful shutdown (or
/// periodically) so a killed process does not leave an unbounded `-wal` file
/// (W22-K-10). The call is a no-op (and harmless) for in-memory databases.
pub fn checkpoint(conn: &Connection) -> Result<()> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_row| Ok(()))?;
    Ok(())
}

/// Apply the SQLite pragmas required on every connection.
pub fn configure_connection(conn: &Connection) -> Result<()> {
    // busy_timeout first: switching to WAL can need a lock, and without a
    // timeout SQLite would fail immediately with SQLITE_BUSY.
    conn.execute_batch(
        "PRAGMA busy_timeout=5000;
         PRAGMA foreign_keys=ON;",
    )?;
    // Switching to WAL needs an exclusive lock. A concurrent first-open can
    // hold it, and SQLite reports SQLITE_BUSY for this transition without
    // consulting the busy handler, so retry with a short backoff (W22-K-04).
    let mut last_error: Option<rusqlite::Error> = None;
    for attempt in 0..20u64 {
        match conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get::<_, String>(0)) {
            Ok(_) => return Ok(()),
            Err(error @ rusqlite::Error::SqliteFailure(inner, _))
                if inner.code == rusqlite::ErrorCode::DatabaseBusy
                    || inner.code == rusqlite::ErrorCode::DatabaseLocked =>
            {
                last_error = Some(error);
                std::thread::sleep(std::time::Duration::from_millis(10 * (attempt + 1)));
            }
            Err(error) => return Err(error.into()),
        }
    }
    match last_error {
        Some(error) => Err(error.into()),
        None => Ok(()),
    }
}

/// Open (creating parent directories for) a file-backed database.
pub fn open_database(path: impl AsRef<Path>) -> Result<Connection> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let conn = Connection::open(path)?;
    configure_connection(&conn)?;
    Ok(conn)
}

/// Open a private in-memory database.
///
/// WAL is not available for in-memory databases; SQLite silently keeps the
/// memory journal while the other pragmas still apply.
pub fn open_in_memory() -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    configure_connection(&conn)?;
    Ok(conn)
}

/// Apply every pending numbered migration inside one transaction.
///
/// Returns the versions applied by this call (empty when up to date).
///
/// The FTS5 migration is skipped (not recorded) when the SQLite build lacks
/// the FTS5 module, so full-text search falls back to in-memory scoring and
/// the migration is retried - and applied - if a later SQLite build gains
/// FTS5.
///
/// The transaction is `BEGIN IMMEDIATE` and the ledger is read inside it, so
/// two processes opening the same fresh database serialize instead of both
/// seeing "no migrations" and one failing on the ledger primary key (or on a
/// WAL read-to-write upgrade with `SQLITE_BUSY_SNAPSHOT`) (W22-K-04).
pub fn apply_migrations(conn: &mut Connection) -> Result<Vec<String>> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version TEXT PRIMARY KEY,
             applied_at TEXT NOT NULL
         );",
    )?;

    // Probed outside the write transaction: FTS5 availability is a property
    // of the SQLite build, not of the database contents.
    let fts5_available = crate::fts::fts5_available(conn);

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let applied: HashSet<String> = {
        let mut stmt = tx.prepare("SELECT version FROM schema_migrations")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<std::result::Result<_, _>>()?
    };

    let mut applied_now = Vec::new();
    for (version, sql) in MIGRATIONS {
        if applied.contains(*version) {
            continue;
        }
        if *version == crate::fts::FTS5_MIGRATION_VERSION && !fts5_available {
            continue;
        }
        tx.execute_batch(sql)?;
        // A concurrent process may have inserted the ledger row between our
        // read and this write; "already applied" is success.
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            params![version, now_iso()],
        )?;
        if inserted > 0 {
            applied_now.push((*version).to_owned());
        }
    }
    tx.commit()?;
    Ok(applied_now)
}

/// Number of knowledge rows sharing a dedup key.
///
/// The unique index can only be created when this is zero.
pub fn knowledge_dedup_duplicate_groups(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM (
             SELECT 1 FROM knowledge_items
             GROUP BY structural_fingerprint, canonical_form, tier, version
             HAVING COUNT(*) > 1
         ) AS duplicate_groups",
        [],
        |row| row.get(0),
    )?)
}

/// Columns currently covered by `index_name`, in order (empty when absent).
fn index_columns(conn: &Connection, index_name: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA index_info('{index_name}')"))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(2))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// Create the unique knowledge dedup index (idempotent, race-safe).
///
/// The repository deduplicates on `(structural_fingerprint, canonical_form,
/// tier)` and then inserts; `version` is part of the key because
/// `on_duplicate='create_version'` legitimately stores rows sharing the first
/// three columns.
///
/// Returns `true` when the index exists after the call. Pre-existing duplicate
/// groups are reported by returning `false`; they are never deleted
/// automatically. An existing index with the right name but different columns
/// is dropped and recreated instead of being trusted by name alone (W22-K-05).
pub fn ensure_knowledge_dedup_index(conn: &Connection) -> Result<bool> {
    let existing = index_columns(conn, KNOWLEDGE_DEDUP_INDEX)?;
    let matches_expected = existing.len() == KNOWLEDGE_DEDUP_INDEX_COLUMNS.len()
        && existing
            .iter()
            .zip(KNOWLEDGE_DEDUP_INDEX_COLUMNS)
            .all(|(actual, expected)| actual == expected);
    if !existing.is_empty() && !matches_expected {
        conn.execute(&format!("DROP INDEX IF EXISTS {KNOWLEDGE_DEDUP_INDEX}"), [])?;
    }

    let duplicate_groups = knowledge_dedup_duplicate_groups(conn)?;
    if duplicate_groups > 0 {
        return Ok(false);
    }
    match conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS uq_knowledge_dedup_version
         ON knowledge_items (structural_fingerprint, canonical_form, tier, version)",
        [],
    ) {
        Ok(_) => Ok(true),
        // A concurrent writer may hold the schema lock, or a duplicate may
        // have appeared between the check and the CREATE INDEX.
        Err(rusqlite::Error::SqliteFailure(inner, _))
            if inner.code == rusqlite::ErrorCode::ConstraintViolation
                || inner.code == rusqlite::ErrorCode::DatabaseBusy
                || inner.code == rusqlite::ErrorCode::DatabaseLocked =>
        {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

/// Add the jobs ownership columns to an existing database (idempotent).
pub fn ensure_job_owner_columns(conn: &Connection) -> Result<Vec<String>> {
    let existing = job_columns(conn)?;
    if existing.is_empty() {
        return Ok(Vec::new());
    }
    let mut added = Vec::new();
    for (column, sql_type) in JOB_OWNER_COLUMNS {
        if existing.contains(*column) {
            continue;
        }
        match conn.execute(
            &format!("ALTER TABLE jobs ADD COLUMN {column} {sql_type}"),
            [],
        ) {
            Ok(_) => added.push((*column).to_owned()),
            Err(error) => {
                // Another process may have added the column concurrently.
                if job_columns(conn)?.contains(*column) {
                    continue;
                }
                return Err(error.into());
            }
        }
    }
    Ok(added)
}

/// Column names currently present on `jobs`.
fn job_columns(conn: &Connection) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare("PRAGMA table_info(jobs)")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// Open a database, apply migrations, and bring operational schema up to date.
pub fn init_db(path: impl AsRef<Path>) -> Result<Connection> {
    let mut conn = open_database(path)?;
    apply_migrations(&mut conn)?;
    ensure_job_owner_columns(&conn)?;
    if !ensure_knowledge_dedup_index(&conn)? {
        let duplicates = knowledge_dedup_duplicate_groups(&conn)?;
        if duplicates > 0 {
            eprintln!(
                "warning: unique knowledge dedup index was not created because {duplicates} \
                 duplicate group(s) exist. Find them with:\n  SELECT structural_fingerprint, \
                 canonical_form, tier, version, COUNT(*) FROM knowledge_items GROUP BY 1, 2, 3, \
                 4 HAVING COUNT(*) > 1;\nthen delete or re-version the extra rows and restart."
            );
        } else {
            eprintln!(
                "warning: unique knowledge dedup index could not be created (concurrent \
                 schema lock); cross-process deduplication is not race-safe until restart."
            );
        }
    }
    Ok(conn)
}

/// Initialize an in-memory database (convenience for tests and ephemeral tools).
pub fn init_in_memory_db() -> Result<Connection> {
    let mut conn = open_in_memory()?;
    apply_migrations(&mut conn)?;
    ensure_job_owner_columns(&conn)?;
    ensure_knowledge_dedup_index(&conn)?;
    Ok(conn)
}

/// Summary of an orphan reconciliation pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Number of PENDING/RUNNING jobs marked FAILED.
    pub failed_jobs: usize,
    /// Jobs whose owner is alive but whose heartbeat is stale (left untouched).
    pub stale_live_owner_ids: Vec<String>,
}

/// Mark stale PENDING/RUNNING jobs as FAILED without clobbering live owners.
///
/// A job is orphaned when it has no recorded owner (legacy row), when its owner
/// is this same process (a previous incarnation after PID reuse), or when the
/// owning process no longer exists. A job whose owner PID is alive is never
/// failed on heartbeat age alone: a legitimate long-running job may not refresh
/// its heartbeat for more than [`STALE_JOB_HEARTBEAT_SECONDS`], and a second
/// process starting must not clobber it. Stale heartbeats on live owners are
/// only reported.
pub fn reconcile_orphaned_jobs_report(conn: &Connection) -> Result<ReconcileReport> {
    let rows: Vec<(String, Option<i64>, Option<String>)> = {
        let mut stmt = conn.prepare(
            "SELECT id, owner_pid, COALESCE(heartbeat_at, updated_at)
             FROM jobs WHERE status IN ('PENDING', 'RUNNING') ORDER BY rowid",
        )?;
        let mapped = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        mapped.collect::<std::result::Result<_, _>>()?
    };
    if rows.is_empty() {
        return Ok(ReconcileReport::default());
    }

    let current_pid = i64::from(std::process::id());
    let stale_cutoff = unix_now_seconds() - STALE_JOB_HEARTBEAT_SECONDS;
    let mut orphan_ids = Vec::new();
    let mut stale_live_owner_ids = Vec::new();
    for (job_id, owner_pid, heartbeat) in rows {
        let Some(owner) = owner_pid else {
            orphan_ids.push(job_id);
            continue;
        };
        if owner == current_pid {
            // This process owns no pre-existing job at startup, so the row is
            // from a previous incarnation (or a stale reused PID).
            orphan_ids.push(job_id);
            continue;
        }
        if !pid_is_alive(owner) {
            orphan_ids.push(job_id);
            continue;
        }
        let stale = heartbeat
            .as_deref()
            .and_then(parse_iso_timestamp)
            .is_some_and(|parsed| parsed < stale_cutoff);
        if stale {
            stale_live_owner_ids.push(job_id);
        }
    }

    if orphan_ids.is_empty() {
        return Ok(ReconcileReport {
            failed_jobs: 0,
            stale_live_owner_ids,
        });
    }

    let tx = conn.unchecked_transaction()?;
    let mut failed = 0_usize;
    {
        let mut stmt = tx.prepare(
            "UPDATE jobs SET status = 'FAILED',
                 error_text = 'Orphaned by server restart before completion',
                 updated_at = ?1
             WHERE id = ?2 AND status IN ('PENDING', 'RUNNING')",
        )?;
        let now = now_iso();
        for job_id in &orphan_ids {
            failed += stmt.execute(params![now, job_id])?;
        }
    }
    tx.commit()?;
    Ok(ReconcileReport {
        failed_jobs: failed,
        stale_live_owner_ids,
    })
}

/// Convenience wrapper returning only the number of failed jobs.
pub fn reconcile_orphaned_jobs(conn: &Connection) -> Result<usize> {
    Ok(reconcile_orphaned_jobs_report(conn)?.failed_jobs)
}

/// Whether a process with `pid` currently exists.
#[cfg(windows)]
fn pid_is_alive(pid: i64) -> bool {
    if pid <= 0 {
        return false;
    }
    let output = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output();
    match output {
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stdout);
            text.lines().any(|line| {
                line.split(',')
                    .nth(1)
                    .is_some_and(|field| field.trim().trim_matches('"') == pid.to_string())
            })
        }
        // Cannot probe: assume the owner is alive rather than clobbering it.
        Err(_) => true,
    }
}

/// Whether a process with `pid` currently exists.
#[cfg(unix)]
fn pid_is_alive(pid: i64) -> bool {
    if pid <= 0 {
        return false;
    }
    match std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .output()
    {
        Ok(output) => {
            output.status.success() || String::from_utf8_lossy(&output.stderr).contains("permitted")
        }
        Err(_) => Path::new(&format!("/proc/{pid}")).exists(),
    }
}

/// Whether a process with `pid` currently exists.
#[cfg(not(any(windows, unix)))]
fn pid_is_alive(pid: i64) -> bool {
    // No portable probe on this platform; never risk clobbering a live owner.
    pid > 0
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::time::format_iso_utc;

    fn table_names(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .unwrap();
        stmt.query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap()
    }

    fn index_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
            params![name],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
            > 0
    }

    fn insert_job(
        conn: &Connection,
        id: &str,
        status: &str,
        owner: Option<i64>,
        heartbeat: Option<&str>,
    ) {
        let now = now_iso();
        conn.execute(
            "INSERT INTO jobs (id, kind, status, progress, request_json, created_at, updated_at,
                               owner_pid, owner_instance, heartbeat_at)
             VALUES (?1, 'test', ?2, 0.0, '{}', ?3, ?3, ?4, 'inst', ?5)",
            params![id, status, now, owner, heartbeat],
        )
        .unwrap();
    }

    fn insert_item(
        conn: &Connection,
        id: &str,
        fingerprint: &str,
        version: i64,
    ) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO knowledge_items
                (id, title, domain, tier, verification_status, statement_text, canonical_form,
                 structural_fingerprint, payload_json, reproducibility_json, version,
                 created_at, updated_at)
             VALUES (?1, 't', 'd', 'CANDIDATE_KNOWLEDGE', 'CANDIDATE', 's', 'c', ?2, '{}', '{}', ?3,
                     'now', 'now')",
            params![id, fingerprint, version],
        )
        .map(|_| ())
    }

    #[test]
    fn in_memory_database_has_pragmas_migrations_and_indexes() {
        let conn = init_in_memory_db().unwrap();
        assert_eq!(
            conn.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            5000
        );
        let tables = table_names(&conn);
        for expected in [
            "experiments",
            "jobs",
            "knowledge_dependencies",
            "knowledge_items",
            "operator_executions",
            "schema_migrations",
            "verification_artifacts",
        ] {
            assert!(
                tables.iter().any(|t| t == expected),
                "missing {expected}: {tables:?}"
            );
        }
        assert!(index_exists(&conn, "uq_knowledge_dedup_version"));
        assert!(index_exists(&conn, "idx_knowledge_dedup"));
        assert!(index_exists(&conn, "idx_dep_source"));
        assert!(index_exists(&conn, "idx_jobs_status"));
        if crate::fts::fts5_available(&conn) {
            assert!(
                tables.iter().any(|t| t == crate::fts::FTS5_TABLE),
                "missing {}: {tables:?}",
                crate::fts::FTS5_TABLE
            );
        }

        let columns = job_columns(&conn).unwrap();
        for column in ["owner_pid", "owner_instance", "heartbeat_at"] {
            assert!(columns.contains(column), "missing {column}");
        }
    }

    #[test]
    fn file_database_uses_wal_mode() {
        let dir = tempdir().unwrap();
        let conn = init_db(dir.path().join("nested").join("knowledge.db")).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
    }

    #[test]
    fn migrations_are_idempotent() {
        let dir = tempdir().unwrap();
        let mut conn = open_database(dir.path().join("k.db")).unwrap();
        let probe = open_in_memory().unwrap();
        let mut expected = vec!["001_initial"];
        if crate::fts::fts5_available(&probe) {
            expected.push(crate::fts::FTS5_MIGRATION_VERSION);
        }
        let expected_len = expected.len();
        assert_eq!(apply_migrations(&mut conn).unwrap(), expected);
        assert!(apply_migrations(&mut conn).unwrap().is_empty());
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            i64::try_from(expected_len).unwrap()
        );
    }

    #[test]
    fn foreign_keys_are_enforced() {
        let conn = init_in_memory_db().unwrap();
        let error = conn
            .execute(
                "INSERT INTO knowledge_dependencies
                    (id, source_id, target_id, relation_type, metadata_json, created_at)
                 VALUES ('kd_x', 'missing-a', 'missing-b', 'DEPENDS_ON', '{}', 'now')",
                [],
            )
            .unwrap_err();
        assert!(matches!(error, rusqlite::Error::SqliteFailure(_, _)));
    }

    #[test]
    fn dedup_index_rejects_duplicate_fingerprint_canonical_tier_version() {
        let conn = init_in_memory_db().unwrap();
        insert_item(&conn, "k1", "fp", 1).unwrap();
        // Different version is allowed by the index.
        insert_item(&conn, "k2", "fp", 2).unwrap();
        let error = insert_item(&conn, "k3", "fp", 1).unwrap_err();
        match error {
            rusqlite::Error::SqliteFailure(inner, _) => {
                assert_eq!(
                    inner.extended_code.get(),
                    rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                );
            }
            other => panic!("expected unique constraint violation, got {other:?}"),
        }
    }

    #[test]
    fn dedup_index_is_not_created_when_duplicates_already_exist() {
        let mut conn = open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();
        insert_item(&conn, "k1", "fp", 1).unwrap();
        insert_item(&conn, "k2", "fp", 1).unwrap();
        assert!(!ensure_knowledge_dedup_index(&conn).unwrap());

        conn.execute("DELETE FROM knowledge_items WHERE id='k2'", [])
            .unwrap();
        assert!(ensure_knowledge_dedup_index(&conn).unwrap());
    }

    #[test]
    fn dedup_index_with_the_wrong_definition_is_recreated() {
        let mut conn = open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();
        // An index with the expected name but different columns must not be
        // trusted by name alone.
        conn.execute(
            "CREATE INDEX uq_knowledge_dedup_version ON knowledge_items (canonical_form)",
            [],
        )
        .unwrap();
        assert_eq!(
            index_columns(&conn, KNOWLEDGE_DEDUP_INDEX).unwrap(),
            vec!["canonical_form".to_owned()]
        );

        assert!(ensure_knowledge_dedup_index(&conn).unwrap());
        assert_eq!(
            index_columns(&conn, KNOWLEDGE_DEDUP_INDEX).unwrap(),
            KNOWLEDGE_DEDUP_INDEX_COLUMNS
                .iter()
                .map(|column| (*column).to_owned())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn concurrent_first_open_applies_migrations_once() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("race.db");
        let probe = open_in_memory().unwrap();
        let expected_total = if crate::fts::fts5_available(&probe) {
            MIGRATIONS.len()
        } else {
            1
        };
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let path = path.clone();
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let mut conn = open_database(&path).unwrap();
                    barrier.wait();
                    apply_migrations(&mut conn).unwrap().len()
                })
            })
            .collect();
        let total: usize = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .sum();
        // Exactly one process applied each migration; the other saw it as done.
        assert_eq!(total, expected_total);

        let conn = open_database(&path).unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            i64::try_from(expected_total).unwrap()
        );
    }

    #[test]
    fn checkpoint_succeeds_on_file_and_memory_databases() {
        let dir = tempdir().unwrap();
        let conn = init_db(dir.path().join("checkpoint.db")).unwrap();
        insert_item(&conn, "k1", "fp", 1).unwrap();
        checkpoint(&conn).unwrap();

        let memory = init_in_memory_db().unwrap();
        checkpoint(&memory).unwrap();
    }

    #[test]
    fn owner_columns_are_added_to_legacy_databases() {
        let mut conn = open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();
        // Simulate a legacy jobs table without ownership columns.
        conn.execute_batch(
            "DROP TABLE jobs;
             CREATE TABLE jobs (
                 id TEXT PRIMARY KEY, kind TEXT NOT NULL, status TEXT NOT NULL,
                 progress REAL NOT NULL DEFAULT 0.0, request_json TEXT NOT NULL DEFAULT '{}',
                 result_json TEXT, error_text TEXT, created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL);",
        )
        .unwrap();
        let added = ensure_job_owner_columns(&conn).unwrap();
        assert_eq!(added, vec!["owner_pid", "owner_instance", "heartbeat_at"]);
        assert!(ensure_job_owner_columns(&conn).unwrap().is_empty());
    }

    #[test]
    fn pid_probe_distinguishes_live_and_dead_processes() {
        assert!(pid_is_alive(i64::from(std::process::id())));
        assert!(!pid_is_alive(0));
        assert!(!pid_is_alive(-5));
        // PIDs are platform-bounded; this one is far outside any real range.
        assert!(!pid_is_alive(999_999_999));
    }

    #[test]
    fn reconcile_fails_only_orphaned_jobs() {
        let conn = init_in_memory_db().unwrap();
        let me = i64::from(std::process::id());
        insert_job(&conn, "own-current", "RUNNING", Some(me), None);
        insert_job(&conn, "owner-dead", "PENDING", Some(999_999_999), None);
        insert_job(&conn, "owner-missing", "RUNNING", None, None);
        insert_job(&conn, "already-done", "COMPLETED", Some(999_999_999), None);

        let report = reconcile_orphaned_jobs_report(&conn).unwrap();
        assert_eq!(report.failed_jobs, 3);
        assert!(report.stale_live_owner_ids.is_empty());

        let status = |id: &str| -> String {
            conn.query_row("SELECT status FROM jobs WHERE id=?1", params![id], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert_eq!(status("own-current"), "FAILED");
        assert_eq!(status("owner-dead"), "FAILED");
        assert_eq!(status("owner-missing"), "FAILED");
        assert_eq!(status("already-done"), "COMPLETED");
        let error_text: String = conn
            .query_row(
                "SELECT error_text FROM jobs WHERE id='owner-dead'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(error_text.contains("Orphaned"));

        // A second pass is a no-op.
        assert_eq!(reconcile_orphaned_jobs(&conn).unwrap(), 0);
    }

    #[test]
    fn reconcile_leaves_live_owner_with_stale_heartbeat_untouched() {
        let conn = init_in_memory_db().unwrap();
        // Spawn a short-lived child we know is alive, then treat it as owner.
        let program = if cfg!(windows) { "cmd" } else { "sleep" };
        let arguments: &[&str] = if cfg!(windows) {
            &["/C", "ping -n 6 127.0.0.1 > NUL"]
        } else {
            &["5"]
        };
        let mut child = std::process::Command::new(program)
            .args(arguments)
            .spawn()
            .unwrap();
        let child_pid = i64::from(child.id());
        let old = format_iso_utc(unix_now_seconds() - 10_000, 0);
        insert_job(&conn, "live-owner", "RUNNING", Some(child_pid), Some(&old));

        let report = reconcile_orphaned_jobs_report(&conn).unwrap();
        assert_eq!(report.failed_jobs, 0);
        assert_eq!(report.stale_live_owner_ids, vec!["live-owner"]);
        let status: String = conn
            .query_row("SELECT status FROM jobs WHERE id='live-owner'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(status, "RUNNING");

        let _ = child.kill();
        let _ = child.wait();
    }
}
