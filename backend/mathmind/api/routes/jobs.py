"""Async job listing, status polling, and cancellation endpoints."""

from __future__ import annotations

from fastapi import APIRouter, Depends, Query

from mathmind.api.dependencies import get_job_manager
from mathmind.core.schemas import JobStatusResponse
from mathmind.operators.job_manager import JobManager

router = APIRouter(prefix="/api/v1/jobs", tags=["jobs"])


@router.get("", response_model=list[JobStatusResponse])
def list_jobs(
    limit: int = Query(default=50, ge=1, le=500),
    job_manager: JobManager = Depends(get_job_manager),
) -> list[JobStatusResponse]:
    """List recent async operator and orchestration jobs."""
    return job_manager.list_jobs(limit=limit)


@router.get("/{job_id}", response_model=JobStatusResponse)
def get_job(
    job_id: str,
    job_manager: JobManager = Depends(get_job_manager),
) -> JobStatusResponse:
    """Get status and output/error of a specific async job."""
    return job_manager.get_job(job_id)


@router.post("/{job_id}/cancel", response_model=JobStatusResponse)
async def cancel_job(
    job_id: str,
    job_manager: JobManager = Depends(get_job_manager),
) -> JobStatusResponse:
    """Cancel an active async job and terminate any associated worker subprocess."""
    return await job_manager.cancel_job(job_id)
