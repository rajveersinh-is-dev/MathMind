"""Persistent mathematical knowledge system (SQLite + SQLAlchemy 2.x + similarity retrieval)."""

from mathmind.knowledge.db import (
    apply_migrations,
    create_session_factory,
    create_sqlite_engine,
    init_db,
    reconcile_orphaned_jobs,
)
from mathmind.knowledge.models import (
    Base,
    ExperimentModel,
    JobModel,
    KnowledgeDependencyModel,
    KnowledgeItemModel,
    OperatorExecutionModel,
    SchemaMigrationModel,
    VerificationArtifactModel,
)
from mathmind.knowledge.repository import KnowledgeRepository, compute_bundle_checksum
from mathmind.knowledge.similarity import (
    compute_hybrid_score,
    compute_structural_fingerprint,
    cosine_similarity,
    extract_ast_tokens,
    extract_feature_vector,
    jaccard_similarity,
    text_similarity,
)

__all__ = [
    "Base",
    "ExperimentModel",
    "JobModel",
    "KnowledgeDependencyModel",
    "KnowledgeItemModel",
    "KnowledgeRepository",
    "OperatorExecutionModel",
    "SchemaMigrationModel",
    "VerificationArtifactModel",
    "apply_migrations",
    "compute_bundle_checksum",
    "compute_hybrid_score",
    "compute_structural_fingerprint",
    "cosine_similarity",
    "create_session_factory",
    "create_sqlite_engine",
    "extract_ast_tokens",
    "extract_feature_vector",
    "init_db",
    "jaccard_similarity",
    "reconcile_orphaned_jobs",
    "text_similarity",
]
