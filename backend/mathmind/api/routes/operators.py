"""Operator catalog and invocation endpoints."""

from __future__ import annotations

import asyncio
from typing import Any

from fastapi import APIRouter, Depends
from fastapi.responses import JSONResponse
from sqlalchemy.orm import Session, sessionmaker

from mathmind.api.dependencies import (
    get_execution_mode,
    get_job_manager,
    get_session_factory,
)
from mathmind.core.schemas import (
    JobSubmittedResponse,
    OperatorInvokeRequest,
    OperatorOutput,
)
from mathmind.operators.job_manager import JobManager
from mathmind.operators.registry import (
    get_operator_descriptor,
    invoke_operator,
    list_operators,
)

router = APIRouter(prefix="/api/v1/operators", tags=["operators"])


@router.get("")
def list_all_operators() -> dict[str, Any]:
    """Return all 11 standardized reasoning operators and their frozen JSON schemas."""
    return {"operators": list_operators()}


@router.post(
    "/{operator_name}",
    response_model=OperatorOutput | JobSubmittedResponse,
)
async def invoke_named_operator(
    operator_name: str,
    request: OperatorInvokeRequest,
    session_factory: sessionmaker[Session] = Depends(get_session_factory),
    job_manager: JobManager = Depends(get_job_manager),
    execution_mode: str | None = Depends(get_execution_mode),
) -> OperatorOutput | JSONResponse:
    """Invoke a reasoning operator synchronously (200) or asynchronously (202)."""
    desc = get_operator_descriptor(operator_name)
    # Validate operator-specific input schema eagerly so invalid inputs yield 422
    desc.input_schema.model_validate(request.input)

    if request.async_mode:
        submitted = await job_manager.submit_operator_job(
            operator_name,
            request,
            poll_url_prefix="/api/v1/jobs",
        )
        return JSONResponse(status_code=202, content=submitted.model_dump(mode="json"))

    def _run_sync() -> OperatorOutput:
        with session_factory() as session:
            return invoke_operator(
                operator_name,
                request.input,
                budget=request.budget,
                execution_mode=execution_mode,  # type: ignore[arg-type]
                seed=request.seed,
                session=session,
            )

    return await asyncio.to_thread(_run_sync)
