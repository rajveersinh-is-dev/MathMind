//! SQLite FTS5 full-text search pushdown (W22-K-06).
//!
//! [`FTS5_TABLE`] is an external-content FTS5 table over `knowledge_items`,
//! created by the idempotent `002_fts5` migration and kept in sync by SQL
//! triggers. Everything here degrades gracefully: when the SQLite build lacks
//! the FTS5 module (or the migration has not been applied) callers fall back
//! to the in-memory hybrid scoring path in
//! [`crate::KnowledgeRepository::search_knowledge`].

use std::collections::HashSet;

use rusqlite::Connection;

/// Name of the FTS5 virtual table.
pub const FTS5_TABLE: &str = "knowledge_items_fts";

/// Version string of the FTS5 migration.
pub const FTS5_MIGRATION_VERSION: &str = "002_fts5";

/// Whether this SQLite build provides the FTS5 module.
///
/// Probed with a scratch table in the temporary schema, so the answer does not
/// depend on whether the knowledge database already has its FTS index.
pub fn fts5_available(conn: &Connection) -> bool {
    let created = conn
        .execute_batch("CREATE VIRTUAL TABLE IF NOT EXISTS temp.__fts5_probe USING fts5(x)")
        .is_ok();
    let _ = conn.execute_batch("DROP TABLE IF EXISTS temp.__fts5_probe");
    created
}

/// Whether FTS5 is available *and* the `knowledge_items_fts` index exists.
///
/// Probed by preparing a trivial statement against the virtual table: this is
/// O(1) and avoids per-search DDL, and it fails (rather than panicking) when
/// either the table or the FTS5 module is missing.
pub fn fts_index_available(conn: &Connection) -> bool {
    conn.prepare("SELECT rowid FROM knowledge_items_fts LIMIT 1")
        .is_ok()
}

