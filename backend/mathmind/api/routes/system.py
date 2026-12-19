"""Health and telemetry metrics endpoints."""

from __future__ import annotations

from typing import Any

from fastapi import APIRouter, Depends
from sqlalchemy import text
from sqlalchemy.orm import Session

from mathmind.api.dependencies import get_db_session
from mathmind.core.reproducibility import build_execution_environment
from mathmind.core.sandbox import parse_safe_expression
from mathmind.core.schemas import MetricsResponse
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.orchestrator.learning import LearningLayer

router = APIRouter(tags=["system"])


def _check_health(session: Session) -> dict[str, Any]:
    db_ok = False
    try:
        session.execute(text("SELECT 1")).scalar()
        db_ok = True
    except Exception:
        db_ok = False

    sandbox_ok = False
    try:
        _ = parse_safe_expression("x + 1")
        sandbox_ok = True
    except Exception:
        sandbox_ok = False

    env = build_execution_environment()
    lean_available = env.lean_version is not None
    status = "ok" if (db_ok and sandbox_ok) else "degraded"

    return {
        "status": status,
        "db_ok": db_ok,
        "lean_available": lean_available,
        "lean_version": env.lean_version,
        "mathlib_available": env.mathlib_available,
        "sandbox_ok": sandbox_ok,
    }


@router.get("/health")
def health_root(session: Session = Depends(get_db_session)) -> dict[str, Any]:
    """Root health endpoint probing DB, Lean 4, Mathlib, and sandbox readiness."""
    return _check_health(session)


@router.get("/api/v1/health")
def health_v1(session: Session = Depends(get_db_session)) -> dict[str, Any]:
    """Versioned health endpoint probing DB, Lean 4, Mathlib, and sandbox readiness."""
    return _check_health(session)


@router.get("/api/v1/metrics", response_model=MetricsResponse)
def get_metrics(session: Session = Depends(get_db_session)) -> MetricsResponse:
    """Return knowledge counts by tier, job counts by status, and learning telemetry."""
    repo = KnowledgeRepository(session)
    telemetry = LearningLayer(session).get_telemetry(session=session)
    return MetricsResponse(
        knowledge_counts_by_tier=repo.get_tier_counts(),
        job_counts_by_status=repo.get_job_status_counts(),
        total_operator_executions=telemetry.total_executions,
        learning_stats=telemetry.stats,
    )
