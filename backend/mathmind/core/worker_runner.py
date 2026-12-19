"""Budgeted worker-subprocess executor with Win32 Job Object enforcement and 50ms cancellation polling."""

from __future__ import annotations

import ctypes
import importlib
import logging
import os
import pickle
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from ctypes import wintypes
from dataclasses import dataclass
from pathlib import Path
from typing import IO, Any, Callable, Literal, TypeVar

from mathmind.core.cancellation import CancellationToken
from mathmind.core.config import get_settings
from mathmind.core.errors import (
    BudgetExceededError,
    CancelledError,
    MathMindError,
)
from mathmind.core.schemas import ResourceBudget

T = TypeVar("T")

_LOGGER = logging.getLogger(__name__)

_POLL_INTERVAL_S = 0.05  # 50ms polling requirement

# Win32 Job Object constants
_JOB_OBJECT_EXTENDED_LIMIT_INFORMATION = 9
_JOB_OBJECT_LIMIT_PROCESS_MEMORY = 0x00000100
_JOB_OBJECT_LIMIT_ACTIVE_PROCESS = 0x00000008
_JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x00002000
_PROCESS_SET_QUOTA = 0x0100
_PROCESS_TERMINATE = 0x0001
_SYNCHRONIZE = 0x00100000


if sys.platform == "win32":

    class _IO_COUNTERS(ctypes.Structure):
        _fields_ = [
            ("ReadOperationCount", ctypes.c_uint64),
            ("WriteOperationCount", ctypes.c_uint64),
            ("OtherOperationCount", ctypes.c_uint64),
            ("ReadTransferCount", ctypes.c_uint64),
            ("WriteTransferCount", ctypes.c_uint64),
            ("OtherTransferCount", ctypes.c_uint64),
        ]

    class _JOBOBJECT_BASIC_LIMIT_INFORMATION(ctypes.Structure):
        _fields_ = [
            ("PerProcessUserTimeLimit", ctypes.c_int64),
            ("PerJobUserTimeLimit", ctypes.c_int64),
            ("LimitFlags", wintypes.DWORD),
            ("MinimumWorkingSetSize", ctypes.c_size_t),
            ("MaximumWorkingSetSize", ctypes.c_size_t),
            ("ActiveProcessLimit", wintypes.DWORD),
            ("Affinity", ctypes.c_size_t),
            ("PriorityClass", wintypes.DWORD),
            ("SchedulingClass", wintypes.DWORD),
        ]

    class _JOBOBJECT_EXTENDED_LIMIT_INFORMATION(ctypes.Structure):
        _fields_ = [
            ("BasicLimitInformation", _JOBOBJECT_BASIC_LIMIT_INFORMATION),
            ("IoInfo", _IO_COUNTERS),
            ("ProcessMemoryLimit", ctypes.c_size_t),
            ("JobMemoryLimit", ctypes.c_size_t),
            ("PeakProcessMemoryUsed", ctypes.c_size_t),
            ("PeakJobMemoryUsed", ctypes.c_size_t),
        ]

    _kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    _kernel32.CreateJobObjectW.argtypes = [wintypes.LPVOID, wintypes.LPCWSTR]
    _kernel32.CreateJobObjectW.restype = wintypes.HANDLE

    _kernel32.SetInformationJobObject.argtypes = [
        wintypes.HANDLE,
        ctypes.c_int,
        wintypes.LPVOID,
        wintypes.DWORD,
    ]
    _kernel32.SetInformationJobObject.restype = wintypes.BOOL

    _kernel32.QueryInformationJobObject.argtypes = [
        wintypes.HANDLE,
        ctypes.c_int,
        wintypes.LPVOID,
        wintypes.DWORD,
        ctypes.POINTER(wintypes.DWORD),
    ]
    _kernel32.QueryInformationJobObject.restype = wintypes.BOOL

    _kernel32.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
    _kernel32.AssignProcessToJobObject.restype = wintypes.BOOL

    _kernel32.TerminateJobObject.argtypes = [wintypes.HANDLE, wintypes.UINT]
    _kernel32.TerminateJobObject.restype = wintypes.BOOL

    _kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    _kernel32.OpenProcess.restype = wintypes.HANDLE

    _kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    _kernel32.CloseHandle.restype = wintypes.BOOL


