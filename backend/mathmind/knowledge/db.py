"""SQLite engine configuration, WAL/FK pragmas, SQL migration runner, and orphan job recovery."""

from __future__ import annotations

import logging
import os
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any

from sqlalchemy import Engine, bindparam, create_engine, event, text
from sqlalchemy.exc import IntegrityError, OperationalError
from sqlalchemy.orm import Session, sessionmaker

from mathmind.core.config import get_settings
from mathmind.core.reproducibility import utc_now_iso

_LOGGER = logging.getLogger(__name__)

MIGRATIONS_DIR = Path(__file__).resolve().parent / "migrations"

# Ownership columns are additive operational metadata for the jobs table.
# They are applied to existing databases idempotently at startup.
_JOB_OWNER_COLUMNS: tuple[tuple[str, str], ...] = (
    ("owner_pid", "INTEGER"),
    ("owner_instance", "TEXT"),
    ("heartbeat_at", "TEXT"),
)

# A job may run for at most a few minutes; anything older than this is stale
# even if its recorded PID has since been reused by an unrelated process.
_STALE_JOB_HEARTBEAT_S = 900.0


@event.listens_for(Engine, "connect")
def _configure_sqlite_pragmas(dbapi_connection: Any, _connection_record: Any) -> None:
    """Enforce WAL mode, foreign keys, and busy timeout on every SQLite connection."""
    cursor = dbapi_connection.cursor()
    try:
        cursor.execute("PRAGMA journal_mode=WAL;")
        cursor.execute("PRAGMA foreign_keys=ON;")
        cursor.execute("PRAGMA busy_timeout=5000;")
    finally:
        cursor.close()


def create_sqlite_engine(db_path: Path | str | None = None) -> Engine:
    """Create a SQLAlchemy Engine pointing at the specified or configured SQLite database."""
    if db_path is None:
        resolved = get_settings().db_path.resolve()
    else:
        resolved = Path(db_path).resolve()
    resolved.parent.mkdir(parents=True, exist_ok=True)
    url = f"sqlite:///{resolved.as_posix()}"
    return create_engine(
        url,
        future=True,
        connect_args={"check_same_thread": False},
    )


def create_session_factory(engine: Engine) -> sessionmaker[Session]:
    """Return a SQLAlchemy 2.x sessionmaker bound to ``engine``."""
    return sessionmaker(bind=engine, autoflush=False, expire_on_commit=False)


def apply_migrations(engine: Engine, migrations_dir: Path | None = None) -> list[str]:
    """Apply all pending numbered SQL migration scripts idempotently."""
    mig_dir = migrations_dir or MIGRATIONS_DIR
    sql_files = sorted(mig_dir.glob("*.sql"))
    applied_now: list[str] = []

    with engine.begin() as conn:
        conn.execute(
            text(
                "CREATE TABLE IF NOT EXISTS schema_migrations ("
                "version TEXT PRIMARY KEY, "
                "applied_at TEXT NOT NULL)"
            )
        )
        existing_rows = conn.execute(
            text("SELECT version FROM schema_migrations")
        ).fetchall()
        applied_versions = {row[0] for row in existing_rows}

        for sql_file in sql_files:
            version = sql_file.stem
            if version in applied_versions:
                continue
            raw_sql = sql_file.read_text(encoding="utf-8")
            # Execute statements safely via DBAPI executescript on the raw connection
            raw_conn = conn.connection
            raw_conn.executescript(raw_sql)
            conn.execute(
                text(
                    "INSERT INTO schema_migrations (version, applied_at) VALUES (:v, :ts)"
                ),
                {"v": version, "ts": utc_now_iso()},
            )
            applied_now.append(version)

    return applied_now


def init_db(db_path: Path | str | None = None) -> tuple[Engine, sessionmaker[Session]]:
    """Create SQLite engine, apply pending SQL migrations, and return (engine, session_factory)."""
    engine = create_sqlite_engine(db_path)
    apply_migrations(engine)
    ensure_job_owner_columns(engine)
    ensure_knowledge_dedup_index(engine)
    return engine, create_session_factory(engine)


def ensure_knowledge_dedup_index(engine: Engine) -> bool:
    """Create the unique knowledge dedup index (idempotent, race-safe).

    The repository deduplicates on ``(structural_fingerprint, canonical_form,
    tier)`` and then inserts; without a database constraint two concurrent
    creates can both pass the check and store duplicates. ``version`` is part
    of the key because ``on_duplicate='create_version'`` legitimately inserts
    rows sharing the first three columns.

    Returns True when the index exists after the call. Pre-existing duplicate
    rows (left by older check-then-insert races) are reported, never deleted
    automatically.
    """
    try:
        with engine.begin() as conn:
            duplicate_groups = conn.execute(
                text(
                    "SELECT COUNT(*) FROM ("
                    "  SELECT 1 FROM knowledge_items"
                    "  GROUP BY structural_fingerprint, canonical_form, tier, version"
                    "  HAVING COUNT(*) > 1"
                    ") AS duplicate_groups"
                )
            ).scalar_one()
            if duplicate_groups:
                _LOGGER.warning(
                    "knowledge_items contains %d duplicate "
                    "fingerprint/canonical/tier/version group(s); unique dedup "
                    "index not created until they are resolved.",
                    int(duplicate_groups),
                )
                return False
            conn.execute(
                text(
                    "CREATE UNIQUE INDEX IF NOT EXISTS uq_knowledge_dedup_version "
                    "ON knowledge_items "
                    "(structural_fingerprint, canonical_form, tier, version)"
                )
            )
    except (OperationalError, IntegrityError) as exc:
        # A concurrent process may be writing, or a duplicate may have been
        # inserted between the check above and the CREATE INDEX.
        _LOGGER.warning("Could not create knowledge dedup unique index: %s", exc)
        return False
    return True


