-- MathMind FTS5 full-text search index (002_fts5, W22-K-06).
--
-- External-content FTS5 table over knowledge_items: the virtual table stores
-- only the tokenized index, the knowledge_items columns stay authoritative.
-- Triggers keep the index in sync on INSERT/UPDATE/DELETE, and the final
-- 'rebuild' command backfills rows that existed before this migration (or
-- repairs a partially created index). Every statement is idempotent, so a
-- database that already has the virtual table but no ledger row is repaired
-- instead of broken.

CREATE VIRTUAL TABLE IF NOT EXISTS knowledge_items_fts USING fts5(
    title,
    statement_text,
    canonical_form,
    content = 'knowledge_items',
    content_rowid = 'rowid',
    tokenize = 'unicode61'
);

CREATE TRIGGER IF NOT EXISTS knowledge_items_fts_ai AFTER INSERT ON knowledge_items BEGIN
    INSERT INTO knowledge_items_fts (rowid, title, statement_text, canonical_form)
    VALUES (new.rowid, new.title, new.statement_text, new.canonical_form);
END;

CREATE TRIGGER IF NOT EXISTS knowledge_items_fts_ad AFTER DELETE ON knowledge_items BEGIN
    INSERT INTO knowledge_items_fts
        (knowledge_items_fts, rowid, title, statement_text, canonical_form)
    VALUES ('delete', old.rowid, old.title, old.statement_text, old.canonical_form);
END;

CREATE TRIGGER IF NOT EXISTS knowledge_items_fts_au AFTER UPDATE ON knowledge_items BEGIN
    INSERT INTO knowledge_items_fts
        (knowledge_items_fts, rowid, title, statement_text, canonical_form)
    VALUES ('delete', old.rowid, old.title, old.statement_text, old.canonical_form);
    INSERT INTO knowledge_items_fts (rowid, title, statement_text, canonical_form)
    VALUES (new.rowid, new.title, new.statement_text, new.canonical_form);
END;

-- Backfill / repair: rebuild the whole index from the content table.
INSERT INTO knowledge_items_fts (knowledge_items_fts) VALUES ('rebuild');