/// Escape free text into a safe FTS5 `MATCH` expression.
///
/// The query is split into alphanumeric term runs (the separators used by the
/// FTS5 `unicode61` tokenizer), every term is double-quoted, and the terms are
/// joined with `OR`. Quoting is FTS5's only escape mechanism (embedded quotes
/// are doubled), so user input can never inject FTS5 operators such as
/// `NEAR`, `*`, column filters, or unbalanced parentheses.
///
/// `OR` keeps the candidate set a superset of the rows sharing at least one
/// word with the query; callers re-rank the candidates with the full hybrid
/// score. Returns `None` when the query has no indexable term (for example
/// punctuation only), in which case FTS filtering must not be used.
pub fn escape_fts5_query(query: &str) -> Option<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for term in query.split(|ch: char| !ch.is_alphanumeric()) {
        if term.is_empty() {
            continue;
        }
        let folded = term.to_lowercase();
        if !seen.insert(folded) {
            continue;
        }
        // Terms come from an alphanumeric split, so they cannot contain a
        // quote; doubling is kept as a defensive guarantee.
        terms.push(format!("\"{}\"", term.replace('"', "\"\"")));
    }
    (!terms.is_empty()).then(|| terms.join(" OR "))
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::db::{MIGRATIONS, apply_migrations, init_in_memory_db, open_in_memory};

    fn insert_item(conn: &Connection, id: &str, title: &str, statement: &str, canonical: &str) {
        conn.execute(
            "INSERT INTO knowledge_items
                (id, title, domain, tier, verification_status, statement_text, canonical_form,
                 structural_fingerprint, payload_json, reproducibility_json, version,
                 created_at, updated_at)
             VALUES (?1, ?2, 'd', 'CANDIDATE_KNOWLEDGE', 'CANDIDATE', ?3, ?4, ?1, '{}', '{}', 1,
                     'now', 'now')",
            params![id, title, statement, canonical],
        )
        .unwrap();
    }

    /// Matching item ids, best bm25 first (title weighted above the text columns).
    fn ranked_ids(conn: &Connection, match_expr: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(
                "SELECT ki.id FROM knowledge_items_fts
                 JOIN knowledge_items ki ON ki.rowid = knowledge_items_fts.rowid
                 WHERE knowledge_items_fts MATCH ?1
                 ORDER BY bm25(knowledge_items_fts, 5.0, 1.0, 1.0)",
            )
            .unwrap();
        stmt.query_map([match_expr], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    #[test]
    fn query_escaping_quotes_terms_and_strips_syntax() {
        assert_eq!(
            escape_fts5_query("sin(x)^2 + cos(x)^2"),
            Some("\"sin\" OR \"x\" OR \"2\" OR \"cos\"".to_owned())
        );
        // FTS5 operators and quotes are neutralized as plain quoted terms.
        assert_eq!(
            escape_fts5_query("title:foo NEAR(bar*) \"baz\""),
            Some("\"title\" OR \"foo\" OR \"NEAR\" OR \"bar\" OR \"baz\"".to_owned())
        );
        assert_eq!(escape_fts5_query("café"), Some("\"café\"".to_owned()));
        assert_eq!(escape_fts5_query("   "), None);
        assert_eq!(escape_fts5_query("+-*/^()[]=<>"), None);
    }

    #[test]
    fn index_tracks_insert_update_and_delete() {
        let conn = init_in_memory_db().unwrap();
        if !fts_index_available(&conn) {
            return;
        }
        insert_item(
            &conn,
            "ki_1",
            "spectral theorem",
            "unrelated statement",
            "unrelated",
        );
        let spectral = escape_fts5_query("spectral").unwrap();
        assert_eq!(ranked_ids(&conn, &spectral), vec!["ki_1"]);

        // UPDATE keeps the index in sync: the old term disappears, the new one
        // appears.
        conn.execute(
            "UPDATE knowledge_items SET title = 'renamed topic' WHERE id = 'ki_1'",
            [],
        )
        .unwrap();
        assert!(ranked_ids(&conn, &spectral).is_empty());
        assert_eq!(
            ranked_ids(&conn, &escape_fts5_query("renamed").unwrap()),
            vec!["ki_1"]
        );

        // DELETE removes the indexed row as well.
        conn.execute("DELETE FROM knowledge_items WHERE id = 'ki_1'", [])
            .unwrap();
        assert!(ranked_ids(&conn, &escape_fts5_query("renamed").unwrap()).is_empty());
    }

    #[test]
    fn bm25_ranks_title_matches_above_statement_matches() {
        let conn = init_in_memory_db().unwrap();
        if !fts_index_available(&conn) {
            return;
        }
        insert_item(
            &conn,
            "ki_title",
            "eigenvalue decomposition",
            "nothing here",
            "nothing",
        );
        insert_item(
            &conn,
            "ki_statement",
            "misc",
            "eigenvalue bound for a long rambling statement with many extra filler words \
             that make this document much longer and therefore rank worse",
            "misc",
        );
        assert_eq!(
            ranked_ids(&conn, &escape_fts5_query("eigenvalue").unwrap()),
            vec!["ki_title", "ki_statement"]
        );
    }

    #[test]
    fn migration_backfills_existing_rows_and_is_idempotent() {
        let mut conn = open_in_memory().unwrap();
        if !fts5_available(&conn) {
            return;
        }
        // Simulate a database created before the FTS5 migration existed.
        conn.execute_batch(MIGRATIONS[0].1).unwrap();
        conn.execute_batch("INSERT INTO schema_migrations VALUES ('001_initial', 'now');")
            .unwrap();
        insert_item(&conn, "ki_old", "legacy item", "legacy statement", "legacy");
        assert!(!fts_index_available(&conn));

        let applied = apply_migrations(&mut conn).unwrap();
        assert_eq!(applied, vec![FTS5_MIGRATION_VERSION.to_owned()]);
        assert!(fts_index_available(&conn));
        // The pre-existing row was backfilled.
        assert_eq!(
            ranked_ids(&conn, &escape_fts5_query("legacy").unwrap()),
            vec!["ki_old"]
        );

        // Re-running the migration SQL repairs instead of failing.
        conn.execute_batch(MIGRATIONS[1].1).unwrap();
        assert_eq!(
            ranked_ids(&conn, &escape_fts5_query("legacy").unwrap()),
            vec!["ki_old"]
        );
    }
}
