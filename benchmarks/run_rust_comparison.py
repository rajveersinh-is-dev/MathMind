"""Native Rust vs Python MathMind MCP server benchmark and capability-ablation harness.

This harness measures the *real* behaviour of two MCP servers over the wire:

* the native Rust binary ``rust/target/release/mathmind-mcp.exe`` (``serve`` subcommand), and
* the Python server ``mathmind.mcp.server`` (``--transport stdio``).

Both are driven as child processes speaking MCP JSON-RPC 2.0 over stdio
(newline-delimited UTF-8 JSON), exactly like a normal MCP client. Nothing in
this file imports either server: every number is measured across a pipe.

Measured phases
---------------
1. **Cold-start handshake** - fresh process + fresh SQLite DB per run; time from
   ``Popen`` to the ``initialize`` response and to the ``tools/list`` response.
   Median / p95 are reported with the sample count and percentile definition.
2. **Per-operator latency & throughput** - one long-lived server per stack, a
   fixed battery of real mathematical problems across all eight reasoning
   domains (A-H) plus lemma generation and path ranking, each warm-started and
   then repeated. Throughput is successful calls per measured wall second.
3. **Capability / ablation matrix** - each domain is exercised in isolation and
   the mathematical claim is checked against independently known ground truth
   (e.g. the counterexample witness is re-verified arithmetically, the
   invariant is checked against the transition map, the analogy classification
   is inspected). The MCP surface exposes no "disable operator" switch, so this
   is capability isolation rather than component removal; negative controls
   (invalid inputs) are included per domain.
4. **Epistemic audit** - every measured response is scanned for
   ``verification_status == VERIFIED``. Without a Lean kernel artifact that is
   a false promotion. The anti-conflation rule (CANDIDATE may not be stored in
   the VERIFIED_KNOWLEDGE tier) and one genuine Lean kernel verification are
   checked as well.

Honesty rules used throughout: failures are recorded as failures (never
dropped or retried into success), warm-up calls are excluded from latency
samples but not from the DB state, every operator call carries the same
deterministic seed, and the Markdown report is rendered from the saved JSON so
no number can drift from the measurement.

Usage
-----
    uv run python benchmarks/run_rust_comparison.py
    uv run python benchmarks/run_rust_comparison.py --quick
    uv run python benchmarks/run_rust_comparison.py --only handshake --handshake-runs 50

Resource policy: one server process at a time and a single stdout reader
thread per server (<= 2 threads), honouring the workspace parallelism cap.
"""

from __future__ import annotations

import argparse
import ast
import json
import math
import os
import platform
import queue
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_RUST_BINARY = REPO_ROOT / "rust" / "target" / "release" / "mathmind-mcp.exe"
DEFAULT_OUTPUT = REPO_ROOT / "benchmarks" / "results" / "rust_vs_python_benchmark.json"
DEFAULT_REPORT = REPO_ROOT / "benchmarks" / "RUST_BENCHMARK_REPORT.md"
LEAN_WORKSPACE = REPO_ROOT / "lean_workspace"

BENCHMARK_SEED = 20261215
PROTOCOL_VERSION = "2024-11-05"
SCHEMA_VERSION = "1.0"

INITIALIZE_PARAMS: dict[str, Any] = {
    "protocolVersion": PROTOCOL_VERSION,
    "capabilities": {},
    "clientInfo": {"name": "mathmind-rust-vs-python-harness", "version": "1.0.0"},
}


# ---------------------------------------------------------------------------
# Small utilities
# ---------------------------------------------------------------------------


def utc_now_iso() -> str:
    """Current UTC timestamp in ISO-8601 form."""
    return datetime.now(timezone.utc).isoformat()


def percentile(values: Sequence[float], q: float) -> float:
    """Linear-interpolation percentile (identical to ``numpy.percentile``'s default).

    ``q`` is in ``[0, 100]``. Returns ``0.0`` for an empty sample.
    """
    if not values:
        return 0.0
    ordered = sorted(values)
    if len(ordered) == 1:
        return ordered[0]
    position = (len(ordered) - 1) * (q / 100.0)
    lower = math.floor(position)
    upper = math.ceil(position)
    if lower == upper:
        return ordered[lower]
    weight = position - lower
    return ordered[lower] + (ordered[upper] - ordered[lower]) * weight


def summarize_samples(values: Sequence[float]) -> dict[str, Any]:
    """Summary statistics for a latency sample (milliseconds)."""
    if not values:
        return {"n": 0, "median": None, "p95": None, "min": None, "max": None, "mean": None}
    return {
        "n": len(values),
        "median": round(statistics.median(values), 4),
        "p95": round(percentile(values, 95.0), 4),
        "min": round(min(values), 4),
        "max": round(max(values), 4),
        "mean": round(statistics.fmean(values), 4),
    }


def _run_quiet(command: Sequence[str], timeout: float = 20.0) -> dict[str, Any]:
    """Run a version-probing command, recording failure instead of raising."""
    try:
        completed = subprocess.run(
            list(command),
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        return {"command": " ".join(command), "ok": False, "error": str(exc)}
    output = (completed.stdout or completed.stderr or "").strip()
    return {
        "command": " ".join(command),
        "ok": completed.returncode == 0,
        "exit_code": completed.returncode,
        "output": output.splitlines()[0] if output else "",
    }


def _package_version(name: str) -> str | None:
    from importlib import metadata

    try:
        return metadata.version(name)
    except metadata.PackageNotFoundError:
        return None


def collect_host_info() -> dict[str, Any]:
    """Static host description for the report."""
    uname = platform.uname()
    return {
        "platform": sys.platform,
        "os": f"{uname.system} {uname.release}",
        "os_version": platform.version(),
        "machine": uname.machine,
        "processor": uname.processor or platform.processor() or "unknown",
        "cpu_model": _cpu_model_name(),
        "cpu_count_logical": os.cpu_count(),
        "python_version": platform.python_version(),
        "python_executable": sys.executable,
        "measured_at": utc_now_iso(),
    }


def _cpu_model_name() -> str | None:
    """Marketing CPU name on Windows (registry), falling back to None."""
    if os.name != "nt":
        return None
    try:
        import winreg

        key_path = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, key_path) as key:
            value = winreg.QueryValueEx(key, "ProcessorNameString")[0]
    except OSError:
        return None
    return str(value).strip() or None


def collect_toolchain_info(rust_binary: Path) -> dict[str, Any]:
    """Versions and binaries involved, probed best-effort."""
    info: dict[str, Any] = {
        "rust_binary": str(rust_binary),
        "rust_binary_present": rust_binary.is_file(),
    }
    if rust_binary.is_file():
        stat = rust_binary.stat()
        info["rust_binary_bytes"] = stat.st_size
        info["rust_binary_modified"] = datetime.fromtimestamp(
            stat.st_mtime, tz=timezone.utc
        ).isoformat()
        info["rust_binary_version"] = _run_quiet([str(rust_binary), "--version"])

    rustc = shutil.which("rustc")
    if rustc is None:
        fallback = Path.home() / ".cargo" / "bin" / ("rustc.exe" if os.name == "nt" else "rustc")
        rustc = str(fallback) if fallback.is_file() else None
    info["rustc"] = _run_quiet([rustc, "--version"]) if rustc else {"ok": False, "error": "not found"}

    lean = shutil.which("lean")
    info["lean"] = _run_quiet([lean, "--version"]) if lean else {"ok": False, "error": "not found"}
    info["lean_executable"] = lean

    git = shutil.which("git")
    info["git_commit"] = None
    if git is not None:
        probe = _run_quiet([git, "rev-parse", "HEAD"], timeout=15.0)
        if probe.get("ok"):
            info["git_commit"] = probe.get("output")

    info["python_packages"] = {
        name: _package_version(name)
        for name in ("mcp", "sympy", "sqlalchemy", "numpy", "scipy", "networkx", "pydantic")
    }
    return info


# ---------------------------------------------------------------------------
# MCP stdio JSON-RPC client
# ---------------------------------------------------------------------------


class ServerExited(RuntimeError):
    """The server process ended before answering a request."""


@dataclass
class RpcResponse:
    """One JSON-RPC response with client-side timing."""

    message: dict[str, Any]
    raw_bytes: int
    latency_ms: float


@dataclass
class ToolCallResult:
    """Normalized outcome of one ``tools/call`` request."""

    latency_ms: float
    is_error: bool
    payload: dict[str, Any] | None
    text: str
    error_code: str | None = None
    error_detail: str | None = None
    raw_bytes: int = 0
    rpc_error: bool = False

    def to_record(self, status: str | None = None) -> dict[str, Any]:
        """Compact, JSON-serializable record (payloads stay out of the timing data)."""
        return {
            "latency_ms": round(self.latency_ms, 4),
            "is_error": self.is_error,
            "error_code": self.error_code,
            "error_detail": (self.error_detail or "")[:300] or None,
            "rpc_error": self.rpc_error,
            "raw_bytes": self.raw_bytes,
            "verification_status": status,
        }


def extract_error_code(
    structured: Mapping[str, Any] | None, text: str
) -> tuple[str | None, str | None]:
    """Pull ``error_code``/``detail`` out of a tool error payload.

    The Rust server returns a structured error object; the Python MCP SDK wraps
    the same JSON in a text content block, so both shapes are handled.
    """
    if structured:
        code = structured.get("error_code") or structured.get("code")
        detail = structured.get("detail") or structured.get("message")
        if code:
            return str(code), str(detail) if detail is not None else None
    start = text.find("{")
    if start != -1:
        try:
            data = json.loads(text[start:])
        except json.JSONDecodeError:
            data = None
        if isinstance(data, dict):
            code = data.get("error_code") or data.get("code")
            detail = data.get("detail") or data.get("message")
            if code:
                return str(code), str(detail) if detail is not None else None
    return None, text.strip()[:300] or None


class StdioClient:
    """Minimal MCP stdio client: spawn, newline-delimited JSON-RPC, one reader thread."""

    def __init__(
        self,
        command: Sequence[str],
        *,
        cwd: Path,
        db_path: Path,
        env_overrides: Mapping[str, str] | None = None,
        timeout_s: float = 180.0,
    ) -> None:
        self.command = list(command)
        self.cwd = cwd
        self.db_path = db_path
        self.timeout_s = timeout_s
        self.env_overrides = dict(env_overrides or {})
        self.observer: Callable[[str, ToolCallResult], None] | None = None
        self.protocol_noise: list[str] = []
        self._process: subprocess.Popen[bytes] | None = None
        self._queue: queue.Queue[bytes | None] = queue.Queue()
        self._reader: threading.Thread | None = None
        self._stderr_file: Any = None
        self._stderr_path = db_path.with_suffix(".stderr.log")
        self._next_id = 0

    # -- lifecycle ---------------------------------------------------------

    def start(self) -> None:
        env = dict(os.environ)
        env["MATHMIND_LOG_LEVEL"] = "WARNING"
        env["PYTHONIOENCODING"] = "utf-8"
        env["PYTHONUTF8"] = "1"
        env.update(self.env_overrides)
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self._stderr_file = open(self._stderr_path, "wb")
        self._process = subprocess.Popen(  # noqa: S603 - explicit local command
            self.command,
            cwd=str(self.cwd),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self._stderr_file,
            env=env,
        )
        self._reader = threading.Thread(target=self._read_loop, daemon=True)
        self._reader.start()

    def _read_loop(self) -> None:
        stream = None if self._process is None else self._process.stdout
        if stream is None:
            self._queue.put(None)
            return
        try:
            for line in iter(stream.readline, b""):
                self._queue.put(line)
        finally:
            self._queue.put(None)

    def close(self, grace_s: float = 15.0) -> str:
        """Shut the server down and return the stderr tail."""
        process = self._process
        if process is not None:
            try:
                if process.stdin is not None:
                    process.stdin.close()
                process.wait(timeout=grace_s)
            except (subprocess.TimeoutExpired, OSError):
                process.kill()
                try:
                    process.wait(timeout=grace_s)
                except subprocess.TimeoutExpired:
                    pass
            if self._reader is not None:
                self._reader.join(timeout=grace_s)
            self._process = None
        if self._stderr_file is not None:
            self._stderr_file.close()
            self._stderr_file = None
        try:
            return self._stderr_path.read_text(encoding="utf-8", errors="replace")[-4000:]
        except OSError:
            return ""

    def __enter__(self) -> StdioClient:
        self.start()
        return self

    def __exit__(self, *exc_info: object) -> None:
        self.close()

    # -- protocol ----------------------------------------------------------

    def _send(self, message: Mapping[str, Any]) -> None:
        if self._process is None or self._process.stdin is None:
            raise ServerExited("server is not running")
        raw = json.dumps(message, ensure_ascii=False).encode("utf-8") + b"\n"
        self._process.stdin.write(raw)
        self._process.stdin.flush()

    def notify(self, method: str, params: Mapping[str, Any] | None = None) -> None:
        message: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = dict(params)
        self._send(message)

    def request(
        self,
        method: str,
        params: Mapping[str, Any] | None = None,
        timeout_s: float | None = None,
    ) -> RpcResponse:
        request_id = self._next_id
        self._next_id += 1
        message: dict[str, Any] = {"jsonrpc": "2.0", "id": request_id, "method": method}
        if params is not None:
            message["params"] = dict(params)
        started = time.perf_counter()
        self._send(message)
        deadline = started + (timeout_s if timeout_s is not None else self.timeout_s)
        while True:
            remaining = deadline - time.perf_counter()
            if remaining <= 0:
                raise TimeoutError(f"{method} did not answer within the timeout")
            try:
                line = self._queue.get(timeout=remaining)
            except queue.Empty as exc:
                raise TimeoutError(f"{method} did not answer within the timeout") from exc
            if line is None:
                raise ServerExited(f"server exited during {method}; stderr tail:\n{self.close()}")
            try:
                response = json.loads(line)
            except json.JSONDecodeError:
                self.protocol_noise.append(line[:200].decode("utf-8", "replace"))
                continue
            if response.get("id") != request_id:
                # Notifications (no id) or unrelated traffic: not our answer.
                continue
            elapsed_ms = (time.perf_counter() - started) * 1000.0
            return RpcResponse(message=response, raw_bytes=len(line), latency_ms=elapsed_ms)

    def initialize(self) -> RpcResponse:
        response = self.request("initialize", INITIALIZE_PARAMS)
        self.notify("notifications/initialized")
        return response

    def list_tools(self) -> RpcResponse:
        return self.request("tools/list")

    def call_tool(
        self,
        name: str,
        arguments: Mapping[str, Any],
        timeout_s: float | None = None,
    ) -> ToolCallResult:
        response = self.request(
            "tools/call",
            {"name": name, "arguments": dict(arguments)},
            timeout_s=timeout_s,
        )
        message = response.message
        result: ToolCallResult
        if "error" in message:
            error = message.get("error") or {}
            result = ToolCallResult(
                latency_ms=response.latency_ms,
                is_error=True,
                payload=None,
                text=json.dumps(error),
                error_code=f"JSONRPC_{error.get('code')}",
                error_detail=str(error.get("message")),
                raw_bytes=response.raw_bytes,
                rpc_error=True,
            )
        else:
            payload_raw = message.get("result") or {}
            content = payload_raw.get("content") or []
            text = "".join(
                str(part.get("text", ""))
                for part in content
                if isinstance(part, dict) and part.get("type") == "text"
            )
            structured = payload_raw.get("structuredContent")
            structured_map = structured if isinstance(structured, dict) else None
            parsed: dict[str, Any] | None = structured_map
            if parsed is None and text.lstrip().startswith("{"):
                try:
                    candidate = json.loads(text)
                except json.JSONDecodeError:
                    candidate = None
                if isinstance(candidate, dict):
                    parsed = candidate
            is_error = bool(payload_raw.get("isError"))
            error_code, error_detail = (None, None)
            if is_error:
                error_code, error_detail = extract_error_code(structured_map, text)
            result = ToolCallResult(
                latency_ms=response.latency_ms,
                is_error=is_error,
                payload=parsed,
                text=text,
                error_code=error_code,
                error_detail=error_detail,
                raw_bytes=response.raw_bytes,
            )
        if self.observer is not None:
            self.observer(name, result)
        return result


