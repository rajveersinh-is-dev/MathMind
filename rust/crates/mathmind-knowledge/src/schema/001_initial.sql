-- MathMind Initial SQLite Schema (001_initial)
-- Mirrors backend/mathmind/knowledge/migrations/001_initial.sql exactly.

CREATE TABLE IF NOT EXISTS schema_migrations (
    version TEXT PRIMARY KEY,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS verification_artifacts (
    id TEXT PRIMARY KEY,
    knowledge_item_id TEXT,
    backend TEXT NOT NULL,
    theorem_name TEXT NOT NULL,
    expected_statement TEXT NOT NULL,
    exit_code INTEGER NOT NULL,
    stdout TEXT NOT NULL,
    stderr TEXT NOT NULL,
    has_sorry INTEGER NOT NULL DEFAULT 0,
    forbidden_constructs_json TEXT NOT NULL DEFAULT '[]',
    axioms_used_json TEXT NOT NULL DEFAULT '[]',
    unintended_axioms_json TEXT NOT NULL DEFAULT '[]',
    statement_matched INTEGER NOT NULL DEFAULT 0,
    verified INTEGER NOT NULL DEFAULT 0,
    environment_json TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS knowledge_items (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    domain TEXT NOT NULL,
    tier TEXT NOT NULL,
    verification_status TEXT NOT NULL,
    statement_text TEXT NOT NULL,
    canonical_form TEXT NOT NULL,
    structural_fingerprint TEXT NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}',
    reproducibility_json TEXT NOT NULL,
    verification_artifact_id TEXT REFERENCES verification_artifacts(id) ON DELETE SET NULL,
    version INTEGER NOT NULL DEFAULT 1,
    parent_version_id TEXT REFERENCES knowledge_items(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_knowledge_dedup
    ON knowledge_items (structural_fingerprint, canonical_form, tier);
CREATE INDEX IF NOT EXISTS idx_knowledge_domain
    ON knowledge_items (domain);
CREATE INDEX IF NOT EXISTS idx_knowledge_tier
    ON knowledge_items (tier);
CREATE INDEX IF NOT EXISTS idx_knowledge_status
    ON knowledge_items (verification_status);

CREATE TABLE IF NOT EXISTS knowledge_dependencies (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES knowledge_items(id) ON DELETE CASCADE,
    target_id TEXT NOT NULL REFERENCES knowledge_items(id) ON DELETE CASCADE,
    relation_type TEXT NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_dep_source ON knowledge_dependencies (source_id);
CREATE INDEX IF NOT EXISTS idx_dep_target ON knowledge_dependencies (target_id);

CREATE TABLE IF NOT EXISTS experiments (
    id TEXT PRIMARY KEY,
    experiment_type TEXT NOT NULL,
    expression TEXT NOT NULL,
    parameters_json TEXT NOT NULL DEFAULT '{}',
    predicate TEXT,
    seed INTEGER,
    verification_status TEXT NOT NULL,
    summary_json TEXT NOT NULL DEFAULT '{}',
    reproducibility_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_experiments_created ON experiments (created_at);

CREATE TABLE IF NOT EXISTS operator_executions (
    id TEXT PRIMARY KEY,
    operator_name TEXT NOT NULL,
    problem_class TEXT NOT NULL,
    verification_status TEXT NOT NULL,
    success INTEGER NOT NULL DEFAULT 0,
    verified_yield INTEGER NOT NULL DEFAULT 0,
    refuted INTEGER NOT NULL DEFAULT 0,
    duration_ms REAL NOT NULL DEFAULT 0.0,
    cost_score REAL NOT NULL DEFAULT 0.0,
    input_summary TEXT NOT NULL DEFAULT '',
    reproducibility_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_op_exec_group
    ON operator_executions (operator_name, problem_class);

CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    progress REAL NOT NULL DEFAULT 0.0,
    request_json TEXT NOT NULL DEFAULT '{}',
    result_json TEXT,
    error_text TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_jobs_status ON jobs (status);
