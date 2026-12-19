"""SQLAlchemy 2.x ORM models for MathMind's persistent knowledge and execution memory."""

from __future__ import annotations

from sqlalchemy import Float, ForeignKey, Index, Integer, String, Text
from sqlalchemy.orm import DeclarativeBase, Mapped, mapped_column


class Base(DeclarativeBase):
    """Declarative base for all MathMind SQLite tables."""


class SchemaMigrationModel(Base):
    __tablename__ = "schema_migrations"

    version: Mapped[str] = mapped_column(String(64), primary_key=True)
    applied_at: Mapped[str] = mapped_column(String(64), nullable=False)


class VerificationArtifactModel(Base):
    __tablename__ = "verification_artifacts"

    id: Mapped[str] = mapped_column(String(64), primary_key=True)
    knowledge_item_id: Mapped[str | None] = mapped_column(String(64), nullable=True)
    backend: Mapped[str] = mapped_column(String(64), nullable=False)
    theorem_name: Mapped[str] = mapped_column(String(256), nullable=False)
    expected_statement: Mapped[str] = mapped_column(Text, nullable=False)
    exit_code: Mapped[int] = mapped_column(Integer, nullable=False)
    stdout: Mapped[str] = mapped_column(Text, nullable=False, default="")
    stderr: Mapped[str] = mapped_column(Text, nullable=False, default="")
    has_sorry: Mapped[int] = mapped_column(Integer, nullable=False, default=0)
    forbidden_constructs_json: Mapped[str] = mapped_column(Text, nullable=False, default="[]")
    axioms_used_json: Mapped[str] = mapped_column(Text, nullable=False, default="[]")
    unintended_axioms_json: Mapped[str] = mapped_column(Text, nullable=False, default="[]")
    statement_matched: Mapped[int] = mapped_column(Integer, nullable=False, default=0)
    verified: Mapped[int] = mapped_column(Integer, nullable=False, default=0)
    environment_json: Mapped[str] = mapped_column(Text, nullable=False, default="{}")
    created_at: Mapped[str] = mapped_column(String(64), nullable=False)


class KnowledgeItemModel(Base):
    __tablename__ = "knowledge_items"
    # Mirrored at startup by ``knowledge.db.ensure_knowledge_dedup_index`` for
    # databases created from the SQL migrations: check-then-insert dedup in the
    # repository is only race-safe with this constraint in the database.
    # ``version`` is part of the key so explicit version creation still works.
    __table_args__ = (
        Index(
            "uq_knowledge_dedup_version",
            "structural_fingerprint",
            "canonical_form",
            "tier",
            "version",
            unique=True,
        ),
    )

    id: Mapped[str] = mapped_column(String(64), primary_key=True)
    title: Mapped[str] = mapped_column(String(256), nullable=False)
    domain: Mapped[str] = mapped_column(String(64), nullable=False)
    tier: Mapped[str] = mapped_column(String(64), nullable=False)
    verification_status: Mapped[str] = mapped_column(String(64), nullable=False)
    statement_text: Mapped[str] = mapped_column(Text, nullable=False)
    canonical_form: Mapped[str] = mapped_column(Text, nullable=False)
    structural_fingerprint: Mapped[str] = mapped_column(String(128), nullable=False)
    payload_json: Mapped[str] = mapped_column(Text, nullable=False, default="{}")
    reproducibility_json: Mapped[str] = mapped_column(Text, nullable=False)
    verification_artifact_id: Mapped[str | None] = mapped_column(
        String(64),
        ForeignKey("verification_artifacts.id", ondelete="SET NULL"),
        nullable=True,
    )
    version: Mapped[int] = mapped_column(Integer, nullable=False, default=1)
    parent_version_id: Mapped[str | None] = mapped_column(
        String(64),
        ForeignKey("knowledge_items.id", ondelete="SET NULL"),
        nullable=True,
    )
    created_at: Mapped[str] = mapped_column(String(64), nullable=False)
    updated_at: Mapped[str] = mapped_column(String(64), nullable=False)


class KnowledgeDependencyModel(Base):
    __tablename__ = "knowledge_dependencies"

    id: Mapped[str] = mapped_column(String(64), primary_key=True)
    source_id: Mapped[str] = mapped_column(
        String(64),
        ForeignKey("knowledge_items.id", ondelete="CASCADE"),
        nullable=False,
    )
    target_id: Mapped[str] = mapped_column(
        String(64),
        ForeignKey("knowledge_items.id", ondelete="CASCADE"),
        nullable=False,
    )
    relation_type: Mapped[str] = mapped_column(String(64), nullable=False)
    metadata_json: Mapped[str] = mapped_column(Text, nullable=False, default="{}")
    created_at: Mapped[str] = mapped_column(String(64), nullable=False)


class ExperimentModel(Base):
    __tablename__ = "experiments"

    id: Mapped[str] = mapped_column(String(64), primary_key=True)
    experiment_type: Mapped[str] = mapped_column(String(64), nullable=False)
    expression: Mapped[str] = mapped_column(Text, nullable=False)
    parameters_json: Mapped[str] = mapped_column(Text, nullable=False, default="{}")
    predicate: Mapped[str | None] = mapped_column(Text, nullable=True)
    seed: Mapped[int | None] = mapped_column(Integer, nullable=True)
    verification_status: Mapped[str] = mapped_column(String(64), nullable=False)
    summary_json: Mapped[str] = mapped_column(Text, nullable=False, default="{}")
    reproducibility_json: Mapped[str] = mapped_column(Text, nullable=False)
    created_at: Mapped[str] = mapped_column(String(64), nullable=False)


class OperatorExecutionModel(Base):
    __tablename__ = "operator_executions"

    id: Mapped[str] = mapped_column(String(64), primary_key=True)
    operator_name: Mapped[str] = mapped_column(String(128), nullable=False)
    problem_class: Mapped[str] = mapped_column(String(64), nullable=False)
    verification_status: Mapped[str] = mapped_column(String(64), nullable=False)
    success: Mapped[int] = mapped_column(Integer, nullable=False, default=0)
    verified_yield: Mapped[int] = mapped_column(Integer, nullable=False, default=0)
    refuted: Mapped[int] = mapped_column(Integer, nullable=False, default=0)
    duration_ms: Mapped[float] = mapped_column(Float, nullable=False, default=0.0)
    cost_score: Mapped[float] = mapped_column(Float, nullable=False, default=0.0)
    input_summary: Mapped[str] = mapped_column(Text, nullable=False, default="")
    reproducibility_json: Mapped[str] = mapped_column(Text, nullable=False)
    created_at: Mapped[str] = mapped_column(String(64), nullable=False)


class JobModel(Base):
    __tablename__ = "jobs"

    id: Mapped[str] = mapped_column(String(64), primary_key=True)
    kind: Mapped[str] = mapped_column(String(64), nullable=False)
    status: Mapped[str] = mapped_column(String(32), nullable=False)
    progress: Mapped[float] = mapped_column(Float, nullable=False, default=0.0)
    request_json: Mapped[str] = mapped_column(Text, nullable=False, default="{}")
    result_json: Mapped[str | None] = mapped_column(Text, nullable=True)
    error_text: Mapped[str | None] = mapped_column(Text, nullable=True)
    created_at: Mapped[str] = mapped_column(String(64), nullable=False)
    updated_at: Mapped[str] = mapped_column(String(64), nullable=False)