class Win32JobObject:
    """Pure-ctypes Win32 Job Object enforcing memory limits and process-tree termination."""

    def __init__(
        self,
        max_memory_mb: int | None = None,
        *,
        max_processes: int | None = None,
    ) -> None:
        self._handle: int | None = None
        self.assigned: bool = False
        if sys.platform != "win32":
            return

        handle = _kernel32.CreateJobObjectW(None, None)
        if not handle:
            raise OSError(ctypes.get_last_error(), "CreateJobObjectW failed")
        self._handle = handle

        info = _JOBOBJECT_EXTENDED_LIMIT_INFORMATION()
        flags = _JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        if max_memory_mb is not None and max_memory_mb > 0:
            flags |= _JOB_OBJECT_LIMIT_PROCESS_MEMORY
            info.ProcessMemoryLimit = int(max_memory_mb) * 1024 * 1024
        if max_processes is not None and max_processes > 0:
            flags |= _JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            info.BasicLimitInformation.ActiveProcessLimit = int(max_processes)
        info.BasicLimitInformation.LimitFlags = flags

        ok = _kernel32.SetInformationJobObject(
            self._handle,
            _JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
            ctypes.byref(info),
            ctypes.sizeof(info),
        )
        if not ok:
            err = ctypes.get_last_error()
            self.close()
            raise OSError(err, "SetInformationJobObject failed")

    def assign_pid(self, pid: int) -> bool:
        """Attach process by PID to this Job Object."""
        if sys.platform != "win32" or not self._handle:
            return False
        proc_handle = _kernel32.OpenProcess(
            _PROCESS_SET_QUOTA | _PROCESS_TERMINATE | _SYNCHRONIZE,
            False,
            int(pid),
        )
        if not proc_handle:
            return False
        try:
            ok = _kernel32.AssignProcessToJobObject(self._handle, proc_handle)
            self.assigned = bool(ok)
            return self.assigned
        finally:
            _kernel32.CloseHandle(proc_handle)

    def peak_memory_mb(self) -> float:
        """Query peak job memory usage in MB if supported."""
        if sys.platform != "win32" or not self._handle:
            return 0.0
        info = _JOBOBJECT_EXTENDED_LIMIT_INFORMATION()
        returned = wintypes.DWORD(0)
        ok = _kernel32.QueryInformationJobObject(
            self._handle,
            _JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
            ctypes.byref(info),
            ctypes.sizeof(info),
            ctypes.byref(returned),
        )
        if not ok:
            return 0.0
        peak_bytes = max(info.PeakProcessMemoryUsed, info.PeakJobMemoryUsed)
        return round(peak_bytes / (1024.0 * 1024.0), 4)

    def terminate(self, exit_code: int = 1) -> None:
        """Terminate all processes in the Job Object."""
        if sys.platform != "win32" or not self._handle:
            return
        _kernel32.TerminateJobObject(self._handle, exit_code)

    def close(self) -> None:
        """Close the Job Object handle (also triggers KILL_ON_JOB_CLOSE)."""
        if sys.platform == "win32" and self._handle:
            _kernel32.CloseHandle(self._handle)
            self._handle = None

    def __enter__(self) -> Win32JobObject:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()


@dataclass(frozen=True)
class WorkerExecutionResult:
    """Execution outcome together with measured wall/memory resource usage."""

    value: Any
    wall_ms: float
    memory_peak_mb: float


def _terminate_process_tree(proc: subprocess.Popen[bytes], job: Win32JobObject | None) -> None:
    if job is not None and job.assigned:
        job.terminate(1)
    try:
        proc.kill()
    except OSError:
        pass
    try:
        proc.wait(timeout=2.0)
    except subprocess.TimeoutExpired:
        pass


