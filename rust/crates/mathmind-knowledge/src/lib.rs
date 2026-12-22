//! MathMind knowledge layer.
//!
//! Persistent, tiered knowledge memory backed by SQLite (`rusqlite`, bundled
//! engine) with strict anti-conflation between the four epistemic tiers,
//! race-safe deduplication/versioning, cycle-guarded dependency DAG traversal,
//! hybrid structural/feature/token/text search (with an optional FTS5
//! full-text index), checksummed and optionally HMAC-signed export/import, and
//! CRUD for verification artifacts, experiments, operator executions, and
//! asynchronous jobs.
//!
//! This crate is the Rust port of `backend/mathmind/knowledge/`:
//!
//! - [`db`] mirrors `db.py` (pragmas, migrations, dedup index, orphan recovery);
//! - [`similarity`] mirrors `similarity.py`;
//! - [`repository`] mirrors `repository.py`;
//! - [`dto`] adds the knowledge-local DTOs from `mathmind.core.schemas`.

mod ids;

pub mod canonical;
pub mod db;
pub mod dto;
pub mod error;
pub mod fts;
pub mod hmac;
pub mod repository;
pub mod similarity;
pub mod time;

pub use db::{
    KNOWLEDGE_DEDUP_INDEX, ReconcileReport, apply_migrations, checkpoint, configure_connection,
    ensure_job_owner_columns, ensure_knowledge_dedup_index, init_db, init_in_memory_db,
    knowledge_dedup_duplicate_groups, open_database, open_in_memory, reconcile_orphaned_jobs,
    reconcile_orphaned_jobs_report,
};
pub use dto::{
    ExperimentRecordDTO, FeatureMap, JobStatus, JobStatusResponse, KnowledgeDependencyEdge,
    KnowledgeExportBundle, KnowledgeGraphResponse, KnowledgeImportResponse, KnowledgeSearchMatch,
    KnowledgeSearchRequest, KnowledgeSearchResponse, NewExperiment, NewOperatorExecution,
    OperatorExecutionAggregate, OperatorExecutionDTO, PruneReport,
};
pub use error::{KnowledgeError, Result};
pub use fts::{
    FTS5_MIGRATION_VERSION, FTS5_TABLE, escape_fts5_query, fts_index_available, fts5_available,
};
pub use hmac::{constant_time_eq, decode_sha256_hex, hmac_sha256, hmac_sha256_hex};
pub use repository::{
    ContradictionGroup, ContradictionReport, DuplicateGroup, KnowledgeRepository, LeanVerifier,
    StaleDependent, compute_bundle_checksum, statement_matches_claim,
};
pub use similarity::{
    HybridScoreInput, compute_hybrid_score, compute_structural_fingerprint, cosine_similarity,
    extract_ast_tokens, extract_feature_vector, jaccard_similarity, text_similarity,
};
