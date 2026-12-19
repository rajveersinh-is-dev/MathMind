"""Async and cancellable job manager backed by SQLite jobs table and Win32 Job Objects."""

from __future__ import annotations

import asyncio
import os
import threading
import time
from typing import Any, Literal

from sqlalchemy import Engine
from sqlalchemy.exc import OperationalError
from sqlalchemy.orm import Session, sessionmaker

from mathmind.core.cancellation import CancellationToken
from mathmind.core.errors import (
    CancelledError,
    KnowledgeNotFoundError,
    MathMindError,
)
from mathmind.core.schemas import (
    JobStatusResponse,
    JobSubmittedResponse,
    OperatorInvokeRequest,
    OrchestrateRequest,
)
from mathmind.knowledge.db import create_session_factory
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.operators.registry import get_operator_descriptor, invoke_operator
from mathmind.orchestrator.engine import orchestrate_reasoning

_DEFAULT_MAX_CONCURRENT_JOBS = 4
_DEFAULT_MAX_QUEUED_JOBS = 32


class JobQueueFullError(MathMindError):
    """Raised when the bounded async job queue is saturated."""

    http_status = 429
    error_code = "JOB_QUEUE_FULL"


def _env_positive_int(name: str, default: int) -> int:
    raw = os.environ.get(name)
    if not raw:
        return default
    try:
        value = int(raw)
    except ValueError:
        return default
    return value if value > 0 else default