class _PipeDrainer:
    """Concurrently drain subprocess stdout/stderr pipes up to ``max_output_bytes + 1``."""

    def __init__(
        self,
        stdout: IO[bytes] | None,
        stderr: IO[bytes] | None,
        *,
        max_output_bytes: int,
    ) -> None:
        self._max_output_bytes = max(0, int(max_output_bytes))
        self._lock = threading.Lock()
        self._exceeded = threading.Event()
        self._total_bytes = 0
        self._stdout_chunks: list[bytes] = []
        self._stderr_chunks: list[bytes] = []
        self._stdout_thread = (
            threading.Thread(
                target=self._drain_pipe,
                args=(stdout, self._stdout_chunks),
                daemon=True,
            )
            if stdout is not None
            else None
        )
        self._stderr_thread = (
            threading.Thread(
                target=self._drain_pipe,
                args=(stderr, self._stderr_chunks),
                daemon=True,
            )
            if stderr is not None
            else None
        )

    def _drain_pipe(self, pipe: IO[bytes], chunks: list[bytes]) -> None:
        read_fn = getattr(pipe, "read1", pipe.read)
        try:
            while not self._exceeded.is_set():
                chunk = read_fn(8192)
                if not chunk:
                    break
                with self._lock:
                    remaining = (self._max_output_bytes + 1) - self._total_bytes
                    if remaining <= 0:
                        self._exceeded.set()
                        break
                    if len(chunk) > remaining:
                        chunks.append(chunk[:remaining])
                        self._total_bytes += remaining
                        self._exceeded.set()
                        break
                    chunks.append(chunk)
                    self._total_bytes += len(chunk)
                    if self._total_bytes > self._max_output_bytes:
                        self._exceeded.set()
                        break
        except (OSError, ValueError):
            pass

    def start(self) -> None:
        if self._stdout_thread is not None:
            self._stdout_thread.start()
        if self._stderr_thread is not None:
            self._stderr_thread.start()

    @property
    def exceeded(self) -> bool:
        return self._exceeded.is_set()

    def wait(self, timeout_s: float) -> bool:
        return self._exceeded.wait(timeout=timeout_s)

    def join(self, timeout: float = 2.0) -> None:
        for thread in (self._stdout_thread, self._stderr_thread):
            if thread is not None and thread.is_alive():
                thread.join(timeout=timeout)

    def stdout_alive(self) -> bool:
        return self._stdout_thread is not None and self._stdout_thread.is_alive()

    def stderr_alive(self) -> bool:
        return self._stderr_thread is not None and self._stderr_thread.is_alive()

    def output(self) -> tuple[bytes, bytes]:
        with self._lock:
            return b"".join(self._stdout_chunks), b"".join(self._stderr_chunks)


def _resolve_target(target: Callable[..., Any] | str) -> Callable[..., Any]:
    if callable(target):
        return target
    if ":" not in target:
        raise ValueError(f"Invalid target reference: {target!r}")
    mod_name, attr_path = target.split(":", 1)
    obj: Any = importlib.import_module(mod_name)
    for part in attr_path.split("."):
        obj = getattr(obj, part)
    if not callable(obj):
        raise TypeError(f"Resolved target {target!r} is not callable")
    return obj


def _run_in_process(
    target: Callable[..., T],
    args: tuple[Any, ...],
    kwargs: dict[str, Any],
    budget: ResourceBudget,
    cancellation_token: CancellationToken | None,
) -> WorkerExecutionResult:
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    result_box: dict[str, Any] = {}
    exc_box: dict[str, BaseException] = {}
    done = threading.Event()

    def _invoke() -> None:
        try:
            result_box["value"] = target(*args, **kwargs)
        except BaseException as exc:  # noqa: BLE001
            exc_box["exc"] = exc
        finally:
            done.set()

    started = time.perf_counter()
    worker = threading.Thread(target=_invoke, daemon=True)
    worker.start()

    while not done.wait(timeout=_POLL_INTERVAL_S):
        if cancellation_token is not None and cancellation_token.is_cancelled():
            raise CancelledError(cancellation_token.reason or "Operation cancelled")
        elapsed_s = time.perf_counter() - started
        if elapsed_s > budget.max_wall_time_s:
            raise BudgetExceededError(
                f"Execution exceeded wall-time budget ({budget.max_wall_time_s}s)",
                budget_kind="wall_time",
                limit=budget.max_wall_time_s,
            )

    if cancellation_token is not None and cancellation_token.is_cancelled():
        raise CancelledError(cancellation_token.reason or "Operation cancelled")

    if "exc" in exc_box:
        raise exc_box["exc"]

    wall_ms = (time.perf_counter() - started) * 1000.0
    return WorkerExecutionResult(
        value=result_box.get("value"),
        wall_ms=round(wall_ms, 4),
        memory_peak_mb=0.0,
    )