def ensure_job_owner_columns(engine: Engine) -> list[str]:
    """Add jobs ownership columns to an existing database (idempotent, race-safe)."""
    added: list[str] = []
    with engine.connect() as conn:
        existing = {row[1] for row in conn.execute(text("PRAGMA table_info(jobs)"))}
    if not existing:
        return added
    for column, sql_type in _JOB_OWNER_COLUMNS:
        if column in existing:
            continue
        try:
            with engine.begin() as conn:
                conn.execute(
                    text(f"ALTER TABLE jobs ADD COLUMN {column} {sql_type}")
                )
            added.append(column)
            existing.add(column)
        except OperationalError:
            # Another process may have added the column concurrently.
            with engine.connect() as conn:
                refreshed = {
                    row[1] for row in conn.execute(text("PRAGMA table_info(jobs)"))
                }
            if column not in refreshed:
                raise
            existing.add(column)
    return added


def _pid_is_alive(pid: int) -> bool:
    """Return True if a process with ``pid`` currently exists."""
    if pid <= 0:
        return False
    if sys.platform == "win32":
        import ctypes
        from ctypes import wintypes

        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
        kernel32.OpenProcess.restype = wintypes.HANDLE
        kernel32.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
        kernel32.WaitForSingleObject.restype = wintypes.DWORD
        kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
        kernel32.CloseHandle.restype = wintypes.BOOL

        process_query_limited_information = 0x1000
        synchronize = 0x00100000
        wait_timeout = 0x102
        error_access_denied = 5

        handle = kernel32.OpenProcess(
            process_query_limited_information | synchronize, False, int(pid)
        )
        if not handle:
            # Access denied means the process exists under another account.
            return ctypes.get_last_error() == error_access_denied
        try:
            return kernel32.WaitForSingleObject(handle, 0) == wait_timeout
        finally:
            kernel32.CloseHandle(handle)
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def _parse_heartbeat(value: Any) -> datetime | None:
    """Parse a stored heartbeat timestamp into an aware UTC datetime."""
    if not value:
        return None
    try:
        heartbeat = datetime.fromisoformat(str(value))
    except ValueError:
        return None
    if heartbeat.tzinfo is None:
        heartbeat = heartbeat.replace(tzinfo=timezone.utc)
    return heartbeat


def reconcile_orphaned_jobs(session: Session) -> int:
    """Mark stale PENDING/RUNNING jobs as FAILED without clobbering live owners.

    A job is treated as orphaned when it has no recorded owner (legacy row),
    when its owner is this same process (a previous incarnation after PID
    reuse), or when the owning process no longer exists. A job whose owner
    PID is alive is never failed on heartbeat age alone: a legitimate
    long-running job (Lean import, multi-step orchestration) may not refresh
    its heartbeat for more than ``_STALE_JOB_HEARTBEAT_S``, and a second
    API/MCP process starting must not clobber it. A stale heartbeat on a live
    owner is only logged.
    """
    rows = session.execute(
        text(
            "SELECT id, owner_pid, COALESCE(heartbeat_at, updated_at) "
            "FROM jobs WHERE status IN ('PENDING', 'RUNNING')"
        )
    ).fetchall()
    if not rows:
        return 0

    current_pid = os.getpid()
    stale_cutoff = datetime.now(timezone.utc) - timedelta(
        seconds=_STALE_JOB_HEARTBEAT_S
    )
    orphan_ids: list[str] = []
    for job_id, owner_pid, heartbeat in rows:
        if owner_pid is None:
            orphan_ids.append(str(job_id))
            continue
        owner = int(owner_pid)
        if owner == current_pid:
            # This process owns no pre-existing job at startup, so the row is
            # from a previous incarnation (or a stale reused PID).
            orphan_ids.append(str(job_id))
            continue
        if not _pid_is_alive(owner):
            orphan_ids.append(str(job_id))
            continue
        parsed_heartbeat = _parse_heartbeat(heartbeat)
        if parsed_heartbeat is not None and parsed_heartbeat < stale_cutoff:
            _LOGGER.warning(
                "Job %s is owned by live PID %d but its heartbeat is older "
                "than %ss; leaving it untouched.",
                job_id,
                owner,
                int(_STALE_JOB_HEARTBEAT_S),
            )

    if not orphan_ids:
        return 0

    result = session.execute(
        text(
            "UPDATE jobs "
            "SET status = 'FAILED', "
            "    error_text = 'Orphaned by server restart before completion', "
            "    updated_at = :now "
            "WHERE id IN :ids AND status IN ('PENDING', 'RUNNING')"
        ).bindparams(bindparam("ids", expanding=True)),
        {"now": utc_now_iso(), "ids": orphan_ids},
    )
    session.commit()
    return int(result.rowcount or 0)