class JobManager:
    """Manages async operator and orchestration jobs with cooperative & subprocess cancellation.

    Execution concurrency is bounded by ``max_concurrent_jobs`` (semaphore) and
    the number of queued jobs by ``max_queued_jobs``; both are overridable via
    constructor arguments or ``MATHMIND_MAX_CONCURRENT_JOBS`` /
    ``MATHMIND_MAX_QUEUED_JOBS`` environment variables.
    """

    def __init__(
        self,
        session_factory: sessionmaker[Session] | None = None,
        *,
        engine: Engine | None = None,
        execution_mode: Literal["subprocess", "in_process"] | None = None,
        max_concurrent_jobs: int | None = None,
        max_queued_jobs: int | None = None,
    ) -> None:
        if session_factory is not None:
            self._session_factory = session_factory
        elif engine is not None:
            self._session_factory = create_session_factory(engine)
        else:
            raise ValueError("JobManager requires either 'session_factory' or 'engine'")

        self.execution_mode = execution_mode
        self.max_concurrent_jobs = max_concurrent_jobs or _env_positive_int(
            "MATHMIND_MAX_CONCURRENT_JOBS", _DEFAULT_MAX_CONCURRENT_JOBS
        )
        self.max_queued_jobs = max_queued_jobs or _env_positive_int(
            "MATHMIND_MAX_QUEUED_JOBS", _DEFAULT_MAX_QUEUED_JOBS
        )
        self._lock = threading.Lock()
        self._tokens: dict[str, CancellationToken] = {}
        self._tasks: dict[str, asyncio.Task[None]] = {}
        # Submissions reserve a queue slot before their task exists, so the
        # capacity check and registration cannot interleave with another
        # submission and exceed ``max_queued_jobs``.
        self._reserved_slots = 0
        # The semaphore is created per running event loop: a JobManager may
        # outlive a loop (tests) and asyncio primitives bind to their loop.
        self._semaphore: asyncio.Semaphore | None = None
        self._semaphore_loop: asyncio.AbstractEventLoop | None = None

    # ------------------------------------------------------------------
    # Concurrency admission
    # ------------------------------------------------------------------

    def _get_semaphore(self) -> asyncio.Semaphore:
        loop = asyncio.get_running_loop()
        with self._lock:
            if self._semaphore is None or self._semaphore_loop is not loop:
                self._semaphore = asyncio.Semaphore(self.max_concurrent_jobs)
                self._semaphore_loop = loop
            return self._semaphore

    def _reserve_queue_slot(self) -> None:
        """Atomically check the queue cap and reserve a slot for this submission."""
        with self._lock:
            active = len(self._tasks) + self._reserved_slots
            if active >= self.max_queued_jobs:
                raise JobQueueFullError(
                    f"Async job queue is full ({active}/{self.max_queued_jobs}); retry later."
                )
            self._reserved_slots += 1

    def _release_queue_slot(self) -> None:
        with self._lock:
            if self._reserved_slots > 0:
                self._reserved_slots -= 1

    def _register_task(
        self, job_id: str, task: asyncio.Task[None], token: CancellationToken
    ) -> None:
        """Convert a reserved slot into the registered task/token pair."""
        with self._lock:
            if self._reserved_slots > 0:
                self._reserved_slots -= 1
            self._tokens[job_id] = token
            self._tasks[job_id] = task

    def _new_cancellation_token(self, job_id: str) -> CancellationToken:
        """Token bound to the persisted job row so another process can cancel it.

        The token polls ``jobs.status`` through this manager's session factory;
        a ``CANCELLED`` row written by a different API/MCP process aborts the
        worker running here within one 50 ms poll tick.
        """
        return CancellationToken(job_id=job_id, session_factory=self._session_factory)

    # ------------------------------------------------------------------
    # Task bookkeeping & resilient status updates
    # ------------------------------------------------------------------

    def _on_task_done(self, job_id: str, task: asyncio.Task[None]) -> None:
        with self._lock:
            self._tasks.pop(job_id, None)
            self._tokens.pop(job_id, None)
        if task.cancelled():
            # A task cancelled before its coroutine ever ran never reaches the
            # runner's own handler: persist the terminal state here instead of
            # leaving the row PENDING until startup reconciliation.
            self._safe_update_job(
                job_id,
                status="CANCELLED",
                error="Job cancelled before start",
                preserve_cancelled=False,
                only_if_active=True,
            )
            return
        try:
            exc = task.exception()
        except (asyncio.CancelledError, Exception):  # noqa: BLE001 - defensive
            exc = None
        if exc is not None:
            # Guarantee a terminal state even if the runner's own handler
            # could not write one (e.g. a transient SQLite lock).
            self._safe_update_job(
                job_id,
                status="FAILED",
                error=f"{type(exc).__name__}: {exc}",
                only_if_active=True,
            )

    def _safe_update_job(
        self,
        job_id: str,
        *,
        status: str | None = None,
        progress: float | None = None,
        result: dict[str, Any] | None = None,
        error: str | None = None,
        preserve_cancelled: bool = True,
        only_if_active: bool = False,
        attempts: int = 3,
    ) -> bool:
        """Update a job row, retrying transient SQLite locks and never raising.

        Status bookkeeping runs inside exception handlers, so a failure here
        must not be allowed to kill the runner task and wedge the row in
        ``PENDING``/``RUNNING``.
        """
        for attempt in range(attempts):
            try:
                with self._session_factory() as session:
                    repo = KnowledgeRepository(session)
                    current = repo.get_job(job_id)
                    if (
                        preserve_cancelled
                        and current.status == "CANCELLED"
                        and status != "CANCELLED"
                    ):
                        return False
                    if only_if_active and current.status not in ("PENDING", "RUNNING"):
                        return False
                    repo.update_job(
                        job_id,
                        status=status,
                        progress=progress,
                        result=result,
                        error=error,
                    )
                    return True
            except KnowledgeNotFoundError:
                return False
            except OperationalError:
                if attempt + 1 >= attempts:
                    return False
                time.sleep(0.05 * (2**attempt))
            except Exception:  # noqa: BLE001 - bookkeeping must never escape
                return False
        return False

    def _settle_cancelled(self, job_id: str, token: CancellationToken, reason: str) -> None:
        self._safe_update_job(
            job_id,
            status="CANCELLED",
            error=token.reason or reason,
            preserve_cancelled=False,
        )

    # ------------------------------------------------------------------
    # Submission
    # ------------------------------------------------------------------

    async def submit_operator_job(
        self,
        operator_name: str,
        request: OperatorInvokeRequest | dict[str, Any],
        *,
        poll_url_prefix: str = "/api/v1/jobs",
    ) -> JobSubmittedResponse:
        """Validate operator request, persist PENDING job, and launch background execution."""
        desc = get_operator_descriptor(operator_name)
        req = (
            request
            if isinstance(request, OperatorInvokeRequest)
            else OperatorInvokeRequest.model_validate(request)
        )
        # Validate input schema eagerly before creating DB job
        desc.input_schema.model_validate(req.input)
        self._reserve_queue_slot()

        kind = f"operator:{operator_name}"
        try:
            with self._session_factory() as session:
                repo = KnowledgeRepository(session)
                job_row = repo.create_job(
                    kind=kind,
                    request_data={"operator_name": operator_name, **req.model_dump(mode="json")},
                    status="PENDING",
                )
            job_id = job_row.job_id
            token = self._new_cancellation_token(job_id)
        except BaseException:
            self._release_queue_slot()
            raise

        async def _runner() -> None:
            try:
                if token.is_cancelled():
                    self._settle_cancelled(job_id, token, "Job cancelled before start")
                    return

                async with self._get_semaphore():
                    if token.is_cancelled():
                        self._settle_cancelled(job_id, token, "Job cancelled before start")
                        return

                    self._safe_update_job(job_id, status="RUNNING", progress=0.1)

                    def _exec_sync() -> dict[str, Any]:
                        with self._session_factory() as worker_session:
                            out = invoke_operator(
                                operator_name,
                                req.input,
                                budget=req.budget,
                                cancellation_token=token,
                                execution_mode=self.execution_mode,
                                seed=req.seed,
                                session=worker_session,
                            )
                            return out.model_dump(mode="json")

                    result_dict = await asyncio.to_thread(_exec_sync)

                if token.is_cancelled():
                    self._settle_cancelled(job_id, token, "Job cancelled")
                else:
                    self._safe_update_job(
                        job_id,
                        status="COMPLETED",
                        progress=1.0,
                        result=result_dict,
                    )
            except (CancelledError, asyncio.CancelledError):
                self._settle_cancelled(job_id, token, "Job cancelled")
            except Exception as exc:  # noqa: BLE001
                if token.is_cancelled():
                    self._settle_cancelled(job_id, token, "Job cancelled")
                else:
                    self._safe_update_job(
                        job_id,
                        status="FAILED",
                        error=f"{type(exc).__name__}: {exc}",
                    )

        loop = asyncio.get_running_loop()
        task = loop.create_task(_runner(), name=f"mathmind-job-{job_id}")
        self._register_task(job_id, task, token)
        task.add_done_callback(lambda t, jid=job_id: self._on_task_done(jid, t))

        return JobSubmittedResponse(
            job_id=job_id,
            kind=kind,
            status="PENDING",
            created_at=job_row.created_at,
            poll_url=f"{poll_url_prefix.rstrip('/')}/{job_id}",
        )

    async def submit_orchestration_job(
        self,
        request: OrchestrateRequest | dict[str, Any],
        *,
        poll_url_prefix: str = "/api/v1/jobs",
    ) -> JobSubmittedResponse:
        """Validate orchestration request, persist PENDING job, and launch adaptive reasoning."""
        req = (
            request
            if isinstance(request, OrchestrateRequest)
            else OrchestrateRequest.model_validate(request)
        )
        self._reserve_queue_slot()
        kind = "orchestrate"
        try:
            with self._session_factory() as session:
                repo = KnowledgeRepository(session)
                job_row = repo.create_job(
                    kind=kind,
                    request_data=req.model_dump(mode="json"),
                    status="PENDING",
                )
            job_id = job_row.job_id
            token = self._new_cancellation_token(job_id)
        except BaseException:
            self._release_queue_slot()
            raise

        async def _runner() -> None:
            try:
                if token.is_cancelled():
                    self._settle_cancelled(job_id, token, "Job cancelled before start")
                    return

                async with self._get_semaphore():
                    if token.is_cancelled():
                        self._settle_cancelled(job_id, token, "Job cancelled before start")
                        return

                    self._safe_update_job(job_id, status="RUNNING", progress=0.1)

                    def _exec_sync() -> dict[str, Any]:
                        with self._session_factory() as worker_session:
                            resp = orchestrate_reasoning(
                                req,
                                session=worker_session,
                                cancellation_token=token,
                                execution_mode=self.execution_mode,
                            )
                            return resp.model_dump(mode="json")

                    result_dict = await asyncio.to_thread(_exec_sync)

                if token.is_cancelled():
                    self._settle_cancelled(job_id, token, "Job cancelled")
                else:
                    self._safe_update_job(
                        job_id,
                        status="COMPLETED",
                        progress=1.0,
                        result=result_dict,
                    )
            except (CancelledError, asyncio.CancelledError):
                self._settle_cancelled(job_id, token, "Job cancelled")
            except Exception as exc:  # noqa: BLE001
                if token.is_cancelled():
                    self._settle_cancelled(job_id, token, "Job cancelled")
                else:
                    self._safe_update_job(
                        job_id,
                        status="FAILED",
                        error=f"{type(exc).__name__}: {exc}",
                    )

        loop = asyncio.get_running_loop()
        task = loop.create_task(_runner(), name=f"mathmind-job-{job_id}")
        self._register_task(job_id, task, token)
        task.add_done_callback(lambda t, jid=job_id: self._on_task_done(jid, t))

        return JobSubmittedResponse(
            job_id=job_id,
            kind=kind,
            status="PENDING",
            created_at=job_row.created_at,
            poll_url=f"{poll_url_prefix.rstrip('/')}/{job_id}",
        )

    def get_job(self, job_id: str) -> JobStatusResponse:
        """Fetch current status and result/error of a persisted job."""
        with self._session_factory() as session:
            return KnowledgeRepository(session).get_job(job_id)

    def list_jobs(self, limit: int = 100) -> list[JobStatusResponse]:
        """List recent jobs ordered by creation timestamp descending."""
        with self._session_factory() as session:
            return KnowledgeRepository(session).list_jobs(limit=limit)

    async def cancel_job(self, job_id: str) -> JobStatusResponse:
        """Cancel an active job, terminating its worker subprocess.

        The in-memory token is cancelled immediately when this process owns the
        job. Otherwise the ``CANCELLED`` row is written to SQLite and the owning
        process's token observes it on its next 50 ms status poll.

        The terminal-status re-check and the write happen inside one session,
        so a job that completed concurrently is never relabelled ``CANCELLED``.
        """
        with self._lock:
            token = self._tokens.get(job_id)
            task = self._tasks.get(job_id)

        wrote = self._safe_update_job(
            job_id,
            status="CANCELLED",
            error="Job cancelled by user",
            preserve_cancelled=False,
            only_if_active=True,
        )
        if wrote and token is not None:
            token.cancel("Job cancelled by user")

        # Yield briefly so worker_runner 50ms poll observes cancellation cleanly if awaited
        if task is not None and not task.done():
            await asyncio.sleep(0)
        return self.get_job(job_id)

    async def shutdown(self, timeout_s: float = 5.0) -> None:
        """Cancel all active jobs and cleanly await background asyncio tasks."""
        with self._lock:
            tokens = list(self._tokens.values())
            tasks = list(self._tasks.values())

        for tok in tokens:
            tok.cancel("JobManager shutting down")

        if not tasks:
            return

        done, pending = await asyncio.wait(tasks, timeout=timeout_s)
        _ = done
        for task in pending:
            task.cancel()
        if pending:
            await asyncio.gather(*pending, return_exceptions=True)
