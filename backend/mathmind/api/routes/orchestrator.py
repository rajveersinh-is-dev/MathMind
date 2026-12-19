"""Adaptive orchestrator and learning layer telemetry endpoints."""

from __future__ import annotations

import asyncio

from fastapi import APIRouter, Depends, Query
from fastapi.responses import JSONResponse
from sqlalchemy.orm import Session, sessionmaker

from mathmind.api.dependencies import (
    get_db_session,
    get_execution_mode,
    get_job_manager,
    get_session_factory,
)
from mathmind.core.schemas import (
    JobSubmittedResponse,
    LearningTelemetryResponse,
    OrchestrateRequest,
    OrchestrateResponse,
)
from mathmind.operators.job_manager import JobManager
from mathmind.orchestrator.engine import orchestrate_reasoning
from mathmind.orchestrator.learning import LearningLayer

router = APIRouter(tags=["orchestrator"])


@router.post(
    "/api/v1/orchestrate",
    response_model=OrchestrateResponse | JobSubmittedResponse,
)
async def orchestrate(
    request: OrchestrateRequest,
    session_factory: sessionmaker[Session] = Depends(get_session_factory),
    job_manager: JobManager = Depends(get_job_manager),
    execution_mode: str | None = Depends(get_execution_mode),
) -> OrchestrateResponse | JSONResponse:
    """Run adaptive multi-step reasoning orchestration synchronously (200) or async (202)."""
    if request.async_mode:
        submitted = await job_manager.submit_orchestration_job(
            request,
            poll_url_prefix="/api/v1/jobs",
        )
        return JSONResponse(status_code=202, content=submitted.model_dump(mode="json"))

    def _run_sync() -> OrchestrateResponse:
        with session_factory() as session:
            return orchestrate_reasoning(
                request,
                session=session,
                execution_mode=execution_mode,  # type: ignore[arg-type]
            )

    return await asyncio.to_thread(_run_sync)


@router.get("/api/v1/orchestrator/learning", response_model=LearningTelemetryResponse)
def get_learning_telemetry(
    problem_class: str | None = Query(default=None),
    session: Session = Depends(get_db_session),
) -> LearningTelemetryResponse:
    """Return empirical UCB1 learning telemetry from real SQLite executions."""
    return LearningLayer(session).get_telemetry(problem_class=problem_class, session=session)