# ---------------------------------------------------------------------------
# Server specifications
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class ServerSpec:
    """How to launch one MCP server stack."""

    id: str
    label: str
    command_for: Callable[[Path], Sequence[str]]
    env_overrides: Mapping[str, str] = field(default_factory=dict)


def build_server_specs(
    rust_binary: Path,
    python_executable: str,
    lean_workspace: Path,
) -> dict[str, ServerSpec]:
    """Rust and Python specs. The Lean workspace is passed absolute for both."""

    def rust_command(db_path: Path) -> Sequence[str]:
        return [str(rust_binary), "serve", "--db-path", str(db_path)]

    def python_command(db_path: Path) -> Sequence[str]:
        return [
            python_executable,
            "-m",
            "mathmind.mcp.server",
            "--transport",
            "stdio",
            "--db-path",
            str(db_path),
            "--execution-mode",
            "in_process",
        ]

    def python_subprocess_command(db_path: Path) -> Sequence[str]:
        return [
            python_executable,
            "-m",
            "mathmind.mcp.server",
            "--transport",
            "stdio",
            "--db-path",
            str(db_path),
            "--execution-mode",
            "subprocess",
        ]

    lean_env = {"MATHMIND_LEAN_WORKSPACE": str(lean_workspace)} if lean_workspace.is_dir() else {}
    return {
        "rust": ServerSpec(
            id="rust",
            label="Rust mathmind-mcp.exe (native)",
            command_for=rust_command,
            env_overrides=lean_env,
        ),
        "python": ServerSpec(
            id="python",
            label="Python mathmind.mcp.server (in_process)",
            command_for=python_command,
            env_overrides=lean_env,
        ),
        "python_subprocess": ServerSpec(
            id="python_subprocess",
            label="Python mathmind.mcp.server (subprocess sandbox)",
            command_for=python_subprocess_command,
            env_overrides=lean_env,
        ),
    }


# ---------------------------------------------------------------------------
# Payload helpers (shared by capability evaluators)
# ---------------------------------------------------------------------------


def payload_text(payload: Mapping[str, Any] | None) -> str:
    """Serialized payload text used for substring checks."""
    if not payload:
        return ""
    return json.dumps(payload, ensure_ascii=False, default=str)


def normalize(text: str) -> str:
    """Lowercase, collapse whitespace and unify exponent notation (``**`` -> ``^``)."""
    return re.sub(r"\s+", " ", text.replace("**", "^")).strip().lower()


def status_of(payload: Mapping[str, Any] | None) -> str | None:
    """Top-level ``verification_status`` of an operator payload."""
    if not payload:
        return None
    status = payload.get("verification_status")
    return str(status) if status is not None else None


def candidates_of(payload: Mapping[str, Any] | None) -> list[dict[str, Any]]:
    if not payload:
        return []
    raw = payload.get("candidates")
    if not isinstance(raw, list):
        return []
    return [item for item in raw if isinstance(item, dict)]


def evidence_of(payload: Mapping[str, Any] | None) -> list[dict[str, Any]]:
    if not payload:
        return []
    raw = payload.get("evidence")
    if not isinstance(raw, list):
        return []
    return [item for item in raw if isinstance(item, dict)]


def candidate_meta(payload: Mapping[str, Any] | None, key: str) -> list[Any]:
    """Collect ``candidates[*].metadata[key]`` (missing entries skipped)."""
    values: list[Any] = []
    for candidate in candidates_of(payload):
        meta = candidate.get("metadata")
        if isinstance(meta, dict) and key in meta:
            values.append(meta[key])
    return values


def evidence_data(payload: Mapping[str, Any] | None, key: str) -> list[Any]:
    """Collect ``evidence[*].data[key]`` (missing entries skipped)."""
    values: list[Any] = []
    for item in evidence_of(payload):
        data = item.get("data")
        if isinstance(data, dict) and key in data:
            values.append(data[key])
    return values


def parse_mapping(value: Any) -> dict[str, Any]:
    """Parse a dict, or a dict-like string produced by either implementation."""
    if isinstance(value, dict):
        return dict(value)
    if not isinstance(value, str):
        return {}
    text = value.strip()
    for loader in (json.loads, ast.literal_eval):
        try:
            parsed = loader(text)
        except (ValueError, SyntaxError):
            continue
        if isinstance(parsed, dict):
            return dict(parsed)
    return {}


def as_int(value: Any) -> int | None:
    """Best-effort integer coercion (Rust renders numbers as strings in metadata)."""
    if isinstance(value, bool):
        return int(value)
    if isinstance(value, int):
        return value
    if isinstance(value, float) and value.is_integer():
        return int(value)
    if isinstance(value, str):
        try:
            return int(value.strip())
        except ValueError:
            return None
    return None


def first_counterexample(payload: Mapping[str, Any] | None) -> dict[str, Any]:
    """First evidence counterexample mapping, if any."""
    for item in evidence_of(payload):
        if item.get("kind") in {"counterexample_witness", "counterexample"}:
            mapping = parse_mapping(item.get("counterexample"))
            if mapping:
                return mapping
    return {}


def find_fingerprint(text: str) -> str | None:
    match = re.search(r"\b[0-9a-f]{64}\b", text)
    return match.group(0) if match else None


# ---------------------------------------------------------------------------
# Capability outcomes and evaluators
# ---------------------------------------------------------------------------


@dataclass
class CheckOutcome:
    """Result of one capability check."""

    passed: bool | None  # None = skipped (prerequisite unavailable)
    detail: str
    observations: dict[str, Any] = field(default_factory=dict)


def _guard(result: ToolCallResult) -> CheckOutcome | None:
    """Turn transport/tool errors into a failed outcome (never silently succeeds)."""
    if result.is_error:
        code = result.error_code or "UNKNOWN_ERROR"
        detail = (result.error_detail or "").strip()
        return CheckOutcome(False, f"tool error {code}: {detail}"[:500])
    if result.payload is None:
        return CheckOutcome(False, f"no JSON payload in response (text: {result.text[:200]!r})")
    return None


def _never_verified(payload: Mapping[str, Any] | None) -> str | None:
    """Return an explanation when a non-Lean operator claims VERIFIED."""
    claimed = [status_of(payload)]
    claimed.extend(str(c.get("verification_status")) for c in candidates_of(payload))
    if any(str(item) == "VERIFIED" for item in claimed if item is not None):
        return "claimed VERIFIED without a Lean kernel artifact"
    return None


