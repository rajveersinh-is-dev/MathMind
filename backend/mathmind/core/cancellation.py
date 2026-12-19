"""Cooperative cancellation primitive across async tasks, threads, and worker subprocesses."""

from __future__ import annotations

import threading
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any

from mathmind.core.errors import CancelledError

# Worker loops poll every 50 ms; probing the persisted job status at the same
# cadence keeps cross-process cancellation latency within one poll tick.
_DEFAULT_STATUS_POLL_INTERVAL_S = 0.05


def _session_factory_status_probe(
    session_factory: Callable[[], Any], job_id: str
) -> Callable[[], str | None]:
    """Return a probe reading a job's persisted status through ``session_factory``."""

    def _probe() -> str | None:
        # Lazy import keeps this module free of a SQLAlchemy dependency at
        # import time (worker-process startup cost).
        from sqlalchemy import text

        with session_factory() as session:
            row = session.execute(
                text("SELECT status FROM jobs WHERE id = :job_id"),
                {"job_id": job_id},
            ).first()
        return str(row[0]) if row is not None else None

    return _probe


class CancellationToken:
    """Thread-safe cancellation token backed by memory, a marker file, or a job row.

    Cancellation can be requested in three ways, checked in this order by
    :meth:`is_cancelled`:

    1. in-memory :meth:`cancel` (same process, e.g. ``JobManager.cancel_job``);
    2. a filesystem marker file (cross-process, legacy mechanism);
    3. polling the persisted ``jobs.status`` column through ``status_probe``
       (or ``session_factory`` + ``job_id``), so a cancel issued by a different
       API/MCP process aborts the worker running here.
    """

    def __init__(
        self,
        marker_file: Path | None = None,
        *,
        job_id: str | None = None,
        status_probe: Callable[[], str | None] | None = None,
        session_factory: Callable[[], Any] | None = None,
        status_poll_interval_s: float = _DEFAULT_STATUS_POLL_INTERVAL_S,
        persisted_cancel_reason: str = "Job cancelled by user",
    ) -> None:
        self._event = threading.Event()
        self._lock = threading.Lock()
        self._reason: str | None = None
        self._marker_file = marker_file
        self._job_id = job_id
        if status_probe is None and job_id is not None and session_factory is not None:
            status_probe = _session_factory_status_probe(session_factory, job_id)
        self._status_probe = status_probe
        self._status_poll_interval_s = max(0.0, float(status_poll_interval_s))
        self._persisted_cancel_reason = persisted_cancel_reason
        self._last_status_poll = float("-inf")

    @property
    def job_id(self) -> str | None:
        """Persisted job id this token is bound to, when any."""
        return self._job_id

    @property
    def reason(self) -> str | None:
        with self._lock:
            return self._reason

    def cancel(self, reason: str = "Operation cancelled") -> None:
        """Signal cancellation immediately."""
        with self._lock:
            if not self._event.is_set():
                self._reason = reason
                self._event.set()
                if self._marker_file is not None:
                    try:
                        self._marker_file.parent.mkdir(parents=True, exist_ok=True)
                        self._marker_file.write_text(reason, encoding="utf-8")
                    except OSError:
                        pass

    def _poll_persisted_status(self) -> None:
        """Observe a ``CANCELLED`` job row written by another process, throttled."""
        probe = self._status_probe
        if probe is None:
            return
        now = time.monotonic()
        with self._lock:
            if self._event.is_set():
                return
            if now - self._last_status_poll < self._status_poll_interval_s:
                return
            self._last_status_poll = now
        try:
            status = probe()
        except Exception:  # noqa: BLE001 - status reads must never break cancellation
            return
        if status is not None and str(status).upper() == "CANCELLED":
            self.cancel(self._persisted_cancel_reason)

    def is_cancelled(self) -> bool:
        """Return True if cancellation was requested in memory, on disk, or in the DB."""
        if self._event.is_set():
            return True
        if self._marker_file is not None and self._marker_file.exists():
            with self._lock:
                if not self._event.is_set():
                    try:
                        self._reason = (
                            self._marker_file.read_text(encoding="utf-8").strip()
                            or "Operation cancelled"
                        )
                    except OSError:
                        self._reason = "Operation cancelled"
                    self._event.set()
            return True
        self._poll_persisted_status()
        return self._event.is_set()

    def raise_if_cancelled(self) -> None:
        """Raise CancelledError if the token has been cancelled."""
        if self.is_cancelled():
            raise CancelledError(self.reason or "Operation cancelled")
