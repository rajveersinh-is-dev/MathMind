"""Mathematical experimentation endpoints."""

from __future__ import annotations

import asyncio

from fastapi import APIRouter, Depends, Query
from sqlalchemy.orm import Session, sessionmaker

from mathmind.api.dependencies import (
    get_db_session,
    get_execution_mode,
    get_session_factory,
)
from mathmind.core.errors import KnowledgeNotFoundError
from mathmind.core.schemas import ExperimentInput, ExperimentRecordDTO
from mathmind.knowledge.models import ExperimentModel
from mathmind.knowledge.repository import KnowledgeRepository, _experiment_to_dto
from mathmind.operators.registry import invoke_operator

router = APIRouter(prefix="/api/v1/experiments", tags=["experiments"])


class ExperimentRunRequest(ExperimentInput):
    """ExperimentInput extended with optional deterministic random seed."""

    seed: int | None = 20261215


@router.get("", response_model=list[ExperimentRecordDTO])
def list_experiments(
    limit: int = Query(default=50, ge=1, le=500),
    session: Session = Depends(get_db_session),
) -> list[ExperimentRecordDTO]:
    """List persisted experiment records."""
    return KnowledgeRepository(session).list_experiments(limit=limit)


@router.post("/run", response_model=ExperimentRecordDTO)
async def run_experiment(
    request: ExperimentRunRequest,
    session_factory: sessionmaker[Session] = Depends(get_session_factory),
    execution_mode: str | None = Depends(get_execution_mode),
) -> ExperimentRecordDTO:
    """Execute a seeded mathematical experiment and return the persisted ExperimentRecordDTO."""
    exp_input = ExperimentInput(
        experiment_type=request.experiment_type,
        expression=request.expression,
        parameters=request.parameters,
        predicate=request.predicate,
        trials=request.trials,
    )

    def _run_sync() -> ExperimentRecordDTO:
        with session_factory() as session:
            out = invoke_operator(
                "experiment",
                exp_input,
                seed=request.seed,
                execution_mode=execution_mode,  # type: ignore[arg-type]
                session=session,
            )
            record_id = out.reproducibility.output.get("experiment_record_id")
            if isinstance(record_id, str) and record_id:
                row = session.get(ExperimentModel, record_id)
                if row is not None:
                    return _experiment_to_dto(row)
            # Never fall back to an arbitrary recent record: it may belong to a
            # different request and would be returned as if it were this result.
            raise KnowledgeNotFoundError(
                "Experiment completed but its record was not persisted."
            )

    return await asyncio.to_thread(_run_sync)
