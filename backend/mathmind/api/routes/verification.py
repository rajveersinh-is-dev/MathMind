"""Lean 4 formal verification and artifact endpoints."""

from __future__ import annotations

import asyncio

from fastapi import APIRouter, Depends, Query
from sqlalchemy.orm import Session, sessionmaker

from mathmind.api.dependencies import get_db_session, get_session_factory
from mathmind.core.cancellation import CancellationToken
from mathmind.core.schemas import LeanVerifyRequest, VerificationArtifactDTO
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.verification.lean_backend import verify_lean_code

router = APIRouter(prefix="/api/v1/verify", tags=["verification"])


def _consume_task_exception(task: asyncio.Task[object]) -> None:
    """Retrieve a background task's exception so asyncio never warns about it."""
    if not task.cancelled():
        task.exception()


@router.post("/lean", response_model=VerificationArtifactDTO)
async def verify_lean(
    payload: LeanVerifyRequest,
    session_factory: sessionmaker[Session] = Depends(get_session_factory),
) -> VerificationArtifactDTO:
    """Run the 4-stage Lean 4 kernel verification audit and persist the VerificationArtifact.

    A request-scoped :class:`CancellationToken` is passed to the verifier: if the
    request task is cancelled (client disconnect or server shutdown) the token is
    cancelled and the Lean run aborts within one 50 ms poll tick instead of
    running unattended to completion.
    """
    cancellation_token = CancellationToken()

    def _run_verify() -> VerificationArtifactDTO:
        with session_factory() as session:
            return verify_lean_code(
                payload,
                session=session,
                cancellation_token=cancellation_token,
            )

    verify_task = asyncio.create_task(asyncio.to_thread(_run_verify))
    try:
        return await verify_task
    except asyncio.CancelledError:
        cancellation_token.cancel("Request cancelled")
        verify_task.add_done_callback(_consume_task_exception)
        raise


@router.get("/artifacts", response_model=list[VerificationArtifactDTO])
def list_verification_artifacts(
    limit: int = Query(default=50, ge=1, le=500),
    session: Session = Depends(get_db_session),
) -> list[VerificationArtifactDTO]:
    """List persisted formal verification artifacts."""
    return KnowledgeRepository(session).list_verification_artifacts(limit=limit)


@router.get("/artifacts/{artifact_id}", response_model=VerificationArtifactDTO)
def get_verification_artifact(
    artifact_id: str,
    session: Session = Depends(get_db_session),
) -> VerificationArtifactDTO:
    """Fetch a single VerificationArtifact by ID."""
    return KnowledgeRepository(session).get_verification_artifact(artifact_id)