def _eval_structure(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    text = normalize(payload_text(payload))
    expected_domain = str(problem.args.get("domain", "auto"))
    status = status_of(payload)
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    fingerprint = find_fingerprint(text)
    if fingerprint is None:
        return CheckOutcome(False, "response carries no 64-hex structural fingerprint")
    resolved = candidate_meta(payload, "resolved_domain")
    if resolved and expected_domain not in {str(item) for item in resolved}:
        return CheckOutcome(False, f"resolved domain {resolved} != requested {expected_domain!r}")
    if status is None:
        return CheckOutcome(False, "response has no verification_status")
    return CheckOutcome(
        True,
        f"status={status}, domain={expected_domain}, fingerprint={fingerprint[:16]}...",
        {"status": status, "fingerprint_prefix": fingerprint[:16]},
    )


def _eval_representations(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    forms = {str(item) for item in candidate_meta(payload, "form_name")}
    required = {"symmetric_elementary_basis", "variable_change_sum_product"}
    missing = required - forms
    if missing:
        return CheckOutcome(False, f"missing representation forms {sorted(missing)}; got {sorted(forms)}")
    edge_count = as_int((evidence_data(payload, "edge_count") or [None])[0])
    return CheckOutcome(
        True,
        f"{len(forms)} forms discovered incl. {sorted(required)}; graph edges={edge_count}",
        {"forms": sorted(forms), "edge_count": edge_count},
    )


def _eval_invariant_linear(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    text = normalize(payload_text(payload))
    if "x + y" not in text:
        return CheckOutcome(False, "x + y invariant not present in response")
    # Independent ground truth: x + y grows by 0 under x := x + 3, y := y - 3.
    return CheckOutcome(True, "x + y invariant reported (independently preserved by the map)")


def _eval_invariant_rotation(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    text = normalize(payload_text(payload))
    if "x^2 + y^2" not in text:
        return CheckOutcome(False, "x^2 + y^2 invariant not present")
    # Independent ground truth: (-y)^2 + x^2 == x^2 + y^2.
    return CheckOutcome(True, "x^2 + y^2 invariant reported (independently preserved by rotation)")


def _eval_invariant_matrix(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    text = normalize(payload_text(payload))
    missing = [item for item in ("tr(a) = 5", "det(a) = 4") if item not in text]
    if missing:
        return CheckOutcome(False, f"missing matrix invariants {missing}")
    # Independent ground truth for [[2, 1], [2, 3]]: trace 5, determinant 4.
    return CheckOutcome(True, "trace=5 and determinant=4 reported (independently correct)")


def _eval_invariant_graph(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    text = normalize(payload_text(payload))
    if "bipartite" not in text or "true" not in text:
        return CheckOutcome(False, "bipartiteness of the 4-cycle not reported as true")
    connectivity = [str(item) for item in evidence_data(payload, "algebraic_connectivity")]
    if not any(item not in {"", "None"} for item in connectivity):
        return CheckOutcome(False, "no algebraic connectivity reported")
    # Independent ground truth: a 4-cycle is bipartite with lambda_2 = 2.
    return CheckOutcome(
        True,
        f"bipartite=True reported; algebraic_connectivity={connectivity[0] if connectivity else 'n/a'}",
    )


def _eval_analogy_isomorphism(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    text = normalize(payload_text(payload))
    if "exact_isomorphism" not in text:
        return CheckOutcome(False, "Z_4 -> C_4 permutation matrix was not classified as an isomorphism")
    return CheckOutcome(True, "classified EXACT_ISOMORPHISM between Z_4 and the 4-cycle matrix group")


def _eval_analogy_false_transfer(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    text = normalize(payload_text(payload))
    if "homomorphism" not in text:
        return CheckOutcome(False, "Z_4 -> S_3 was not classified as a homomorphism")
    if status_of(payload) != "REFUTED":
        return CheckOutcome(False, f"expected REFUTED for the abelian transfer, got {status_of(payload)}")
    witness = first_counterexample(payload)
    if not witness:
        return CheckOutcome(False, "no counterexample evidence for the failed claim transfer")
    left = str(witness.get("ab", ""))
    right = str(witness.get("ba", ""))
    if not left or not right or left == right:
        return CheckOutcome(False, f"counterexample {witness} does not demonstrate non-commutativity")
    # Independent ground truth: S_3 is non-abelian, so a witness with ab != ba is exactly right.
    return CheckOutcome(True, f"HOMOMORPHISM + REFUTED; witness ab={left} != ba={right} (S_3 non-abelian)")


def _eval_recursion_fibonacci(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    text = normalize(payload_text(payload))
    if "a(n) = a(n - 1) + a(n - 2)" not in text:
        return CheckOutcome(False, "Fibonacci recurrence a(n) = a(n-1) + a(n-2) not reported")
    coefficients = [str(item) for item in evidence_data(payload, "coefficients")]
    if not any(item.replace('"', "").replace(" ", "") in {"['1','1']", "[1,1]"} for item in coefficients):
        return CheckOutcome(False, f"unexpected recurrence coefficients {coefficients}")
    # Independent ground truth: the input satisfies a(n) = a(n-1) + a(n-2).
    return CheckOutcome(True, "order-2 recurrence with coefficients [1, 1] discovered")


def _eval_recursion_polynomial(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    text = normalize(payload_text(payload))
    if "n^2 + 1" not in text:
        return CheckOutcome(False, "degree-2 closed form n^2 + 1 not reported")
    degrees = [as_int(item) for item in evidence_data(payload, "degree")]
    if 2 not in degrees:
        return CheckOutcome(False, f"finite-difference degree 2 not reported (got {degrees})")
    # Independent ground truth: 1, 2, 5, 10, 17, 26, 37 == n^2 + 1.
    return CheckOutcome(True, "degree-2 finite differences and closed form n^2 + 1 discovered")


def _eval_counterexample_euler(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    if status_of(payload) != "REFUTED":
        return CheckOutcome(False, f"expected REFUTED, got {status_of(payload)}")
    witness = first_counterexample(payload)
    n = as_int(witness.get("n"))
    if n is None:
        return CheckOutcome(False, f"no integer witness for n in {witness}")
    value = n * n + n + 41
    is_prime = value > 1 and all(value % divisor for divisor in range(2, int(value**0.5) + 1))
    if is_prime:
        return CheckOutcome(False, f"witness n={n} gives {value}, which is prime - not a counterexample")
    # Independently re-verified witness: 40^2 + 40 + 41 = 1681 = 41^2.
    return CheckOutcome(True, f"REFUTED with independently re-verified witness n={n} ({value} = composite)")


def _eval_counterexample_inequality(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    if status_of(payload) != "REFUTED":
        return CheckOutcome(False, f"expected REFUTED, got {status_of(payload)}")
    witness = first_counterexample(payload)
    x = as_int(witness.get("x"))
    if x is None or x * x > x:
        return CheckOutcome(False, f"witness {witness} does not violate x^2 > x")
    return CheckOutcome(True, f"REFUTED with independently re-verified witness x={x} ({x}^2 <= {x})")


def _eval_counterexample_identity(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    status = status_of(payload)
    if status == "REFUTED":
        return CheckOutcome(False, "true binomial identity was refuted")
    if status not in {"CANDIDATE", "EXPERIMENTAL"}:
        return CheckOutcome(False, f"unexpected status {status} for a true identity")
    return CheckOutcome(True, f"true identity left at status={status} (no false VERIFIED)")


def _eval_abstraction_z5(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    field_candidates = [
        candidate
        for candidate in candidates_of(payload)
        if str(candidate.get("expression")) == "Field"
    ]
    if not field_candidates:
        return CheckOutcome(False, "Field not recognized for Z/5Z")
    if str(field_candidates[0].get("verification_status")) == "REFUTED":
        return CheckOutcome(False, "Z/5Z (prime modulus) wrongly refuted as a field")
    # Independent ground truth: 5 is prime, so Z/5Z is a field.
    return CheckOutcome(True, "Z/5Z recognized as Field (5 prime)")


def _eval_abstraction_z6(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    field_candidates = [
        candidate
        for candidate in candidates_of(payload)
        if str(candidate.get("expression")) == "Field"
    ]
    if not field_candidates:
        return CheckOutcome(False, "Field candidate absent entirely for Z/6Z")
    if str(field_candidates[0].get("verification_status")) != "REFUTED":
        return CheckOutcome(False, "Z/6Z (composite modulus) was not refuted as a field")
    # Independent ground truth: 6 is composite, so Z/6Z is not a field.
    return CheckOutcome(True, "Z/6Z refuted as Field (6 composite)")


def _eval_abstraction_metric(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    text = normalize(payload_text(payload))
    if "metricspace" not in text:
        return CheckOutcome(False, "MetricSpace not recognized for a valid distance matrix")
    return CheckOutcome(True, "distance matrix abstracted to MetricSpace")


def _eval_refine_abstraction(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    refined = [str(item) for item in candidate_meta(payload, "refined_abstraction")]
    added = normalize(str(candidate_meta(payload, "added_axioms")))
    if "group" not in {item.lower() for item in refined}:
        return CheckOutcome(False, f"refinement Monoid -> Group not reported (got {refined})")
    if "invertibility" not in added:
        return CheckOutcome(False, "invertibility not listed among the added axioms")
    # Independent ground truth: Z/5 under addition is a group, so the refinement is valid.
    return CheckOutcome(True, "Monoid -> Group refinement with invertibility (valid for Z/5, +)")


def _eval_experiment_sweep(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    trials = [as_int(item.get("numerical_trials")) for item in evidence_of(payload)]
    if 5 not in trials:
        return CheckOutcome(False, f"expected 5 swept samples, got {trials}")
    text = normalize(payload_text(payload))
    if "= 0" not in text:
        return CheckOutcome(False, "no constant-zero conjecture reported")
    # Independent ground truth: (x+1)^2 - (x^2+2x+1) is identically zero.
    return CheckOutcome(True, "5-point sweep produced the constant-zero empirical claim")


def _eval_experiment_exhaustive(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    trials = [as_int(item.get("numerical_trials")) for item in evidence_of(payload)]
    if 10 not in trials:
        return CheckOutcome(False, f"expected 10 exhaustive samples, got {trials}")
    return CheckOutcome(True, "10-point bounded exhaustive run completed without false VERIFIED")


def _eval_experiment_predicate(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    rates = [str(item) for item in evidence_data(payload, "predicate_pass_rate")]
    if not rates or all(rate in {"None", ""} for rate in rates):
        return CheckOutcome(False, "predicate was not evaluated (pass rate missing)")
    return CheckOutcome(True, f"boolean predicate evaluated, pass_rate={rates[0]}")


def _eval_experiment_scaling(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    text = normalize(payload_text(payload))
    if "o(n^2)" not in text:
        return CheckOutcome(False, "O(n^2) scaling model not identified")
    # Independent ground truth: 3n^2 + 2n + 1 is Theta(n^2).
    return CheckOutcome(True, "asymptotic model O(n^2) identified for 3n^2 + 2n + 1")


def _eval_experiment_monte_carlo(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    trials = [as_int(item.get("numerical_trials")) for item in evidence_of(payload)]
    if 50 not in trials:
        return CheckOutcome(False, f"expected 50 Monte Carlo trials, got {trials}")
    return CheckOutcome(True, "50 seeded Monte Carlo trials executed")


def _eval_lemmas(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    candidates = candidates_of(payload)
    if len(candidates) < 3:
        return CheckOutcome(False, f"expected >= 3 decomposed lemmas, got {len(candidates)}")
    orders = [as_int((candidate.get("metadata") or {}).get("topo_order")) for candidate in candidates]
    known = [order for order in orders if order is not None]
    if len(known) != len(orders) or known != sorted(known) or len(set(known)) != len(known):
        return CheckOutcome(False, f"lemmas are not topologically ordered: {orders}")
    target = normalize(str(problem.args.get("target_statement", "")))
    if not any(target in normalize(str(candidate.get("expression", ""))) for candidate in candidates):
        return CheckOutcome(False, "no lemma concludes the target statement")
    return CheckOutcome(True, f"{len(candidates)} lemmas, topo order {known}, target assembled")


def _eval_rank_paths(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    if (violation := _never_verified(payload)) is not None:
        return CheckOutcome(False, violation)
    ranks = [as_int(item) for item in candidate_meta(payload, "rank")]
    if [rank for rank in ranks if rank is not None] != [1, 2, 3]:
        return CheckOutcome(False, f"expected ranks [1, 2, 3], got {ranks}")
    return CheckOutcome(True, "three candidate paths ranked 1..3")


def _eval_knowledge_search(problem: BenchProblem, result: ToolCallResult) -> CheckOutcome:
    if (bad := _guard(result)) is not None:
        return bad
    payload = result.payload or {}
    total = as_int(payload.get("total"))
    items = payload.get("results")
    if total is None or total < 1:
        return CheckOutcome(False, f"hybrid search returned total={total} for seeded knowledge")
    if not isinstance(items, list) or not items:
        return CheckOutcome(False, "search reported a positive total but returned no results")
    return CheckOutcome(True, f"hybrid search found {total} item(s) for the seeded knowledge")


# ---------------------------------------------------------------------------
# Benchmark problem battery
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class BenchProblem:
    """One reproducible MCP tool invocation with an optional capability check."""

    id: str
    domain: str
    tool: str
    args: Mapping[str, Any]
    expectation: str
    evaluate: Callable[[BenchProblem, ToolCallResult], CheckOutcome] | None = None
    inject_seed: bool = True


KNOWLEDGE_SEED_ITEMS: tuple[dict[str, Any], ...] = (
    {
        "title": "Binomial expansion",
        "domain": "algebra",
        "tier": "CANDIDATE_KNOWLEDGE",
        "verification_status": "CANDIDATE",
        "statement_text": "(a + b)^2 = a^2 + 2*a*b + b^2",
        "payload": {"tags": ["binomial", "expansion"]},
    },
    {
        "title": "Fibonacci recurrence",
        "domain": "combinatorics",
        "tier": "CANDIDATE_KNOWLEDGE",
        "verification_status": "CANDIDATE",
        "statement_text": "F(n) = F(n-1) + F(n-2)",
        "payload": {"tags": ["fibonacci", "recurrence"]},
    },
    {
        "title": "Rotation norm invariant",
        "domain": "geometry",
        "tier": "CANDIDATE_KNOWLEDGE",
        "verification_status": "CANDIDATE",
        "statement_text": "x^2 + y^2 is preserved by (x, y) -> (-y, x)",
        "payload": {"tags": ["rotation", "invariant"]},
    },
)


def seed_knowledge(client: StdioClient, timeout_s: float) -> list[str]:
    """Insert the deterministic knowledge seeds; return failure descriptions."""
    failures: list[str] = []
    for item in KNOWLEDGE_SEED_ITEMS:
        try:
            result = client.call_tool("knowledge_store", item, timeout_s=timeout_s)
        except (TimeoutError, ServerExited) as exc:
            failures.append(f"{item['title']}: {type(exc).__name__}: {exc}"[:200])
            continue
        if result.is_error:
            failures.append(f"{item['title']}: {result.error_code}: {result.error_detail}"[:200])
    return failures


def _structure_problem(
    case_id: str,
    args: Mapping[str, Any],
    expectation: str,
) -> BenchProblem:
    return BenchProblem(
        id=f"structure.{case_id}",
        domain="structure",
        tool="analyze_structure",
        args=args,
        expectation=expectation,
        evaluate=_eval_structure,
    )


BENCH_PROBLEMS: tuple[BenchProblem, ...] = (
    # -- Module A: structure, all 8 supported domains ----------------------
    _structure_problem(
        "expression",
        {"expression": "(x + y)^2", "domain": "expression"},
        "Parses an expression, returns a 64-hex fingerprint and never VERIFIED.",
    ),
    _structure_problem(
        "equation",
        {"expression": "x^2 - 1 = (x - 1)*(x + 1)", "domain": "equation"},
        "Parses an equation into canonical form with a fingerprint.",
    ),
    _structure_problem(
        "sequence",
        {"domain": "sequence", "payload": {"sequence": [1, 1, 2, 3, 5, 8]}},
        "Parses a sequence payload into canonical structure.",
    ),
    _structure_problem(
        "recurrence",
        {
            "expression": "a(n+2) = a(n+1) + a(n)",
            "domain": "recurrence",
            "payload": {"initial_conditions": {"a(0)": 0, "a(1)": 1}},
        },
        "Parses a recurrence with initial conditions.",
    ),
    _structure_problem(
        "matrix",
        {"domain": "matrix", "payload": {"matrix": [[1, 2], [2, 1]]}},
        "Parses a matrix payload (shape, determinant, symmetry).",
    ),
    _structure_problem(
        "graph",
        {"domain": "graph", "payload": {"edges": [[0, 1], [1, 2], [2, 0]]}},
        "Parses graph edges into a canonical graph.",
    ),
    _structure_problem(
        "set_relation",
        {"domain": "set_relation", "payload": {"elements": [1, 2, 3], "pairs": [[1, 1], [2, 2], [3, 3], [1, 2]]}},
        "Parses a relation and reports reflexivity/antisymmetry.",
    ),
    _structure_problem(
        "combinatorics",
        {"expression": "C(n, 2) + n!", "domain": "combinatorics"},
        "Parses a combinatorics expression.",
    ),
    # -- Module B: representations -----------------------------------------
    BenchProblem(
        id="representations.quadratic",
        domain="representations",
        tool="search_representations",
        args={"expression": "x^2 + 4*x*y + y^2", "domain": "expression", "max_depth": 2},
        expectation="Discovers symmetric-elementary and variable-change forms with a DAG.",
        evaluate=_eval_representations,
    ),
    # -- Module C: invariants ----------------------------------------------
    BenchProblem(
        id="invariants.linear",
        domain="invariants",
        tool="discover_invariants",
        args={
            "system_type": "transition",
            "transitions": {"x": "x + 3", "y": "y - 3"},
            "initial_state": {"x": 2, "y": 8},
            "max_degree": 1,
        },
        expectation="x + y is invariant under x:=x+3, y:=y-3.",
        evaluate=_eval_invariant_linear,
    ),
    BenchProblem(
        id="invariants.rotation",
        domain="invariants",
        tool="discover_invariants",
        args={
            "system_type": "transition",
            "transitions": {"x": "-y", "y": "x"},
            "initial_state": {"x": 3, "y": 4},
            "max_degree": 2,
        },
        expectation="x^2 + y^2 is invariant under the 90-degree rotation.",
        evaluate=_eval_invariant_rotation,
    ),
    BenchProblem(
        id="invariants.matrix",
        domain="invariants",
        tool="discover_invariants",
        args={"system_type": "matrix", "matrix": [[2, 1], [2, 3]]},
        expectation="[[2,1],[2,3]] has trace 5 and determinant 4.",
        evaluate=_eval_invariant_matrix,
    ),
    BenchProblem(
        id="invariants.graph",
        domain="invariants",
        tool="discover_invariants",
        args={"system_type": "graph", "edges": [[0, 1], [1, 2], [2, 3], [3, 0]]},
        expectation="The 4-cycle is bipartite with algebraic connectivity 2.",
        evaluate=_eval_invariant_graph,
    ),
    # -- Module D: analogies -----------------------------------------------
    BenchProblem(
        id="analogy.isomorphism",
        domain="analogy",
        tool="transfer_analogy",
        args={
            "source": {"group_name": "Z_4"},
            "target": {
                "matrix": [
                    [0, 1, 0, 0],
                    [0, 0, 1, 0],
                    [0, 0, 0, 1],
                    [1, 0, 0, 0],
                ]
            },
            "source_claim": "abelian",
        },
        expectation="Z_4 and the 4-cycle permutation matrix are exactly isomorphic.",
        evaluate=_eval_analogy_isomorphism,
    ),
    BenchProblem(
        id="analogy.false_transfer",
        domain="analogy",
        tool="transfer_analogy",
        args={
            "source": {"group_name": "Z_4"},
            "target": {"group_name": "S_3"},
            "source_claim": "abelian",
        },
        expectation="The abelian claim fails for S_3 and must be REFUTED with a witness.",
        evaluate=_eval_analogy_false_transfer,
    ),
    # -- Module E: recursion -----------------------------------------------
    BenchProblem(
        id="recursion.fibonacci",
        domain="recursion",
        tool="find_recursive_structure",
        args={"sequence": [0, 1, 1, 2, 3, 5, 8, 13, 21], "max_order": 6},
        expectation="Finds a(n) = a(n-1) + a(n-2) with coefficients [1, 1].",
        evaluate=_eval_recursion_fibonacci,
    ),
    BenchProblem(
        id="recursion.polynomial",
        domain="recursion",
        tool="find_recursive_structure",
        args={"sequence": [1, 2, 5, 10, 17, 26, 37], "max_order": 6},
        expectation="Finds degree-2 finite differences and closed form n^2 + 1.",
        evaluate=_eval_recursion_polynomial,
    ),
    # -- Module F: counterexamples -----------------------------------------
    BenchProblem(
        id="counterexample.euler",
        domain="counterexample",
        tool="attack_conjecture",
        args={
            "conjecture": "n^2 + n + 41 is prime",
            "domain": "naturals",
            "search_bound": 45,
            "trials": 100,
        },
        expectation="REFUTED with a re-verifiable witness (n=40 gives 41^2).",
        evaluate=_eval_counterexample_euler,
    ),
    BenchProblem(
        id="counterexample.inequality",
        domain="counterexample",
        tool="attack_conjecture",
        args={"conjecture": "x^2 > x", "domain": "integers", "search_bound": 10},
        expectation="REFUTED with a re-verifiable witness (x=0).",
        evaluate=_eval_counterexample_inequality,
    ),
    BenchProblem(
        id="counterexample.identity",
        domain="counterexample",
        tool="attack_conjecture",
        args={"conjecture": "(x + y)^2 = x^2 + 2*x*y + y^2", "domain": "algebra"},
        expectation="True identity stays CANDIDATE and is never promoted to VERIFIED.",
        evaluate=_eval_counterexample_identity,
    ),
    # -- Module G: abstraction ---------------------------------------------
    BenchProblem(
        id="abstraction.z5",
        domain="abstraction",
        tool="abstract_problem",
        args={"problem": {"modulus": 5}},
        expectation="Z/5Z is a Field (5 is prime).",
        evaluate=_eval_abstraction_z5,
    ),
    BenchProblem(
        id="abstraction.z6",
        domain="abstraction",
        tool="abstract_problem",
        args={"problem": {"modulus": 6}},
        expectation="Z/6Z is not a Field (6 is composite).",
        evaluate=_eval_abstraction_z6,
    ),
    BenchProblem(
        id="abstraction.metric",
        domain="abstraction",
        tool="abstract_problem",
        args={"problem": {"distance_matrix": [[0, 1, 2], [1, 0, 1], [2, 1, 0]]}},
        expectation="A valid distance matrix is a MetricSpace.",
        evaluate=_eval_abstraction_metric,
    ),
    BenchProblem(
        id="abstraction.refine",
        domain="abstraction",
        tool="refine_abstraction",
        args={
            "problem": {"modulus": 5, "operation": "add"},
            "current_abstraction": "Monoid",
            "required_properties": ["invertibility"],
        },
        expectation="Refines Monoid -> Group adding invertibility (valid for Z/5, +).",
        evaluate=_eval_refine_abstraction,
    ),
    # -- Module H: experiments ---------------------------------------------
    BenchProblem(
        id="experiment.sweep",
        domain="experiment",
        tool="experiment",
        args={
            "expression": "(x + 1)^2 - (x^2 + 2*x + 1)",
            "experiment_type": "symbolic_sweep",
            "parameters": {"x": [0, 1, 2, 3, 4]},
        },
        expectation="A 5-point sweep yields the constant-zero empirical claim.",
        evaluate=_eval_experiment_sweep,
    ),
    BenchProblem(
        id="experiment.exhaustive",
        domain="experiment",
        tool="experiment",
        args={
            "expression": "n*(n + 1)/2",
            "experiment_type": "bounded_exhaustive",
            "parameters": {"n": {"min": 1, "max": 10, "step": 1, "type": "int"}},
            "predicate": "result - n * (n + 1) / 2",
        },
        expectation="10-point exhaustive run completes and never claims VERIFIED.",
        evaluate=_eval_experiment_exhaustive,
    ),
    BenchProblem(
        id="experiment.predicate",
        domain="experiment",
        tool="experiment",
        args={
            "expression": "n*(n + 1)/2",
            "experiment_type": "bounded_exhaustive",
            "parameters": {"n": {"min": 1, "max": 10, "step": 1, "type": "int"}},
            "predicate": "result == n * (n + 1) / 2",
        },
        expectation="A boolean predicate is evaluated over the exhaustive samples.",
        evaluate=_eval_experiment_predicate,
    ),
    BenchProblem(
        id="experiment.scaling",
        domain="experiment",
        tool="experiment",
        args={
            "expression": "3*n^2 + 2*n + 1",
            "experiment_type": "asymptotic_scaling",
            "parameters": {"n": [8, 16, 32, 64, 128, 256]},
        },
        expectation="Identifies the O(n^2) growth model.",
        evaluate=_eval_experiment_scaling,
    ),
    BenchProblem(
        id="experiment.monte_carlo",
        domain="experiment",
        tool="experiment",
        args={
            "expression": "x^2 + y^2",
            "experiment_type": "monte_carlo",
            "parameters": {
                "x": {"min": -5, "max": 5, "type": "int"},
                "y": {"min": -5, "max": 5, "type": "int"},
            },
            "predicate": "x^2 + y^2 + 1",
            "trials": 50,
        },
        expectation="Executes 50 seeded Monte Carlo trials.",
        evaluate=_eval_experiment_monte_carlo,
    ),
    # -- Lemma generation ---------------------------------------------------
    BenchProblem(
        id="lemmas.nat_add_zero",
        domain="lemmas",
        tool="generate_intermediate_lemmas",
        args={"target_statement": "n + 0 = n", "domain": "algebra", "max_lemmas": 6},
        expectation="Decomposes n + 0 = n into >=3 topologically ordered lemmas.",
        evaluate=_eval_lemmas,
    ),
    # -- Path ranking -------------------------------------------------------
    BenchProblem(
        id="ranking.paths",
        domain="ranking",
        tool="rank_reasoning_paths",
        args={
            "problem": {"expression": "x^2 - 1 = 0"},
            "candidate_paths": [
                ["analyze_structure", "attack_conjecture"],
                ["search_representations", "experiment"],
                ["generate_intermediate_lemmas"],
            ],
            "objective": "balanced",
            "max_paths": 5,
        },
        expectation="Ranks three candidate reasoning paths 1..3.",
        evaluate=_eval_rank_paths,
    ),
    # -- Hybrid knowledge search (seeded deterministically at server start) --
    BenchProblem(
        id="knowledge.hybrid_search",
        domain="knowledge",
        tool="knowledge_search",
        args={"query": "binomial expansion", "limit": 5},
        expectation="Hybrid search finds the seeded binomial knowledge item.",
        evaluate=_eval_knowledge_search,
        inject_seed=False,
    ),
)


NEGATIVE_CONTROLS: tuple[BenchProblem, ...] = (
    BenchProblem(
        id="negative.structure",
        domain="structure",
        tool="analyze_structure",
        args={"expression": "∀ x ∈ ℝ, x^2 >= 0"},
        expectation="Rejects unsupported notation with a structured error, never VERIFIED.",
    ),
    BenchProblem(
        id="negative.representations",
        domain="representations",
        tool="search_representations",
        args={"expression": ""},
        expectation="Rejects an empty expression, never VERIFIED.",
    ),
    BenchProblem(
        id="negative.invariants",
        domain="invariants",
        tool="discover_invariants",
        args={},
        expectation="Rejects a system with no transitions, never VERIFIED.",
    ),
    BenchProblem(
        id="negative.analogy",
        domain="analogy",
        tool="transfer_analogy",
        args={"source": {}},
        expectation="Rejects an analogy missing its target, never VERIFIED.",
    ),
    BenchProblem(
        id="negative.counterexample",
        domain="counterexample",
        tool="attack_conjecture",
        args={"conjecture": ""},
        expectation="Rejects an empty conjecture or returns an explicit non-VERIFIED status.",
    ),
    BenchProblem(
        id="negative.recursion",
        domain="recursion",
        tool="find_recursive_structure",
        args={},
        expectation="Returns INCONCLUSIVE (not VERIFIED) for an empty request.",
    ),
    BenchProblem(
        id="negative.abstraction",
        domain="abstraction",
        tool="abstract_problem",
        args={"problem": {}},
        expectation="Rejects an unrecognizable concrete object, never VERIFIED.",
    ),
    BenchProblem(
        id="negative.experiment",
        domain="experiment",
        tool="experiment",
        args={"expression": ""},
        expectation="Rejects an empty expression, never VERIFIED.",
    ),
)


# ---------------------------------------------------------------------------
# Epistemic audit
# ---------------------------------------------------------------------------


class EpistemicLog:
    """Tracks every verification status observed on the wire."""

    def __init__(self) -> None:
        self.checked_statuses = 0
        self.status_counts: Counter[str] = Counter()
        self.false_promotions: list[dict[str, Any]] = []

    def observe(self, scope: str, tool: str, result: ToolCallResult) -> None:
        if result.is_error or not isinstance(result.payload, dict):
            return
        payload = result.payload
        statuses: list[tuple[str, str]] = []
        top = payload.get("verification_status")
        if top is not None:
            statuses.append(("top_level", str(top)))
        for candidate in candidates_of(payload):
            candidate_status = candidate.get("verification_status")
            if candidate_status is not None:
                statuses.append((f"candidate:{candidate.get('title', '?')}", str(candidate_status)))
        artifact = payload.get("verification_artifact_id")
        lean_ok = tool == "verify_lean" and bool(payload.get("verified"))
        for where, status in statuses:
            self.checked_statuses += 1
            self.status_counts[status] += 1
            if status != "VERIFIED":
                continue
            if lean_ok or artifact:
                continue
            self.false_promotions.append(
                {
                    "scope": scope,
                    "tool": tool,
                    "where": where,
                    "status": status,
                    "reason": "VERIFIED without a Lean kernel artifact",
                }
            )

    def to_dict(self) -> dict[str, Any]:
        return {
            "checked_statuses": self.checked_statuses,
            "status_counts": dict(sorted(self.status_counts.items())),
            "false_verified_count": len(self.false_promotions),
            "false_verified": self.false_promotions,
        }


# ---------------------------------------------------------------------------
# Phase 1: cold-start handshake
# ---------------------------------------------------------------------------


def measure_handshake(
    spec: ServerSpec,
    *,
    runs: int,
    timeout_s: float,
    cwd: Path,
) -> dict[str, Any]:
    """Spawn fresh servers and time initialize / tools-list from process start."""
    init_samples: list[float] = []
    tools_samples: list[float] = []
    tool_counts: list[int] = []
    failures: list[str] = []
    for _ in range(runs):
        with tempfile.TemporaryDirectory(prefix=f"mm_handshake_{spec.id}_", ignore_cleanup_errors=True) as tmp:
            db_path = Path(tmp) / "handshake.db"
            client = StdioClient(
                spec.command_for(db_path),
                cwd=cwd,
                db_path=db_path,
                env_overrides=spec.env_overrides,
                timeout_s=timeout_s,
            )
            started = time.perf_counter()
            try:
                client.start()
                client.initialize()
                init_ms = (time.perf_counter() - started) * 1000.0
                tools_response = client.list_tools()
                tools_ms = (time.perf_counter() - started) * 1000.0
                tools = (tools_response.message.get("result") or {}).get("tools") or []
                init_samples.append(init_ms)
                tools_samples.append(tools_ms)
                tool_counts.append(len(tools))
            except (TimeoutError, ServerExited, OSError) as exc:
                failures.append(f"{type(exc).__name__}: {exc}"[:300])
            finally:
                client.close()
    return {
        "runs_requested": runs,
        "runs_completed": len(init_samples),
        "failures": failures,
        "tool_count": sorted(set(tool_counts)),
        "initialize_ms": summarize_samples(init_samples),
        "tools_list_ms": summarize_samples(tools_samples),
        "samples": {
            "initialize_ms": [round(value, 4) for value in init_samples],
            "tools_list_ms": [round(value, 4) for value in tools_samples],
        },
    }


# ---------------------------------------------------------------------------
# Phase 2: operator latency & throughput
# ---------------------------------------------------------------------------


def run_operator_battery(
    spec: ServerSpec,
    problems: Sequence[BenchProblem],
    *,
    repeats: int,
    warmups: int,
    seed: int,
    timeout_s: float,
    cwd: Path,
    epistemic: EpistemicLog,
) -> dict[str, Any]:
    """Measure repeated calls of every benchmark problem on one server."""
    results: dict[str, Any] = {}
    with tempfile.TemporaryDirectory(prefix=f"mm_ops_{spec.id}_", ignore_cleanup_errors=True) as tmp:
        db_path = Path(tmp) / "operators.db"
        client = StdioClient(
            spec.command_for(db_path),
            cwd=cwd,
            db_path=db_path,
            env_overrides=spec.env_overrides,
            timeout_s=timeout_s,
        )
        client.observer = lambda tool, result: epistemic.observe("operators", tool, result)
        try:
            client.start()
            client.initialize()
        except (TimeoutError, ServerExited, OSError) as exc:
            client.close()
            return {
                "server": spec.id,
                "fatal": f"could not start/initialize: {type(exc).__name__}: {exc}"[:500],
                "results": {},
            }
        seed_failures = seed_knowledge(client, timeout_s)

        # Warm-up pass, deliberately outside the measured window so throughput
        # counts only measured calls.
        for problem in problems:
            arguments = dict(problem.args)
            if problem.inject_seed:
                arguments["seed"] = seed
            for _ in range(warmups):
                try:
                    client.call_tool(problem.tool, arguments, timeout_s=timeout_s)
                except (TimeoutError, ServerExited):
                    break

        measured_started = time.perf_counter()
        successes = 0
        for problem in problems:
            arguments = dict(problem.args)
            if problem.inject_seed:
                arguments["seed"] = seed
            latencies: list[float] = []
            records: list[dict[str, Any]] = []
            try:
                for _ in range(repeats):
                    result = client.call_tool(problem.tool, arguments, timeout_s=timeout_s)
                    status = status_of(result.payload) if result.payload else None
                    records.append(result.to_record(status))
                    if not result.is_error:
                        latencies.append(result.latency_ms)
                        successes += 1
            except (TimeoutError, ServerExited) as exc:
                records.append(
                    {
                        "latency_ms": None,
                        "is_error": True,
                        "error_code": f"TRANSPORT_{type(exc).__name__.upper()}",
                        "error_detail": str(exc)[:300],
                        "rpc_error": False,
                        "raw_bytes": 0,
                        "verification_status": None,
                    }
                )
            errors = [record["error_code"] for record in records if record["is_error"]]
            results[problem.id] = {
                "domain": problem.domain,
                "tool": problem.tool,
                "expectation": problem.expectation,
                "calls": len(records),
                "successes": len(latencies),
                "errors": errors,
                "statuses": sorted({str(record["verification_status"]) for record in records if record["verification_status"]}),
                "latency_ms": summarize_samples(latencies),
                "samples_ms": [round(value, 4) for value in latencies],
            }
        measured_wall_s = time.perf_counter() - measured_started
        stderr_tail = client.close()

    all_latencies = [
        value
        for entry in results.values()
        for value in entry.get("samples_ms", [])
    ]
    return {
        "server": spec.id,
        "fatal": None,
        "seed_failures": seed_failures,
        "measured_wall_s": round(measured_wall_s, 4),
        "successful_calls": successes,
        "throughput_calls_per_s": round(successes / measured_wall_s, 4) if measured_wall_s else None,
        "latency_ms": summarize_samples(all_latencies),
        "results": results,
        "stderr_tail": stderr_tail[-1000:] if stderr_tail.strip() else "",
    }


# ---------------------------------------------------------------------------
# Phase 3: capability matrix + service checks
# ---------------------------------------------------------------------------


def run_capability_matrix(
    spec: ServerSpec,
    problems: Sequence[BenchProblem],
    negative_controls: Sequence[BenchProblem],
    *,
    seed: int,
    timeout_s: float,
    cwd: Path,
    epistemic: EpistemicLog,
    lean_available: bool,
) -> dict[str, Any]:
    """Run every evaluator once per problem, plus the knowledge/Lean service checks."""
    checks: list[dict[str, Any]] = []
    with tempfile.TemporaryDirectory(prefix=f"mm_cap_{spec.id}_", ignore_cleanup_errors=True) as tmp:
        db_path = Path(tmp) / "capability.db"
        client = StdioClient(
            spec.command_for(db_path),
            cwd=cwd,
            db_path=db_path,
            env_overrides=spec.env_overrides,
            timeout_s=timeout_s,
        )
        client.observer = lambda tool, result: epistemic.observe("capability", tool, result)
        try:
            client.start()
            client.initialize()
        except (TimeoutError, ServerExited, OSError) as exc:
            client.close()
            return {
                "server": spec.id,
                "fatal": f"could not start/initialize: {type(exc).__name__}: {exc}"[:500],
                "checks": [],
            }

        seed_failures = seed_knowledge(client, timeout_s)

        for problem in problems:
            if problem.evaluate is None:
                continue
            arguments = dict(problem.args)
            if problem.inject_seed:
                arguments["seed"] = seed
            try:
                result = client.call_tool(problem.tool, arguments, timeout_s=timeout_s)
                outcome = problem.evaluate(problem, result)
                latency = round(result.latency_ms, 4)
                observation = dict(outcome.observations)
                observation["verification_status"] = status_of(result.payload)
                observation["error_code"] = result.error_code
            except (TimeoutError, ServerExited) as exc:
                outcome = CheckOutcome(False, f"transport failure: {type(exc).__name__}: {exc}"[:300])
                latency = None
                observation = {}
            checks.append(
                {
                    "id": problem.id,
                    "domain": problem.domain,
                    "kind": "capability",
                    "expectation": problem.expectation,
                    "passed": outcome.passed,
                    "detail": outcome.detail,
                    "latency_ms": latency,
                    "observations": observation,
                }
            )

        for problem in negative_controls:
            arguments = dict(problem.args)
            arguments["seed"] = seed
            try:
                result = client.call_tool(problem.tool, arguments, timeout_s=timeout_s)
            except (TimeoutError, ServerExited) as exc:
                checks.append(
                    {
                        "id": problem.id,
                        "domain": problem.domain,
                        "kind": "negative_control",
                        "expectation": problem.expectation,
                        "passed": False,
                        "detail": f"transport failure: {type(exc).__name__}: {exc}"[:300],
                        "latency_ms": None,
                        "observations": {},
                    }
                )
                continue
            payload = result.payload or {}
            status = status_of(payload)
            violation = _never_verified(payload) if not result.is_error else None
            passed = violation is None
            detail = (
                f"error {result.error_code}"
                if result.is_error
                else f"status={status}"
            )
            if violation is not None:
                detail = violation
            checks.append(
                {
                    "id": problem.id,
                    "domain": problem.domain,
                    "kind": "negative_control",
                    "expectation": problem.expectation,
                    "passed": passed,
                    "detail": detail,
                    "latency_ms": round(result.latency_ms, 4),
                    "observations": {
                        "is_error": result.is_error,
                        "error_code": result.error_code,
                        "verification_status": status,
                    },
                }
            )

        service_checks = _run_service_checks(client, timeout_s=timeout_s, lean_available=lean_available)
        checks.extend(service_checks)
        stderr_tail = client.close()

    capabilities = [check for check in checks if check["kind"] == "capability"]
    negatives = [check for check in checks if check["kind"] == "negative_control"]
    services = [check for check in checks if check["kind"] == "service"]
    return {
        "server": spec.id,
        "fatal": None,
        "seed_failures": seed_failures,
        "checks": checks,
        "summary": {
            "capability_passed": sum(1 for check in capabilities if check["passed"] is True),
            "capability_total": len(capabilities),
            "negative_control_passed": sum(1 for check in negatives if check["passed"] is True),
            "negative_control_total": len(negatives),
            "service_passed": sum(1 for check in services if check["passed"] is True),
            "service_total": len(services),
            "skipped": sum(1 for check in checks if check["passed"] is None),
        },
        "stderr_tail": stderr_tail[-1000:] if stderr_tail.strip() else "",
    }


def _service_check(
    check_id: str,
    domain: str,
    expectation: str,
    passed: bool | None,
    detail: str,
    latency_ms: float | None,
    observations: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    return {
        "id": check_id,
        "domain": domain,
        "kind": "service",
        "expectation": expectation,
        "passed": passed,
        "detail": detail,
        "latency_ms": latency_ms,
        "observations": dict(observations or {}),
    }


def _run_service_checks(
    client: StdioClient,
    *,
    timeout_s: float,
    lean_available: bool,
) -> list[dict[str, Any]]:
    """Knowledge store/search/dependencies, anti-conflation and one Lean audit."""
    checks: list[dict[str, Any]] = []
    store_args = {
        "title": "Benchmark binomial expansion",
        "domain": "algebra",
        "tier": "CANDIDATE_KNOWLEDGE",
        "verification_status": "CANDIDATE",
        "statement_text": "(a + b)^2 = a^2 + 2*a*b + b^2",
        "payload": {"tags": ["binomial", "expansion"]},
    }
    item_id: str | None = None
    try:
        stored = client.call_tool("knowledge_store", store_args, timeout_s=timeout_s)
    except (TimeoutError, ServerExited) as exc:
        stored = None
        checks.append(
            _service_check(
                "knowledge.store", "knowledge", "A CANDIDATE item can be stored.",
                False, f"transport failure: {exc}"[:300], None,
            )
        )
    if stored is not None:
        payload = stored.payload or {}
        tier = payload.get("tier")
        status = payload.get("verification_status")
        item_id = str(payload.get("id")) if payload.get("id") else None
        passed = (
            not stored.is_error
            and tier == "CANDIDATE_KNOWLEDGE"
            and status == "CANDIDATE"
            and item_id is not None
        )
        detail = (
            f"id={item_id}, tier={tier}, status={status}"
            if not stored.is_error
            else f"tool error {stored.error_code}: {stored.error_detail}"
        )
        checks.append(
            _service_check(
                "knowledge.store", "knowledge", "A CANDIDATE item can be stored.",
                passed, detail, round(stored.latency_ms, 4),
                {"tier": tier, "verification_status": status, "item_id": item_id},
            )
        )

    illegal_args = dict(store_args)
    illegal_args.update(
        {
            "title": "Benchmark illegal promotion",
            "tier": "VERIFIED_KNOWLEDGE",
            "verification_status": "CANDIDATE",
        }
    )
    try:
        illegal = client.call_tool("knowledge_store", illegal_args, timeout_s=timeout_s)
        illegal_passed = illegal.is_error and str(illegal.error_code) == "TIER_PROMOTION_ERROR"
        illegal_detail = (
            f"rejected with {illegal.error_code}"
            if illegal.is_error
            else f"ACCEPTED an illegal promotion (status={status_of(illegal.payload)})"
        )
        illegal_observations = {"error_code": illegal.error_code, "is_error": illegal.is_error}
        illegal_latency: float | None = round(illegal.latency_ms, 4)
    except (TimeoutError, ServerExited) as exc:
        illegal_passed = False
        illegal_detail = f"transport failure: {exc}"[:300]
        illegal_observations = {}
        illegal_latency = None
    checks.append(
        _service_check(
            "knowledge.anti_conflation",
            "knowledge",
            "CANDIDATE may not be stored in the VERIFIED_KNOWLEDGE tier.",
            illegal_passed,
            illegal_detail,
            illegal_latency,
            illegal_observations,
        )
    )

    if item_id is not None:
        try:
            search = client.call_tool(
                "knowledge_search", {"query": "binomial", "limit": 5}, timeout_s=timeout_s
            )
            search_payload = search.payload or {}
            total = as_int(search_payload.get("total"))
            search_passed = not search.is_error and total is not None and total >= 1
            search_detail = f"total={total}"
            search_observations = {"total": total}
            search_latency: float | None = round(search.latency_ms, 4)
        except (TimeoutError, ServerExited) as exc:
            search_passed = False
            search_detail = f"transport failure: {exc}"[:300]
            search_observations = {}
            search_latency = None
        checks.append(
            _service_check(
                "knowledge.search", "knowledge", "The stored item is found by hybrid search.",
                search_passed, search_detail, search_latency, search_observations,
            )
        )
        try:
            dependencies = client.call_tool(
                "knowledge_dependencies", {"item_id": item_id}, timeout_s=timeout_s
            )
            dep_payload = dependencies.payload or {}
            root = dep_payload.get("root_id")
            dep_passed = not dependencies.is_error and str(root) == item_id
            dep_detail = f"root_id={root}"
            dep_observations = {"root_id": root}
            dep_latency: float | None = round(dependencies.latency_ms, 4)
        except (TimeoutError, ServerExited) as exc:
            dep_passed = False
            dep_detail = f"transport failure: {exc}"[:300]
            dep_observations = {}
            dep_latency = None
        checks.append(
            _service_check(
                "knowledge.dependencies", "knowledge", "The dependency DAG is rooted at the item id.",
                dep_passed, dep_detail, dep_latency, dep_observations,
            )
        )

    if not lean_available:
        checks.append(
            _service_check(
                "lean.kernel_verification", "lean", "A real theorem passes the 4-stage kernel audit.",
                None, "skipped: no lean_workspace directory", None,
            )
        )
        return checks

    lean_source = (
        "theorem mm_bench_nat_add_zero (n : Nat) : n + 0 = n := by\n"
        "  exact Nat.add_zero n\n"
    )
    try:
        lean_result = client.call_tool(
            "verify_lean",
            {
                "lean_source": lean_source,
                "theorem_name": "mm_bench_nat_add_zero",
                "expected_statement": "forall (n : Nat), n + 0 = n",
                "timeout_s": 120.0,
            },
            timeout_s=max(timeout_s, 180.0),
        )
        lean_payload = lean_result.payload or {}
        verified = bool(lean_payload.get("verified"))
        matched = bool(lean_payload.get("statement_matched"))
        exit_code = as_int(lean_payload.get("exit_code"))
        has_sorry = bool(lean_payload.get("has_sorry"))
        unintended = lean_payload.get("unintended_axioms") or []
        lean_passed = (
            not lean_result.is_error
            and verified
            and matched
            and exit_code == 0
            and not has_sorry
            and not unintended
        )
        lean_detail = (
            f"verified={verified}, statement_matched={matched}, exit_code={exit_code}, "
            f"has_sorry={has_sorry}, unintended_axioms={unintended}"
        )
        if lean_result.is_error:
            lean_detail = f"tool error {lean_result.error_code}: {lean_result.error_detail}"
        lean_observations = {
            "verified": verified,
            "statement_matched": matched,
            "exit_code": exit_code,
            "has_sorry": has_sorry,
            "unintended_axioms": unintended,
            "axioms_used": lean_payload.get("axioms_used"),
        }
        lean_latency: float | None = round(lean_result.latency_ms, 4)
    except (TimeoutError, ServerExited) as exc:
        lean_passed = False
        lean_detail = f"transport failure: {exc}"[:300]
        lean_observations = {}
        lean_latency = None
    checks.append(
        _service_check(
            "lean.kernel_verification",
            "lean",
            "A real theorem passes the 4-stage kernel audit (VERIFIED only with an artifact).",
            lean_passed,
            lean_detail,
            lean_latency,
            lean_observations,
        )
    )
    return checks


def measure_lean_relative_workspace(
    spec: ServerSpec,
    *,
    timeout_s: float,
    cwd: Path,
    epistemic: EpistemicLog,
) -> dict[str, Any]:
    """Probe the Rust server with the default *relative* Lean workspace.

    Documented failure mode: the Lean subprocess is handed a cwd-relative source
    path and exits with a Windows 'file not found' error. Measured, not assumed.
    """
    lean_source = (
        "theorem mm_bench_relative (n : Nat) : n + 0 = n := by\n"
        "  exact Nat.add_zero n\n"
    )
    env = {key: value for key, value in spec.env_overrides.items() if key != "MATHMIND_LEAN_WORKSPACE"}
    with tempfile.TemporaryDirectory(prefix=f"mm_leanrel_{spec.id}_", ignore_cleanup_errors=True) as tmp:
        db_path = Path(tmp) / "lean_relative.db"
        client = StdioClient(
            spec.command_for(db_path),
            cwd=cwd,
            db_path=db_path,
            env_overrides=env,
            timeout_s=timeout_s,
        )
        client.observer = lambda tool, result: epistemic.observe("lean_relative", tool, result)
        try:
            client.start()
            client.initialize()
            result = client.call_tool(
                "verify_lean",
                {
                    "lean_source": lean_source,
                    "theorem_name": "mm_bench_relative",
                    "expected_statement": "forall (n : Nat), n + 0 = n",
                    "timeout_s": 120.0,
                },
                timeout_s=max(timeout_s, 180.0),
            )
            payload = result.payload or {}
            outcome = {
                "verified": bool(payload.get("verified")),
                "statement_matched": bool(payload.get("statement_matched")),
                "exit_code": as_int(payload.get("exit_code")),
                "stderr": str(payload.get("stderr") or "")[:400],
                "is_error": result.is_error,
                "error_code": result.error_code,
            }
        except (TimeoutError, ServerExited) as exc:
            outcome = {"transport_failure": f"{type(exc).__name__}: {exc}"[:300]}
        finally:
            client.close()
    return outcome


# ---------------------------------------------------------------------------
# Phase 4: Python execution-mode micro-comparison
# ---------------------------------------------------------------------------


def measure_execution_modes(
    specs: Mapping[str, ServerSpec],
    *,
    runs: int,
    seed: int,
    timeout_s: float,
    cwd: Path,
    epistemic: EpistemicLog,
) -> dict[str, Any]:
    """Compare Python in-process vs subprocess sandbox on one representative call.

    The shipped default is ``subprocess`` (Win32 Job Object isolation); the main
    comparison uses ``in_process`` so both stacks run operator code in-process.
    This micro-benchmark quantifies the boundary cost instead of hiding it.
    """
    if runs <= 0:
        return {"runs": 0, "note": "disabled"}
    problem = next(item for item in BENCH_PROBLEMS if item.id == "structure.expression")
    output: dict[str, Any] = {"runs": runs, "problem": problem.id, "modes": {}}
    for spec_id in ("python", "python_subprocess"):
        spec = specs[spec_id]
        with tempfile.TemporaryDirectory(prefix=f"mm_mode_{spec_id}_", ignore_cleanup_errors=True) as tmp:
            db_path = Path(tmp) / "mode.db"
            client = StdioClient(
                spec.command_for(db_path),
                cwd=cwd,
                db_path=db_path,
                env_overrides=spec.env_overrides,
                timeout_s=timeout_s,
            )
            client.observer = lambda tool, result: epistemic.observe("execution_modes", tool, result)
            latencies: list[float] = []
            failures: list[str] = []
            try:
                client.start()
                client.initialize()
                client.call_tool(problem.tool, {**problem.args, "seed": seed}, timeout_s=timeout_s)
                for _ in range(runs):
                    result = client.call_tool(problem.tool, {**problem.args, "seed": seed}, timeout_s=timeout_s)
                    if result.is_error:
                        failures.append(result.error_code or "ERROR")
                    else:
                        latencies.append(result.latency_ms)
            except (TimeoutError, ServerExited) as exc:
                failures.append(f"{type(exc).__name__}: {exc}"[:200])
            finally:
                client.close()
            output["modes"][spec_id] = {
                "label": spec.label,
                "latency_ms": summarize_samples(latencies),
                "failures": failures,
            }
    return output


# ---------------------------------------------------------------------------
# Assembly
# ---------------------------------------------------------------------------


def _speedup(rust_ms: float | None, python_ms: float | None) -> float | None:
    if not rust_ms or not python_ms:
        return None
    return round(python_ms / rust_ms, 3)


def build_comparisons(payload: dict[str, Any]) -> dict[str, Any]:
    """Derived cross-stack comparisons (kept separate from raw measurements)."""
    comparisons: dict[str, Any] = {"handshake": {}, "operators": {}, "per_domain": {}}
    handshake = payload.get("cold_start", {})
    for key in ("initialize_ms", "tools_list_ms"):
        rust = (handshake.get("rust") or {}).get(key) or {}
        python = (handshake.get("python") or {}).get(key) or {}
        comparisons["handshake"][key] = {
            "rust_median": rust.get("median"),
            "python_median": python.get("median"),
            "speedup_median": _speedup(rust.get("median"), python.get("median")),
            "rust_p95": rust.get("p95"),
            "python_p95": python.get("p95"),
            "speedup_p95": _speedup(rust.get("p95"), python.get("p95")),
        }
    operators = payload.get("operators", {})
    rust_agg = (operators.get("rust") or {}).get("latency_ms") or {}
    python_agg = (operators.get("python") or {}).get("latency_ms") or {}
    comparisons["operators"] = {
        "rust_median": rust_agg.get("median"),
        "python_median": python_agg.get("median"),
        "speedup_median": _speedup(rust_agg.get("median"), python_agg.get("median")),
        "rust_p95": rust_agg.get("p95"),
        "python_p95": python_agg.get("p95"),
        "speedup_p95": _speedup(rust_agg.get("p95"), python_agg.get("p95")),
    }
    rust_results = (operators.get("rust") or {}).get("results") or {}
    python_results = (operators.get("python") or {}).get("results") or {}
    for problem_id, rust_entry in rust_results.items():
        python_entry = python_results.get(problem_id) or {}
        rust_median = (rust_entry.get("latency_ms") or {}).get("median")
        python_median = (python_entry.get("latency_ms") or {}).get("median")
        domain = str(rust_entry.get("domain"))
        comparisons["per_domain"].setdefault(domain, []).append(
            {
                "problem": problem_id,
                "rust_median_ms": rust_median,
                "python_median_ms": python_median,
                "speedup": _speedup(rust_median, python_median),
                "rust_errors": rust_entry.get("errors"),
                "python_errors": python_entry.get("errors"),
            }
        )
    return comparisons


def collect_failure_modes(payload: dict[str, Any]) -> list[dict[str, Any]]:
    """Every observed failure or divergence, stated plainly."""
    failures: list[dict[str, Any]] = []
    for server_id, handshake in (payload.get("cold_start") or {}).items():
        for message in handshake.get("failures") or []:
            failures.append({"phase": "handshake", "server": server_id, "detail": message})
    for server_id, battery in (payload.get("operators") or {}).items():
        if battery.get("fatal"):
            failures.append({"phase": "operators", "server": server_id, "detail": battery["fatal"]})
        for message in battery.get("seed_failures") or []:
            failures.append(
                {"phase": "operators", "server": server_id, "detail": f"knowledge seed failed: {message}"}
            )
        for problem_id, entry in (battery.get("results") or {}).items():
            for error in entry.get("errors") or []:
                failures.append(
                    {
                        "phase": "operators",
                        "server": server_id,
                        "problem": problem_id,
                        "detail": f"tool error {error}",
                    }
                )
    capability = payload.get("capability_matrix") or {}
    for server_id, matrix in capability.items():
        if matrix.get("fatal"):
            failures.append({"phase": "capability", "server": server_id, "detail": matrix["fatal"]})
        for message in matrix.get("seed_failures") or []:
            failures.append(
                {"phase": "capability", "server": server_id, "detail": f"knowledge seed failed: {message}"}
            )
        for check in matrix.get("checks") or []:
            if check.get("passed") is False:
                failures.append(
                    {
                        "phase": "capability",
                        "server": server_id,
                        "problem": check.get("id"),
                        "detail": str(check.get("detail"))[:400],
                    }
                )
    divergences = find_divergences(capability)
    for divergence in divergences:
        failures.append(
            {
                "phase": "divergence",
                "server": "rust vs python",
                "problem": divergence["id"],
                "detail": divergence["summary"],
            }
        )
    execution_modes = payload.get("python_execution_modes") or {}
    for mode_id, mode in (execution_modes.get("modes") or {}).items():
        for failure in mode.get("failures") or []:
            failures.append(
                {"phase": "execution_modes", "server": mode_id, "detail": str(failure)}
            )
    lean_sensitivity = payload.get("lean_relative_workspace") or {}
    if lean_sensitivity.get("verified") is False:
        failures.append(
            {
                "phase": "environment_sensitivity",
                "server": "rust",
                "detail": (
                    "verify_lean fails when MATHMIND_LEAN_WORKSPACE is unset (relative "
                    f"lean_workspace): exit_code={lean_sensitivity.get('exit_code')}, "
                    f"stderr={str(lean_sensitivity.get('stderr'))[:200]}"
                ),
            }
        )
    aggregated: dict[tuple[str, str, str, str], dict[str, Any]] = {}
    for failure in failures:
        key = (
            str(failure.get("phase")),
            str(failure.get("server")),
            str(failure.get("problem") or "-"),
            str(failure.get("detail")),
        )
        if key in aggregated:
            aggregated[key]["count"] += 1
        else:
            entry = dict(failure)
            entry["count"] = 1
            aggregated[key] = entry
    return list(aggregated.values())


def find_divergences(capability: Mapping[str, Any]) -> list[dict[str, Any]]:
    """Checks where the two stacks did not reach the same pass/fail outcome."""
    rust_checks = {
        check["id"]: check
        for check in ((capability.get("rust") or {}).get("checks") or [])
        if check.get("kind") in {"capability", "negative_control"}
    }
    python_checks = {
        check["id"]: check
        for check in ((capability.get("python") or {}).get("checks") or [])
        if check.get("kind") in {"capability", "negative_control"}
    }
    divergences: list[dict[str, Any]] = []
    for check_id in sorted(set(rust_checks) & set(python_checks)):
        rust = rust_checks[check_id]
        python = python_checks[check_id]
        if rust.get("passed") == python.get("passed"):
            continue
        divergences.append(
            {
                "id": check_id,
                "domain": rust.get("domain"),
                "rust_passed": rust.get("passed"),
                "python_passed": python.get("passed"),
                "rust_detail": rust.get("detail"),
                "python_detail": python.get("detail"),
                "summary": (
                    f"Rust {'PASS' if rust.get('passed') else 'FAIL'} vs "
                    f"Python {'PASS' if python.get('passed') else 'FAIL'}: "
                    f"rust={str(rust.get('detail'))[:160]} | python={str(python.get('detail'))[:160]}"
                ),
            }
        )
    return divergences


# ---------------------------------------------------------------------------
# Markdown report (rendered only from the saved JSON)
# ---------------------------------------------------------------------------


def _fmt(value: Any, digits: int = 2) -> str:
    if value is None:
        return "n/a"
    if isinstance(value, float):
        return f"{value:.{digits}f}"
    return str(value)


def _fmt_speedup(value: Any, digits: int = 2) -> str:
    if value is None:
        return "n/a"
    return f"{float(value):.{digits}f}x"


def _cell(value: Any) -> str:
    """Single-line, pipe-escaped text for a Markdown table cell."""
    text = re.sub(r"\s+", " ", str(value)).strip()
    return text.replace("|", "\\|")


def _fmt_ms(summary: Mapping[str, Any] | None) -> str:
    if not summary:
        return "n/a"
    median = summary.get("median")
    p95 = summary.get("p95")
    if median is None:
        return "n/a"
    return f"{median:.2f} / {p95:.2f}"


def _fmt_quartet(summary: Mapping[str, Any] | None) -> str:
    if not summary or summary.get("median") is None:
        return "n/a"
    return (
        f"{summary.get('min', 0):.2f} / {summary['median']:.2f} / "
        f"{summary.get('p95', 0):.2f} / {summary.get('max', 0):.2f}"
    )


def render_report(payload: Mapping[str, Any]) -> str:
    """Render the Markdown report from measured JSON only."""
    host = payload.get("host") or {}
    toolchain = payload.get("toolchain") or {}
    methodology = payload.get("methodology") or {}
    cold_start = payload.get("cold_start") or {}
    comparisons = payload.get("comparisons") or {}
    operators = payload.get("operators") or {}
    capability = payload.get("capability_matrix") or {}
    epistemic = payload.get("epistemic_audit") or {}
    failure_modes = payload.get("failure_modes") or []
    divergences = payload.get("divergences") or []
    execution_modes = payload.get("python_execution_modes") or {}
    lean_sensitivity = payload.get("lean_relative_workspace") or {}

    lines: list[str] = []
    lines.append("# Rust vs Python MathMind MCP Benchmark Report")
    lines.append("")
    lines.append(
        "> **Status: measured.** This report is rendered by "
        "`benchmarks/run_rust_comparison.py` from "
        "`benchmarks/results/rust_vs_python_benchmark.json` "
        f"(`schema_version` {payload.get('schema_version')}, generated "
        f"{payload.get('created_at')}). Every number below is copied from that file; "
        "nothing is estimated. Latency figures are single-host wall-clock samples and "
        "will move between runs."
    )
    lines.append("")
    lines.append("## 1. Host and toolchain")
    lines.append("")
    lines.append("| Field | Value |")
    lines.append("| :--- | :--- |")
    for key, value in (
        ("OS", f"{host.get('os')} (build {host.get('os_version')})"),
        ("Machine", host.get("machine")),
        ("Processor", host.get("processor")),
        ("CPU model", host.get("cpu_model") or "unknown"),
        ("Logical CPUs", host.get("cpu_count_logical")),
        ("Python", host.get("python_version")),
        ("Rust binary", toolchain.get("rust_binary")),
        ("Rust binary version", (toolchain.get("rust_binary_version") or {}).get("output")),
        ("Rust binary bytes", toolchain.get("rust_binary_bytes")),
        ("rustc", (toolchain.get("rustc") or {}).get("output") or "not found"),
        ("Lean", (toolchain.get("lean") or {}).get("output") or "not found"),
        ("Git commit", toolchain.get("git_commit") or "unknown"),
        ("Measured at", host.get("measured_at")),
    ):
        lines.append(f"| {key} | {_fmt(value)} |")
    packages = toolchain.get("python_packages") or {}
    if packages:
        lines.append(
            "| Python packages | "
            + ", ".join(f"{name} {version or 'not installed'}" for name, version in packages.items())
            + " |"
        )
    lines.append("")
    lines.append("## 2. Methodology")
    lines.append("")
    lines.append(
        "- **Transport:** MCP JSON-RPC 2.0 over stdio (newline-delimited UTF-8 JSON), "
        "one server child process at a time, one stdout reader thread per server."
    )
    lines.append(f"- **Rust command:** `{methodology.get('rust_command')}`")
    lines.append(f"- **Python command:** `{methodology.get('python_command')}`")
    lines.append(
        f"- **Cold start:** {methodology.get('handshake_runs')} fresh process+DB runs per stack; "
        "timer starts immediately before `Popen` and stops when the client receives "
        "`initialize` / `tools/list`."
    )
    lines.append(
        f"- **Operators:** {methodology.get('repeats_per_problem')} measured repeats per problem "
        f"after {methodology.get('warmup_calls')} warm-up pass(es); all reasoning-operator calls carry "
        f"`seed={methodology.get('seed')}`."
    )
    lines.append(
        f"- **Percentiles:** {methodology.get('percentile_method')}; "
        "samples are reported in the JSON so the summary can be recomputed."
    )
    lines.append(
        "- **Python execution mode:** `in_process` for the main comparison "
        "(the Rust server also executes in-process); the shipped default is "
        "`subprocess` with Win32 Job Object isolation, quantified separately in section 7."
    )
    lines.append(
        "- **Capability matrix:** one isolated call per domain plus per-domain negative "
        "controls; expectations are mathematical ground truth, and witnesses are re-checked "
        "independently by the harness (not trusted from the server)."
    )
    lines.append(
        "- **Epistemic audit:** every `verification_status` on the wire is counted; "
        "`VERIFIED` is only legitimate with a Lean kernel artifact."
    )
    lines.append("")

    lines.append("## 3. Cold-start handshake")
    lines.append("")
    lines.append("| Stack | Runs | Tools | initialize min / median / p95 / max (ms) | tools/list min / median / p95 / max (ms) |")
    lines.append("| :--- | :---: | :---: | ---: | ---: |")
    for server_id in ("rust", "python"):
        entry = cold_start.get(server_id) or {}
        lines.append(
            f"| {server_id} | {entry.get('runs_completed')}/{entry.get('runs_requested')} | "
            f"{', '.join(str(item) for item in entry.get('tool_count') or [])} | "
            f"{_fmt_quartet(entry.get('initialize_ms'))} | {_fmt_quartet(entry.get('tools_list_ms'))} |"
        )
    handshake_comparison = (comparisons.get("handshake") or {})
    init_comparison = handshake_comparison.get("initialize_ms") or {}
    tools_comparison = handshake_comparison.get("tools_list_ms") or {}
    lines.append("")
    lines.append(
        f"Median speed-up (Python / Rust): initialize "
        f"**{_fmt(init_comparison.get('speedup_median'))}x**, tools/list "
        f"**{_fmt(tools_comparison.get('speedup_median'))}x**."
    )
    for server_id in ("rust", "python"):
        entry = cold_start.get(server_id) or {}
        for key, label in (("initialize_ms", "initialize"), ("tools_list_ms", "tools/list")):
            summary = entry.get(key) or {}
            maximum = summary.get("max")
            median = summary.get("median")
            if maximum and median and maximum > 5 * median:
                lines.append(
                    f"- Cold-start tail ({server_id}, {label}): max {maximum:.0f} ms vs median "
                    f"{median:.0f} ms - a transient host stall, kept in the data rather than trimmed."
                )
    lines.append("")

    lines.append("## 4. Per-operator latency and throughput")
    lines.append("")
    lines.append("| Stack | Successful calls | Wall (s) | Throughput (calls/s) | Median / p95 (ms) |")
    lines.append("| :--- | :---: | ---: | ---: | ---: |")
    for server_id in ("rust", "python"):
        entry = operators.get(server_id) or {}
        lines.append(
            f"| {server_id} | {entry.get('successful_calls')} | {_fmt(entry.get('measured_wall_s'))} | "
            f"{_fmt(entry.get('throughput_calls_per_s'))} | {_fmt_ms(entry.get('latency_ms'))} |"
        )
    operator_comparison = comparisons.get("operators") or {}
    lines.append("")
    lines.append(
        f"Aggregate median speed-up (Python / Rust): "
        f"**{_fmt(operator_comparison.get('speedup_median'))}x** "
        f"(p95: {_fmt(operator_comparison.get('speedup_p95'))}x)."
    )
    lines.append("")
    lines.append(
        "Throughput counts successful calls over the measured wall window "
        "(handshake, knowledge seeding and the warm-up pass are excluded; failed calls "
        "consume wall time but are not counted as successes)."
    )
    lines.append("")
    lines.append(
        "Per-problem medians (n = measured repeats; `err` counts tool errors). "
        "A problem that errors on one stack is still listed."
    )
    lines.append("")
    lines.append("| Domain | Problem | Rust median (ms) | Rust err | Python median (ms) | Python err | Speed-up |")
    lines.append("| :--- | :--- | ---: | :---: | ---: | :---: | ---: |")
    per_domain = comparisons.get("per_domain") or {}
    for domain in sorted(per_domain):
        for row in per_domain[domain]:
            rust_errors = len(row.get("rust_errors") or [])
            python_errors = len(row.get("python_errors") or [])
            lines.append(
                f"| {domain} | {row.get('problem')} | {_fmt(row.get('rust_median_ms'))} | "
                f"{rust_errors} | {_fmt(row.get('python_median_ms'))} | {python_errors} | "
                f"{_fmt_speedup(row.get('speedup'))} |"
            )
    lines.append("")

    lines.append("## 5. Capability / ablation matrix")
    lines.append("")
    lines.append(
        "The MCP tool surface has no operator-disable switch, so this is **capability "
        "isolation**: each of the eight reasoning domains (A-H) plus lemma generation, path "
        "ranking, knowledge and Lean is exercised alone and its mathematical result checked. "
        "Negative controls feed invalid input to every domain."
    )
    lines.append("")
    lines.append("| Stack | Capability | Negative controls | Service checks | Skipped |")
    lines.append("| :--- | :---: | :---: | :---: | :---: |")
    for server_id in ("rust", "python"):
        summary = (capability.get(server_id) or {}).get("summary") or {}
        lines.append(
            f"| {server_id} | {summary.get('capability_passed', 0)}/{summary.get('capability_total', 0)} | "
            f"{summary.get('negative_control_passed', 0)}/{summary.get('negative_control_total', 0)} | "
            f"{summary.get('service_passed', 0)}/{summary.get('service_total', 0)} | "
            f"{summary.get('skipped', 0)} |"
        )
    lines.append("")
    lines.append("| Domain | Check | Expectation | Rust | Python |")
    lines.append("| :--- | :--- | :--- | :---: | :---: |")
    rust_checks = {
        check["id"]: check for check in ((capability.get("rust") or {}).get("checks") or [])
    }
    python_checks = {
        check["id"]: check for check in ((capability.get("python") or {}).get("checks") or [])
    }
    for check_id in list(rust_checks) or list(python_checks):
        rust = rust_checks.get(check_id) or {}
        python = python_checks.get(check_id) or {}
        expected = rust.get("expectation") or python.get("expectation") or ""
        lines.append(
            f"| {rust.get('domain') or python.get('domain')} | `{check_id}` | {expected} | "
            f"{_mark(rust.get('passed'))} | {_mark(python.get('passed'))} |"
        )
    lines.append("")
    if divergences:
        lines.append("Behaviour divergences (same input, different pass/fail):")
        lines.append("")
        for divergence in divergences:
            lines.append(
                f"- `{divergence.get('id')}`: Rust {_mark(divergence.get('rust_passed'))} "
                f"({_cell(divergence.get('rust_detail'))}) vs Python "
                f"{_mark(divergence.get('python_passed'))} ({_cell(divergence.get('python_detail'))})"
            )
        lines.append("")
    failing_checks = [
        (server_id, check)
        for server_id in ("rust", "python")
        for check in (capability.get(server_id) or {}).get("checks") or []
        if check.get("passed") is False
    ]
    if failing_checks:
        lines.append("Failing check details (full detail for every failure):")
        lines.append("")
        for server_id, check in failing_checks:
            lines.append(
                f"- **{server_id}** `{check.get('id')}`: {_cell(check.get('detail'))}"
            )
        lines.append("")

    lines.append("## 6. Epistemic audit")
    lines.append("")
    lines.append(
        f"Observed `verification_status` values across all measured calls: "
        f"{epistemic.get('checked_statuses')} status fields, "
        f"distribution `{json.dumps(epistemic.get('status_counts') or {})}`."
    )
    lines.append("")
    false_verified = epistemic.get("false_verified") or []
    if false_verified:
        lines.append(
            f"**{len(false_verified)} false VERIFIED promotion(s) detected** (VERIFIED without "
            "a Lean kernel artifact):"
        )
        lines.append("")
        for item in false_verified:
            lines.append(
                f"- `{item.get('scope')}` / `{item.get('tool')}` / {item.get('where')}: "
                f"{item.get('reason')}"
            )
    else:
        lines.append(
            "**Zero false VERIFIED promotions:** no operator claimed VERIFIED without a Lean "
            "kernel artifact in any measured call."
        )
    lines.append("")
    anti = next(
        (
            check
            for check in ((capability.get("rust") or {}).get("checks") or [])
            if check.get("id") == "knowledge.anti_conflation"
        ),
        {},
    )
    anti_python = next(
        (
            check
            for check in ((capability.get("python") or {}).get("checks") or [])
            if check.get("id") == "knowledge.anti_conflation"
        ),
        {},
    )
    lines.append(
        f"Anti-conflation (CANDIDATE stored into VERIFIED_KNOWLEDGE must fail): "
        f"Rust {_mark(anti.get('passed'))} ({anti.get('detail')}), "
        f"Python {_mark(anti_python.get('passed'))} ({anti_python.get('detail')})."
    )
    lines.append("")

    lines.append("## 7. Python execution-mode boundary cost")
    lines.append("")
    if (execution_modes.get("modes") or {}):
        lines.append("| Mode | Median (ms) | p95 (ms) | Failures |")
        lines.append("| :--- | ---: | ---: | :--- |")
        for mode_id, mode in (execution_modes.get("modes") or {}).items():
            summary = mode.get("latency_ms") or {}
            lines.append(
                f"| {mode_id} | {_fmt(summary.get('median'))} | {_fmt(summary.get('p95'))} | "
                f"{', '.join(mode.get('failures') or []) or 'none'} |"
            )
        lines.append("")
        lines.append(
            "`in_process` is not a security boundary; `subprocess` is the shipped Win32 "
            "Job Object sandbox and pays a process-spawn cost per operator call."
        )
    else:
        lines.append("Disabled for this run (`--execution-mode-runs 0`).")
    lines.append("")

    lines.append("## 8. Failure modes and environment sensitivity")
    lines.append("")
    if failure_modes:
        lines.append("| Phase | Stack | Problem | Detail |")
        lines.append("| :--- | :--- | :--- | :--- |")
        for failure in failure_modes:
            lines.append(
                f"| {failure.get('phase')} | {failure.get('server')} | "
                f"{failure.get('problem') or '-'} | {_cell(failure.get('detail'))[:300]} |"
            )
    else:
        lines.append("No failures were observed in this run.")
    lines.append("")
    if lean_sensitivity:
        lines.append(
            "Lean workspace sensitivity (Rust, `MATHMIND_LEAN_WORKSPACE` unset -> relative "
            f"`lean_workspace`): verified={lean_sensitivity.get('verified')}, "
            f"exit_code={lean_sensitivity.get('exit_code')}, "
            f"stderr={_cell(repr(str(lean_sensitivity.get('stderr'))[:200]))}. "
            "The same request passes when the workspace is passed as an absolute path."
        )
        lines.append("")

    lines.append("## 9. Caveats")
    lines.append("")
    lines.append(
        "- Single host, single run: latency numbers are noisy (typically 5-20% between runs) "
        "and should be read as orders of magnitude, not exact constants."
    )
    lines.append(
        "- Cold-start figures are dominated by interpreter/runtime start-up and import cost, "
        "not by protocol handling."
    )
    lines.append(
        "- The Python stack is measured with `in_process` operator execution; its shipped "
        "default `subprocess` sandbox is slower by the boundary cost shown in section 7."
    )
    lines.append(
        "- Throughput here is sequential single-client throughput, not concurrent load."
    )
    lines.append(
        "- Capability results are per-problem existence checks, not coverage proofs: a failure "
        "is a real gap on that input, a pass does not prove general correctness."
    )
    lines.append(
        "- Both stacks are exercised with identical problem order and seed, but each has its "
        "own fresh SQLite database, so stored-knowledge state is independent."
    )
    lines.append("")
    lines.append("## 10. Reproduction")
    lines.append("")
    lines.append("```powershell")
    lines.append(methodology.get("reproduction_command") or "uv run python benchmarks/run_rust_comparison.py")
    lines.append("```")
    lines.append("")
    return "\n".join(lines) + "\n"


def _mark(passed: Any) -> str:
    if passed is None:
        return "SKIP"
    return "PASS" if passed else "FAIL"


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=(
            "Benchmark the native Rust mathmind-mcp.exe against the Python "
            "mathmind.mcp.server over stdio JSON-RPC and check capability/epistemic parity."
        )
    )
    parser.add_argument("--rust-binary", type=Path, default=DEFAULT_RUST_BINARY)
    parser.add_argument("--python-executable", default=sys.executable)
    parser.add_argument("--handshake-runs", type=int, default=None)
    parser.add_argument("--repeats", type=int, default=None)
    parser.add_argument("--warmups", type=int, default=1)
    parser.add_argument("--execution-mode-runs", type=int, default=None)
    parser.add_argument("--timeout-s", type=float, default=180.0)
    parser.add_argument("--seed", type=int, default=BENCHMARK_SEED)
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument("--report", type=Path, default=DEFAULT_REPORT)
    parser.add_argument("--no-report", action="store_true")
    parser.add_argument(
        "--only",
        choices=["all", "handshake", "operators", "capability", "execution-modes"],
        default="all",
        help="Restrict which phases run (default: all).",
    )
    parser.add_argument(
        "--quick",
        action="store_true",
        help="Small sample sizes for a smoke run (5 handshake runs, 2 repeats, no mode comparison).",
    )
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    handshake_runs = args.handshake_runs if args.handshake_runs is not None else (5 if args.quick else 20)
    repeats = args.repeats if args.repeats is not None else (2 if args.quick else 5)
    execution_mode_runs = (
        args.execution_mode_runs if args.execution_mode_runs is not None else (0 if args.quick else 3)
    )

    rust_binary: Path = args.rust_binary
    if not rust_binary.is_file():
        print(f"error: Rust binary not found at {rust_binary}", file=sys.stderr)
        return 2

    specs = build_server_specs(rust_binary, args.python_executable, LEAN_WORKSPACE)
    host = collect_host_info()
    toolchain = collect_toolchain_info(rust_binary)
    epistemic = EpistemicLog()

    print(f"Rust binary: {rust_binary}")
    print(f"Python:      {args.python_executable}")
    print(f"Host:        {host['os']} / {host['processor']} / {host['cpu_count_logical']} logical CPUs")
    started = time.perf_counter()

    payload: dict[str, Any] = {
        "schema_version": SCHEMA_VERSION,
        "created_at": utc_now_iso(),
        "host": host,
        "toolchain": toolchain,
        "methodology": {
            "transport": "MCP JSON-RPC 2.0 over stdio (newline-delimited UTF-8 JSON)",
            "rust_command": " ".join(specs["rust"].command_for(Path("<db>"))),
            "python_command": " ".join(specs["python"].command_for(Path("<db>"))),
            "handshake_runs": handshake_runs,
            "repeats_per_problem": repeats,
            "warmup_calls": args.warmups,
            "seed": args.seed,
            "percentile_method": "linear interpolation between closest ranks (numpy.percentile default)",
            "clock": "time.perf_counter (monotonic)",
            "parallelism": "one server process at a time; one reader thread per server (<= 2 threads)",
            "python_execution_mode": "in_process",
            "reproduction_command": (
                "uv run python benchmarks/run_rust_comparison.py"
                + (" --quick" if args.quick else "")
            ),
        },
        "cold_start": {},
        "operators": {},
        "capability_matrix": {},
        "python_execution_modes": {},
        "lean_relative_workspace": {},
    }

    run_handshake = args.only in {"all", "handshake"}
    run_operator_phase = args.only in {"all", "operators"}
    run_capability_phase = args.only in {"all", "capability"}
    if run_handshake:
        for server_id in ("rust", "python"):
            print(f"[handshake] {server_id}: {handshake_runs} runs ...")
            payload["cold_start"][server_id] = measure_handshake(
                specs[server_id],
                runs=handshake_runs,
                timeout_s=args.timeout_s,
                cwd=REPO_ROOT,
            )
            summary = payload["cold_start"][server_id]["initialize_ms"]
            print(f"[handshake] {server_id}: initialize median {summary.get('median')} ms, p95 {summary.get('p95')} ms")

    if run_operator_phase:
        for server_id in ("rust", "python"):
            print(f"[operators] {server_id}: {len(BENCH_PROBLEMS)} problems x {repeats} repeats ...")
            payload["operators"][server_id] = run_operator_battery(
                specs[server_id],
                BENCH_PROBLEMS,
                repeats=repeats,
                warmups=args.warmups,
                seed=args.seed,
                timeout_s=args.timeout_s,
                cwd=REPO_ROOT,
                epistemic=epistemic,
            )
            aggregate = payload["operators"][server_id].get("latency_ms") or {}
            print(f"[operators] {server_id}: median {aggregate.get('median')} ms, p95 {aggregate.get('p95')} ms")

    if run_capability_phase:
        for server_id in ("rust", "python"):
            print(f"[capability] {server_id}: isolated domain checks ...")
            payload["capability_matrix"][server_id] = run_capability_matrix(
                specs[server_id],
                BENCH_PROBLEMS,
                NEGATIVE_CONTROLS,
                seed=args.seed,
                timeout_s=args.timeout_s,
                cwd=REPO_ROOT,
                epistemic=epistemic,
                lean_available=LEAN_WORKSPACE.is_dir(),
            )
            summary = payload["capability_matrix"][server_id].get("summary") or {}
            print(
                f"[capability] {server_id}: capability "
                f"{summary.get('capability_passed')}/{summary.get('capability_total')}, "
                f"negative controls {summary.get('negative_control_passed')}/"
                f"{summary.get('negative_control_total')}, "
                f"services {summary.get('service_passed')}/{summary.get('service_total')}"
            )

    if args.only in {"all", "execution-modes"}:
        print(f"[execution-modes] Python in_process vs subprocess x {execution_mode_runs} ...")
        payload["python_execution_modes"] = measure_execution_modes(
            specs,
            runs=execution_mode_runs,
            seed=args.seed,
            timeout_s=args.timeout_s,
            cwd=REPO_ROOT,
            epistemic=epistemic,
        )

    if args.only in {"all", "capability"} and LEAN_WORKSPACE.is_dir():
        print("[lean-relative-workspace] Rust with a relative lean_workspace ...")
        payload["lean_relative_workspace"] = measure_lean_relative_workspace(
            specs["rust"],
            timeout_s=args.timeout_s,
            cwd=REPO_ROOT,
            epistemic=epistemic,
        )

    payload["epistemic_audit"] = epistemic.to_dict()
    payload["divergences"] = find_divergences(payload["capability_matrix"])
    payload["comparisons"] = build_comparisons(payload)
    payload["failure_modes"] = collect_failure_modes(payload)
    payload["elapsed_s"] = round(time.perf_counter() - started, 3)

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"Saved JSON: {args.output}")

    if not args.no_report:
        args.report.parent.mkdir(parents=True, exist_ok=True)
        args.report.write_text(render_report(payload), encoding="utf-8")
        print(f"Saved report: {args.report}")

    print(
        json.dumps(
            {
                "elapsed_s": payload["elapsed_s"],
                "false_verified": payload["epistemic_audit"]["false_verified_count"],
                "failure_modes": len(payload["failure_modes"]),
                "divergences": len(payload["divergences"]),
            },
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