def run_with_budget(
    target: Callable[..., T] | str,
    args: tuple[Any, ...] = (),
    kwargs: dict[str, Any] | None = None,
    *,
    budget: ResourceBudget | None = None,
    cancellation_token: CancellationToken | None = None,
    execution_mode: Literal["subprocess", "in_process"] | None = None,
) -> WorkerExecutionResult:
    """Execute a callable under resource budget and cooperative cancellation.

    In ``subprocess`` mode (default), spawns a dedicated Python worker process
    attached on Windows to a Win32 Job Object enforcing ``max_memory_mb`` and
    process-tree termination, polling ``cancellation_token`` and wall time every 50ms.
    """
    eff_budget = budget or ResourceBudget()
    eff_kwargs = kwargs or {}
    mode = execution_mode or get_settings().execution_mode

    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    if mode == "in_process":
        fn = _resolve_target(target)
        return _run_in_process(fn, args, eff_kwargs, eff_budget, cancellation_token)

    # Subprocess execution mode
    target_spec: Any
    if isinstance(target, str):
        target_spec = target
    elif (
        getattr(target, "__module__", None)
        and target.__module__ != "__main__"
        and getattr(target, "__qualname__", None)
        and "<locals>" not in target.__qualname__
    ):
        target_spec = f"{target.__module__}:{target.__qualname__}"
    else:
        # Fallback for local closures or __main__-defined helpers in tests
        return _run_in_process(
            _resolve_target(target), args, eff_kwargs, eff_budget, cancellation_token
        )

    backend_dir = str(Path(__file__).resolve().parents[2])
    root_dir = str(Path(__file__).resolve().parents[3])

    with tempfile.TemporaryDirectory(
        prefix="mathmind_worker_", ignore_cleanup_errors=True
    ) as tmp_dir:
        tmp_path = Path(tmp_dir)
        in_file = tmp_path / "request.pkl"
        out_file = tmp_path / "response.pkl"

        with in_file.open("wb") as f:
            pickle.dump({"target": target_spec, "args": args, "kwargs": eff_kwargs}, f)

        env = os.environ.copy()
        existing_pp = env.get("PYTHONPATH", "")
        env["PYTHONPATH"] = os.pathsep.join(
            p for p in [backend_dir, root_dir, existing_pp] if p
        )
        env["PYTHONNOUSERSITE"] = "1"

        started = time.perf_counter()
        job: Win32JobObject | None = None
        proc: subprocess.Popen[bytes] | None = None
        drainer: _PipeDrainer | None = None
        try:
            job = Win32JobObject(max_memory_mb=eff_budget.max_memory_mb)
            proc = subprocess.Popen(
                [
                    sys.executable,
                    "-m",
                    "mathmind.core.worker_runner",
                    str(in_file),
                    str(out_file),
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                env=env,
                cwd=tmp_dir,
            )
            if not job.assign_pid(proc.pid) and sys.platform == "win32":
                # A failed assignment silently disables the memory cap and
                # process-tree limits for this worker; make it observable.
                _LOGGER.warning(
                    "Failed to assign worker PID %d to the Win32 Job Object; "
                    "memory limits are not enforced for this run",
                    proc.pid,
                )

            drainer = _PipeDrainer(
                proc.stdout,
                proc.stderr,
                max_output_bytes=eff_budget.max_output_bytes,
            )
            drainer.start()

            while proc.poll() is None:
                if cancellation_token is not None and cancellation_token.is_cancelled():
                    _terminate_process_tree(proc, job)
                    raise CancelledError(
                        cancellation_token.reason or "Operation cancelled"
                    )
                if drainer.exceeded:
                    _terminate_process_tree(proc, job)
                    raise BudgetExceededError(
                        f"Worker output exceeded {eff_budget.max_output_bytes} bytes",
                        budget_kind="output_bytes",
                        limit=eff_budget.max_output_bytes,
                    )
                elapsed_s = time.perf_counter() - started
                if elapsed_s > eff_budget.max_wall_time_s:
                    _terminate_process_tree(proc, job)
                    raise BudgetExceededError(
                        f"Worker exceeded wall-time budget ({eff_budget.max_wall_time_s}s)",
                        budget_kind="wall_time",
                        limit=eff_budget.max_wall_time_s,
                    )
                drainer.wait(_POLL_INTERVAL_S)

            drainer.join(timeout=2.0)
            stdout_bytes, stderr_bytes = drainer.output()
            peak_mb = job.peak_memory_mb() if job is not None else 0.0
            wall_ms = (time.perf_counter() - started) * 1000.0

            if cancellation_token is not None and cancellation_token.is_cancelled():
                raise CancelledError(
                    cancellation_token.reason or "Operation cancelled"
                )

            if (
                drainer.exceeded
                or len(stdout_bytes) + len(stderr_bytes) > eff_budget.max_output_bytes
            ):
                raise BudgetExceededError(
                    f"Worker output exceeded {eff_budget.max_output_bytes} bytes",
                    budget_kind="output_bytes",
                    limit=eff_budget.max_output_bytes,
                )

            if out_file.exists():
                if out_file.stat().st_size > max(eff_budget.max_output_bytes * 8, 2097152):
                    raise BudgetExceededError(
                        "Worker serialized result exceeded output limit",
                        budget_kind="output_bytes",
                        limit=eff_budget.max_output_bytes,
                    )
                with out_file.open("rb") as f:
                    resp = pickle.load(f)
                if resp.get("ok"):
                    return WorkerExecutionResult(
                        value=resp["value"],
                        wall_ms=round(wall_ms, 4),
                        memory_peak_mb=peak_mb,
                    )
                exc_obj = resp.get("exception")
                if isinstance(exc_obj, BaseException):
                    raise exc_obj
                raise MathMindError(resp.get("error", "Worker execution failed"))

            stderr_text = stderr_bytes.decode("utf-8", errors="replace").strip()
            if proc.returncode != 0:
                if "MemoryError" in stderr_text or peak_mb >= eff_budget.max_memory_mb * 0.9:
                    raise BudgetExceededError(
                        f"Worker exceeded memory budget ({eff_budget.max_memory_mb} MB)",
                        budget_kind="memory",
                        limit=eff_budget.max_memory_mb,
                    )
                raise MathMindError(
                    f"Worker exited with code {proc.returncode}: {stderr_text[:500]}"
                )
            raise MathMindError("Worker finished without producing an output payload")
        finally:
            if proc is not None:
                if proc.poll() is None:
                    _terminate_process_tree(proc, job)
                else:
                    try:
                        proc.wait(timeout=2.0)
                    except (OSError, subprocess.TimeoutExpired):
                        pass
            if drainer is not None:
                drainer.join(timeout=1.0)
            if proc is not None:
                for pipe, alive in (
                    (proc.stdout, drainer.stdout_alive() if drainer else False),
                    (proc.stderr, drainer.stderr_alive() if drainer else False),
                ):
                    if pipe is not None and not alive:
                        try:
                            pipe.close()
                        except OSError:
                            pass
            if job is not None:
                job.close()


def _worker_entrypoint(in_path: Path, out_path: Path) -> int:
    try:
        with in_path.open("rb") as f:
            payload = pickle.load(f)
        fn = _resolve_target(payload["target"])
        value = fn(*payload.get("args", ()), **payload.get("kwargs", {}))
        with out_path.open("wb") as f:
            pickle.dump({"ok": True, "value": value}, f)
        return 0
    except BaseException as exc:  # noqa: BLE001
        try:
            with out_path.open("wb") as f:
                pickle.dump(
                    {
                        "ok": False,
                        "exception": exc,
                        "error": f"{type(exc).__name__}: {exc}\n{traceback.format_exc()}",
                    },
                    f,
                )
        except Exception:
            with out_path.open("wb") as f:
                pickle.dump(
                    {
                        "ok": False,
                        "exception": None,
                        "error": f"{type(exc).__name__}: {exc}",
                    },
                    f,
                )
        return 1


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.stderr.write("Usage: python -m mathmind.core.worker_runner <in.pkl> <out.pkl>\n")
        sys.exit(2)
    sys.exit(_worker_entrypoint(Path(sys.argv[1]), Path(sys.argv[2])))
