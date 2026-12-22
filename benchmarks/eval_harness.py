"""Reproducible hard-mathematics evaluation harness for MathMind.

Compares three configurations on ``benchmarks/datasets/hard_math_eval.json``:

* **Config A** - baseline stub with no tools at all.
* **Config B** - retrieval-only: the MathMind knowledge tools over stdio, no
  reasoning or verification operators.
* **Config C** - the live MathMind Rust MCP tool surface over stdio
  (``rust/target/release/mathmind-mcp.exe``), one scripted tool call per task.

Configs A and B contain no language model: outside of an external LLM driver
they are *tool-access baselines*, not LLM scores.  The harness never invents an
LLM answer, and every reported number is measured from this run.

Metrics: exact solve/refute/verify accuracy (no partial credit), wire byte and
estimated-token overhead, and Lean 4 kernel verification counts.  Token counts
are explicitly estimates (UTF-8 bytes / 4), not tokenizer output.

Usage::

    uv run python benchmarks/eval_harness.py
    uv run python benchmarks/eval_harness.py --configs C --task-id hme_lean_01
"""

from __future__ import annotations

import argparse
import copy
import hashlib
import json
import math
import os
import platform
import queue
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
BENCHMARKS_DIR = Path(__file__).resolve().parent
DEFAULT_DATASET = BENCHMARKS_DIR / "datasets" / "hard_math_eval.json"
DEFAULT_OUTPUT = BENCHMARKS_DIR / "results" / "hard_math_eval_results.json"
DEFAULT_SERVER_EXE = ROOT / "rust" / "target" / "release" / "mathmind-mcp.exe"
DEFAULT_LEAN_WORKSPACE = ROOT / "lean_workspace"
SEED_PATH = BENCHMARKS_DIR / "datasets" / "prior_knowledge_seed.json"
DEFAULT_SEED = 20261215
PROTOCOL_VERSION = "2025-06-18"
VERDICT_CLASSES = ("solve", "refute", "verify")
# Tools whose server schema accepts a deterministic ``seed`` argument.
SEED_ACCEPTING_TOOLS = frozenset(
    {
        "analyze_structure",
        "search_representations",
        "discover_invariants",
        "transfer_analogy",
        "find_recursive_structure",
        "attack_conjecture",
        "abstract_problem",
        "refine_abstraction",
        "experiment",
        "generate_intermediate_lemmas",
        "rank_reasoning_paths",
        "orchestrate_reasoning",
        "batch_investigate",
    }
)


# ---------------------------------------------------------------------------
# Small utilities
# ---------------------------------------------------------------------------


class HarnessError(RuntimeError):
    """Fatal harness or transport failure."""


def utc_now_iso() -> str:
    """UTC timestamp in ISO-8601 form (second resolution)."""
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())


def sha256_bytes(data: bytes) -> str:
    """Hex SHA-256 of raw bytes."""
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    """Hex SHA-256 of a file, or an empty string when missing."""
    if not path.is_file():
        return ""
    return sha256_bytes(path.read_bytes())


def normalize_text(value: Any) -> str:
    """Collapse whitespace and stringify, for exact structural comparisons."""
    return " ".join(str(value).split())


def normalize_scalar(value: Any) -> str:
    """Normalise one witness scalar (``40``, ``"40"`` and ``" 40 "`` agree)."""
    return normalize_text(value)


def strip_universe(name: str) -> str:
    """Drop a Lean universe suffix: ``Quot.sound.{u}`` -> ``Quot.sound``."""
    return name.split(".{", 1)[0]


def token_estimate(byte_count: int) -> int:
    """Documented heuristic token estimate: ceil(UTF-8 bytes / 4)."""
    return math.ceil(byte_count / 4)


def git_revision() -> str:
    """Current git commit, or an empty string outside a repository."""
    try:
        completed = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=ROOT,
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return ""
    return completed.stdout.strip() if completed.returncode == 0 else ""


# ---------------------------------------------------------------------------
# Wire accounting
# ---------------------------------------------------------------------------


@dataclass
class WireMeter:
    """Exact byte/frame accounting for one stdio JSON-RPC conversation."""

    frames_sent: int = 0
    frames_received: int = 0
    bytes_sent: int = 0
    bytes_received: int = 0

    def record_sent(self, byte_count: int) -> None:
        """Count one outgoing frame."""
        self.frames_sent += 1
        self.bytes_sent += byte_count

    def record_received(self, byte_count: int) -> None:
        """Count one incoming frame."""
        self.frames_received += 1
        self.bytes_received += byte_count

    def merge(self, other: WireMeter) -> None:
        """Add another meter into this one."""
        self.frames_sent += other.frames_sent
        self.frames_received += other.frames_received
        self.bytes_sent += other.bytes_sent
        self.bytes_received += other.bytes_received

    def delta(self, before: WireMeter) -> WireMeter:
        """Difference between this meter and an earlier snapshot."""
        return WireMeter(
            frames_sent=self.frames_sent - before.frames_sent,
            frames_received=self.frames_received - before.frames_received,
            bytes_sent=self.bytes_sent - before.bytes_sent,
            bytes_received=self.bytes_received - before.bytes_received,
        )

    def snapshot(self) -> WireMeter:
        """Immutable copy for later deltas."""
        return copy.copy(self)

    def to_dict(self) -> dict[str, Any]:
        """JSON-ready form with total bytes and the labelled token estimate."""
        total = self.bytes_sent + self.bytes_received
        return {
            "frames_sent": self.frames_sent,
            "frames_received": self.frames_received,
            "bytes_sent": self.bytes_sent,
            "bytes_received": self.bytes_received,
            "bytes_total": total,
            "estimated_tokens_bytes_div_4": token_estimate(total),
            "token_estimate_method": "ceil(utf8_bytes / 4); heuristic, not tokenizer output",
        }


# ---------------------------------------------------------------------------
# Stdio MCP client
# ---------------------------------------------------------------------------


@dataclass
class ToolCall:
    """One ``tools/call`` exchange with its wire and wall-clock cost."""

    name: str
    payload: dict[str, Any]
    is_error: bool
    duration_ms: float
    wire: WireMeter
    rpc_error: dict[str, Any] | None = None


class StdioMCPClient:
    """Minimal MCP JSON-RPC client speaking newline-delimited frames to the exe."""

    def __init__(
        self,
        executable: Path,
        db_path: Path,
        lean_workspace: Path | None,
        label: str,
    ) -> None:
        self.label = label
        self.meter = WireMeter()
        self.handshake_meter = WireMeter()
        self._queue: queue.Queue[bytes] = queue.Queue()
        self._stderr_lines: list[str] = []
        self._closed = False

        env = os.environ.copy()
        env["MATHMIND_DB_PATH"] = str(db_path)
        env["MATHMIND_LOG_LEVEL"] = "off"
        if lean_workspace is not None:
            env["MATHMIND_LEAN_WORKSPACE"] = str(lean_workspace)
        command = [str(executable), "serve", "--db-path", str(db_path), "--transport", "stdio"]
        self.command = command
        self._process = subprocess.Popen(  # noqa: S603 - fixed local executable, no shell
            command,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
        )
        self._stdout_thread = threading.Thread(target=self._pump_stdout, daemon=True)
        self._stderr_thread = threading.Thread(target=self._pump_stderr, daemon=True)
        self._stdout_thread.start()
        self._stderr_thread.start()
        self._next_id = 0

    # -- process pumps ------------------------------------------------------

    def _pump_stdout(self) -> None:
        assert self._process.stdout is not None
        while True:
            line = self._process.stdout.readline()
            if not line:
                return
            self._queue.put(line)

    def _pump_stderr(self) -> None:
        assert self._process.stderr is not None
        for raw in iter(self._process.stderr.readline, b""):
            text = raw.decode("utf-8", "replace").rstrip()
            if text:
                self._stderr_lines.append(text)
                del self._stderr_lines[:-200]

    def stderr_tail(self, limit: int = 20) -> list[str]:
        """Last few stderr lines, for diagnostics."""
        return self._stderr_lines[-limit:]

    # -- framing ------------------------------------------------------------

    def _send(self, payload: dict[str, Any]) -> int:
        if self._process.stdin is None or self._process.poll() is not None:
            raise HarnessError(
                f"{self.label}: server exited (code {self._process.poll()}); "
                f"stderr={self.stderr_tail()}"
            )
        frame = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        frame += b"\n"
        self._process.stdin.write(frame)
        self._process.stdin.flush()
        self.meter.record_sent(len(frame))
        return len(frame)

    def _receive(self, timeout_s: float) -> dict[str, Any]:
        try:
            line = self._queue.get(timeout=timeout_s)
        except queue.Empty as exc:
            raise HarnessError(
                f"{self.label}: timed out after {timeout_s}s waiting for a response; "
                f"stderr={self.stderr_tail()}"
            ) from exc
        self.meter.record_received(len(line))
        try:
            return json.loads(line.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise HarnessError(f"{self.label}: invalid response frame {line[:200]!r}") from exc

    # -- JSON-RPC -----------------------------------------------------------

    def request(
        self,
        method: str,
        params: dict[str, Any],
        timeout_s: float,
    ) -> dict[str, Any]:
        """Send one request and return its JSON-RPC response."""
        self._next_id += 1
        request_id = self._next_id
        self._send({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})
        response = self._receive(timeout_s)
        if response.get("id") != request_id:
            raise HarnessError(
                f"{self.label}: response id {response.get('id')!r} does not match {request_id}"
            )
        return response

    def notify(self, method: str, params: dict[str, Any] | None = None) -> None:
        """Send one JSON-RPC notification."""
        payload: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            payload["params"] = params
        self._send(payload)

    def initialize(self, timeout_s: float = 60.0) -> dict[str, Any]:
        """MCP handshake; returns the initialize result and records its wire cost."""
        before = self.meter.snapshot()
        response = self.request(
            "initialize",
            {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "mathmind-hard-math-eval", "version": "1.0.0"},
            },
            timeout_s,
        )
        self.notify("notifications/initialized")
        if "error" in response:
            raise HarnessError(f"{self.label}: initialize failed: {response['error']}")
        self.handshake_meter = self.meter.delta(before)
        return response.get("result", {})

    def call_tool(
        self,
        name: str,
        arguments: dict[str, Any],
        timeout_s: float,
    ) -> ToolCall:
        """Invoke one MCP tool and decode its JSON payload."""
        before = self.meter.snapshot()
        started = time.perf_counter()
        rpc_error: dict[str, Any] | None = None
        try:
            response = self.request(
                "tools/call", {"name": name, "arguments": arguments}, timeout_s
            )
        except HarnessError:
            raise
        duration_ms = (time.perf_counter() - started) * 1000.0
        wire = self.meter.delta(before)
        if "error" in response:
            rpc_error = response["error"]
            return ToolCall(name, {}, True, duration_ms, wire, rpc_error)

        result = response.get("result", {})
        is_error = bool(result.get("isError", False))
        text = ""
        content = result.get("content")
        if isinstance(content, list) and content:
            first = content[0]
            if isinstance(first, dict):
                text = str(first.get("text", ""))
        payload: dict[str, Any]
        try:
            decoded = json.loads(text)
            payload = decoded if isinstance(decoded, dict) else {"value": decoded}
        except json.JSONDecodeError:
            structured = result.get("structuredContent")
            if isinstance(structured, dict):
                payload = structured
            else:
                payload = {"raw_text": text}
        return ToolCall(name, payload, is_error, duration_ms, wire, rpc_error)

    # -- shutdown -----------------------------------------------------------

    def close(self) -> None:
        """Close stdin (clean EOF), then wait, kill on timeout."""
        if self._closed:
            return
        self._closed = True
        if self._process.stdin is not None:
            try:
                self._process.stdin.close()
            except OSError:
                pass
        try:
            self._process.wait(timeout=15)
        except subprocess.TimeoutExpired:
            self._process.kill()
            self._process.wait(timeout=10)
        self._stdout_thread.join(timeout=5)
        self._stderr_thread.join(timeout=5)


# ---------------------------------------------------------------------------
# Dataset loading
# ---------------------------------------------------------------------------


def load_dataset(path: Path) -> dict[str, Any]:
    """Load and validate the hard-math evaluation dataset."""
    if not path.is_file():
        raise HarnessError(f"dataset not found: {path}")
    document = json.loads(path.read_text(encoding="utf-8"))
    tasks = document.get("tasks")
    if not isinstance(tasks, list) or not tasks:
        raise HarnessError(f"{path}: expected a non-empty 'tasks' list")
    seen: set[str] = set()
    for task in tasks:
        task_id = task.get("task_id")
        if not isinstance(task_id, str) or not task_id:
            raise HarnessError(f"{path}: task without a task_id")
        if task_id in seen:
            raise HarnessError(f"{path}: duplicate task_id {task_id!r}")
        seen.add(task_id)
        expectation = task.get("expectation") or {}
        if not expectation.get("tool"):
            raise HarnessError(f"{task_id}: missing expectation.tool")
        if task.get("verdict_class") not in VERDICT_CLASSES:
            raise HarnessError(f"{task_id}: invalid verdict_class {task.get('verdict_class')!r}")
        ground_truth = task.get("ground_truth") or {}
        if not ground_truth.get("exact_statement"):
            raise HarnessError(f"{task_id}: missing ground_truth.exact_statement")
    return document


def select_tasks(document: dict[str, Any], task_ids: list[str] | None) -> list[dict[str, Any]]:
    """Filter tasks by id, preserving dataset order."""
    tasks = document["tasks"]
    if not task_ids:
        return list(tasks)
    wanted = set(task_ids)
    selected = [task for task in tasks if task["task_id"] in wanted]
    missing = wanted - {task["task_id"] for task in selected}
    if missing:
        raise HarnessError(f"unknown task ids: {sorted(missing)}")
    return selected


# ---------------------------------------------------------------------------
# Payload helpers
# ---------------------------------------------------------------------------


def candidates_of(payload: dict[str, Any]) -> list[dict[str, Any]]:
    """Candidate list from an operator payload."""
    candidates = payload.get("candidates")
    return [item for item in candidates if isinstance(item, dict)] if isinstance(candidates, list) else []


def find_candidate(
    payload: dict[str, Any],
    *,
    canonical_form: str | None = None,
    candidate_id: str | None = None,
    metadata: dict[str, Any] | None = None,
) -> dict[str, Any] | None:
    """First candidate matching every supplied selector exactly."""
    for candidate in candidates_of(payload):
        if canonical_form is not None and normalize_text(candidate.get("canonical_form")) != normalize_text(canonical_form):
            continue
        if candidate_id is not None and normalize_text(candidate.get("id")) != normalize_text(candidate_id):
            continue
        if metadata is not None:
            observed = candidate.get("metadata") or {}
            if any(normalize_text(observed.get(key)) != normalize_text(value) for key, value in metadata.items()):
                continue
        return candidate
    return None


def minimal_counterexample(payload: dict[str, Any]) -> dict[str, Any] | None:
    """Minimal counterexample record from the reproducibility block or evidence."""
    reproducibility = payload.get("reproducibility") or {}
    output = reproducibility.get("output") or {}
    record = output.get("minimal_counterexample")
    if isinstance(record, dict):
        return record
    for evidence in payload.get("evidence") or []:
        if isinstance(evidence, dict) and isinstance(evidence.get("counterexample"), dict):
            return {"assignment": evidence["counterexample"]}
    return None


def counterexample_assignment(payload: dict[str, Any]) -> dict[str, str] | None:
    """Normalised variable assignment of the minimal counterexample."""
    record = minimal_counterexample(payload)
    if record is None:
        return None
    assignment = record.get("assignment")
    if not isinstance(assignment, dict):
        return None
    return {str(key): normalize_scalar(value) for key, value in assignment.items()}


def counterexample_values(payload: dict[str, Any]) -> dict[str, str]:
    """Scalar fields (lhs_value, rhs_value, ...) of the minimal counterexample."""
    record = minimal_counterexample(payload) or {}
    values: dict[str, str] = {}
    for key in ("lhs_value", "rhs_value", "strategy"):
        if key in record:
            values[key] = normalize_scalar(record[key])
    return values


def _check(name: str, expected: Any, observed: Any, ok: bool | None = None) -> dict[str, Any]:
    """One named exact-match check."""
    if ok is None:
        ok = expected == observed
    return {"check": name, "expected": expected, "observed": observed, "ok": bool(ok)}


# ---------------------------------------------------------------------------
# Graders - one per expectation kind, all exact-match
# ---------------------------------------------------------------------------


def _grade_invariant(payload: dict[str, Any], criteria: dict[str, Any]) -> tuple[list[dict[str, Any]], str | None]:
    checks: list[dict[str, Any]] = []
    for required in criteria.get("required_candidates", []):
        candidate = find_candidate(payload, canonical_form=required.get("canonical_form"))
        observed = None if candidate is None else candidate.get("verification_status")
        checks.append(
            _check(
                f"candidate:{required.get('canonical_form')}",
                required.get("verification_status"),
                observed,
                candidate is not None and normalize_text(observed) == normalize_text(required.get("verification_status")),
            )
        )
    for forbidden in criteria.get("forbidden_statuses", []):
        offenders = [
            candidate.get("canonical_form")
            for candidate in candidates_of(payload)
            if normalize_text(candidate.get("verification_status")) == normalize_text(forbidden)
        ]
        checks.append(_check(f"no_status:{forbidden}", [], offenders, not offenders))
    failure = next((c["check"] for c in checks if not c["ok"]), None)
    return checks, failure


def _grade_recurrence(payload: dict[str, Any], criteria: dict[str, Any]) -> tuple[list[dict[str, Any]], str | None]:
    checks: list[dict[str, Any]] = []
    for required in criteria.get("required_candidates", []):
        metadata = required.get("metadata")
        candidate = find_candidate(
            payload,
            canonical_form=required.get("canonical_form"),
            candidate_id=required.get("id"),
            metadata=metadata,
        )
        label = required.get("canonical_form") or json.dumps(metadata, sort_keys=True)
        checks.append(_check(f"candidate:{label}", True, candidate is not None, candidate is not None))
    failure = next((c["check"] for c in checks if not c["ok"]), None)
    return checks, failure


def _grade_refute(payload: dict[str, Any], criteria: dict[str, Any]) -> tuple[list[dict[str, Any]], str | None]:
    checks: list[dict[str, Any]] = []
    expected_status = criteria.get("verification_status")
    checks.append(_check("verification_status", expected_status, payload.get("verification_status")))
    expected_assignment = criteria.get("counterexample")
    if expected_assignment is not None:
        observed = counterexample_assignment(payload) or {}
        expected = {str(key): normalize_scalar(value) for key, value in expected_assignment.items()}
        checks.append(_check("counterexample", expected, observed))
    for key, value in (criteria.get("counterexample_values") or {}).items():
        observed_values = counterexample_values(payload)
        checks.append(_check(f"counterexample.{key}", normalize_scalar(value), observed_values.get(key)))
    failure = next((c["check"] for c in checks if not c["ok"]), None)
    return checks, failure


def _grade_bounded_support(payload: dict[str, Any], criteria: dict[str, Any]) -> tuple[list[dict[str, Any]], str | None]:
    checks: list[dict[str, Any]] = []
    checks.append(_check("verification_status", criteria.get("verification_status"), payload.get("verification_status")))
    output = (payload.get("reproducibility") or {}).get("output") or {}
    checks.append(_check("verdict", criteria.get("verdict"), output.get("verdict")))
    record = minimal_counterexample(payload)
    if criteria.get("counterexample_is_null"):
        checks.append(_check("minimal_counterexample", None, record, record is None))
    failure = next((c["check"] for c in checks if not c["ok"]), None)
    return checks, failure


def _grade_analogy(payload: dict[str, Any], criteria: dict[str, Any]) -> tuple[list[dict[str, Any]], str | None]:
    checks: list[dict[str, Any]] = []
    classification = None
    for candidate in candidates_of(payload):
        metadata = candidate.get("metadata") or {}
        if metadata.get("classification"):
            classification = metadata["classification"]
            break
    checks.append(_check("classification", criteria.get("classification"), classification))
    claim = criteria.get("transferred_claim")
    transfer = find_candidate(payload, canonical_form=f"transfer({claim})")
    observed_status = None if transfer is None else transfer.get("verification_status")
    checks.append(_check(f"transfer({claim}).verification_status", criteria.get("transfer_status"), observed_status))
    failure = next((c["check"] for c in checks if not c["ok"]), None)
    return checks, failure


def _grade_abstraction(payload: dict[str, Any], criteria: dict[str, Any]) -> tuple[list[dict[str, Any]], str | None]:
    checks: list[dict[str, Any]] = []
    for name, required in (criteria.get("structures") or {}).items():
        candidate = find_candidate(payload, canonical_form=name)
        metadata = (candidate or {}).get("metadata") or {}
        checks.append(
            _check(
                f"{name}.satisfied",
                required.get("satisfied"),
                metadata.get("satisfied"),
                candidate is not None and metadata.get("satisfied") == required.get("satisfied"),
            )
        )
        if "missing_axioms" in required:
            observed = sorted(normalize_text(axiom) for axiom in metadata.get("missing_axioms") or [])
            expected = sorted(normalize_text(axiom) for axiom in required["missing_axioms"])
            checks.append(_check(f"{name}.missing_axioms", expected, observed))
    failure = next((c["check"] for c in checks if not c["ok"]), None)
    return checks, failure


def _grade_verify(payload: dict[str, Any], criteria: dict[str, Any]) -> tuple[list[dict[str, Any]], str | None]:
    checks: list[dict[str, Any]] = []
    for key in ("verified", "statement_matched", "has_sorry", "exit_code"):
        if key in criteria:
            checks.append(_check(key, criteria[key], payload.get(key)))
    if "forbidden_constructs" in criteria:
        observed = sorted(normalize_text(item) for item in payload.get("forbidden_constructs") or [])
        expected = sorted(normalize_text(item) for item in criteria["forbidden_constructs"])
        checks.append(_check("forbidden_constructs", expected, observed))
    for item in criteria.get("forbidden_constructs_contains", []):
        observed = [normalize_text(entry) for entry in payload.get("forbidden_constructs") or []]
        checks.append(_check(f"forbidden_constructs_contains:{item}", True, item in observed, item in observed))
    if "unintended_axioms" in criteria:
        observed = sorted(normalize_text(item) for item in payload.get("unintended_axioms") or [])
        expected = sorted(normalize_text(item) for item in criteria["unintended_axioms"])
        checks.append(_check("unintended_axioms", expected, observed))
    if "allowed_axioms" in criteria:
        allowed = {strip_universe(item) for item in criteria["allowed_axioms"]}
        observed = [strip_universe(item) for item in payload.get("axioms_used") or []]
        unexpected = [item for item in observed if item not in allowed]
        checks.append(_check("axioms_used_subset", sorted(allowed), sorted(set(observed)), not unexpected))
    failure = next((c["check"] for c in checks if not c["ok"]), None)
    return checks, failure


GRADERS = {
    "invariant": _grade_invariant,
    "recurrence": _grade_recurrence,
    "refute": _grade_refute,
    "bounded_support": _grade_bounded_support,
    "analogy": _grade_analogy,
    "abstraction": _grade_abstraction,
    "verify": _grade_verify,
}


def lean_artifact_summary(payload: dict[str, Any]) -> dict[str, Any]:
    """Compact kernel-audit fields of a verify_lean artifact."""
    return {
        key: payload.get(key)
        for key in (
            "id",
            "theorem_name",
            "expected_statement",
            "verified",
            "statement_matched",
            "has_sorry",
            "forbidden_constructs",
            "axioms_used",
            "unintended_axioms",
            "exit_code",
        )
    }


def grade_task(
    task: dict[str, Any],
    payload: dict[str, Any],
    *,
    tool_error: str | None = None,
) -> dict[str, Any]:
    """Exact-match grade one tool payload against the task's ground truth."""
    kind = task["expectation"]["kind"]
    criteria = task["expectation"].get("criteria") or {}
    if tool_error is not None:
        return {
            "passed": False,
            "failure": tool_error,
            "checks": [],
            "predicted": {"error": tool_error},
            "lean_artifact": None,
        }
    grader = GRADERS.get(kind)
    if grader is None:
        return {
            "passed": False,
            "failure": f"no grader for expectation kind {kind!r}",
            "checks": [],
            "predicted": {},
            "lean_artifact": None,
        }
    checks, failure = grader(payload, criteria)
    predicted: dict[str, Any] = {
        "verification_status": payload.get("verification_status"),
        "candidate_count": len(candidates_of(payload)),
    }
    if kind == "refute":
        predicted["counterexample"] = counterexample_assignment(payload)
        predicted["counterexample_values"] = counterexample_values(payload)
    if kind == "bounded_support":
        predicted["verdict"] = ((payload.get("reproducibility") or {}).get("output") or {}).get("verdict")
    if kind == "analogy":
        predicted["transferred_claim_status"] = (
            find_candidate(payload, canonical_form=f"transfer({criteria.get('transferred_claim')})") or {}
        ).get("verification_status")
    if kind == "verify":
        predicted.update(lean_artifact_summary(payload))
    return {
        "passed": failure is None,
        "failure": failure,
        "checks": checks,
        "predicted": predicted,
        "lean_artifact": lean_artifact_summary(payload) if kind == "verify" else None,
    }


# ---------------------------------------------------------------------------
# Configuration runners
# ---------------------------------------------------------------------------


def _task_outcome(
    task: dict[str, Any],
    *,
    config_id: str,
    passed: bool,
    failure: str | None,
    predicted: dict[str, Any],
    checks: list[dict[str, Any]] | None = None,
    duration_ms: float = 0.0,
    wire: WireMeter | None = None,
    tool_calls: int = 0,
    tools_called: list[str] | None = None,
    error: str | None = None,
    lean_artifact: dict[str, Any] | None = None,
    auxiliary: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """One per-task result record."""
    return {
        "task_id": task["task_id"],
        "config_id": config_id,
        "category": task["category"],
        "verdict_class": task["verdict_class"],
        "expectation_kind": task["expectation"]["kind"],
        "ground_truth_status": (task.get("ground_truth") or {}).get("status"),
        "passed": passed,
        "failure": failure,
        "predicted": predicted,
        "checks": checks or [],
        "duration_ms": round(duration_ms, 3),
        "tool_calls": tool_calls,
        "tools_called": tools_called or [],
        "wire": (wire or WireMeter()).to_dict(),
        "error": error,
        "lean_artifact": lean_artifact,
        "auxiliary": auxiliary or {},
    }


def run_config_a(tasks: list[dict[str, Any]]) -> dict[str, Any]:
    """Config A: no-tool baseline stub.

    The stub has no mathematical engine and no LLM, so it can only answer
    INCONCLUSIVE.  It is a lower bound on tool access, never an LLM score.
    """
    started = time.perf_counter()
    outcomes = [
        _task_outcome(
            task,
            config_id="A",
            passed=False,
            failure="no tools: baseline stub cannot decide (external LLM driver required)",
            predicted={"verification_status": "INCONCLUSIVE", "capability": "none"},
        )
        for task in tasks
    ]
    return _config_report(
        config_id="A",
        description="Baseline stub: no tools, no engine, no LLM driver.",
        driver="stub",
        requires_external_llm_driver=True,
        outcomes=outcomes,
        handshake=WireMeter(),
        seeding=WireMeter(),
        task_wire=WireMeter(),
        seed_items=0,
        seed_failures=0,
        duration_ms=(time.perf_counter() - started) * 1000.0,
        server_command=[],
    )


def _load_seed_items(path: Path) -> list[dict[str, Any]]:
    """Background knowledge items used to give retrieval a real corpus."""
    if not path.is_file():
        return []
    document = json.loads(path.read_text(encoding="utf-8"))
    items = document.get("items", document) if isinstance(document, dict) else document
    return [item for item in items if isinstance(item, dict)]


def _seed_knowledge_base(
    client: StdioMCPClient,
    seed_items: list[dict[str, Any]],
    timeout_s: float,
) -> tuple[WireMeter, int, int]:
    """Store the background corpus through knowledge_store; returns wire, stored, failed."""
    before = client.meter.snapshot()
    stored = 0
    failed = 0
    for item in seed_items:
        original_payload = item.get("payload") if isinstance(item.get("payload"), dict) else {}
        payload: dict[str, Any] = {
            "source": "prior_knowledge_seed.json",
            "original_tier": item.get("tier"),
            "original_verification_status": item.get("verification_status"),
        }
        hints = original_payload.get("hints")
        if isinstance(hints, list) and hints:
            payload["hints"] = [str(hint) for hint in hints]
        arguments: dict[str, Any] = {
            "title": str(item.get("title") or "Untitled background item"),
            "domain": str(item.get("domain") or "general"),
            # Anti-conflation: never claim a tier the harness did not verify.
            "tier": "CANDIDATE_KNOWLEDGE",
            "verification_status": "CANDIDATE",
            "statement_text": str(item.get("statement_text") or ""),
            "payload": payload,
            "on_duplicate": "return_existing",
        }
        canonical = item.get("canonical_form")
        if isinstance(canonical, str) and canonical.strip():
            arguments["canonical_form"] = canonical
        outcome = client.call_tool("knowledge_store", arguments, timeout_s)
        if outcome.is_error or outcome.rpc_error is not None:
            failed += 1
        else:
            stored += 1
    return client.meter.delta(before), stored, failed


def _start_client(
    *,
    executable: Path,
    db_path: Path,
    lean_workspace: Path | None,
    label: str,
    timeout_s: float,
) -> StdioMCPClient:
    """Spawn the server and complete the MCP handshake."""
    client = StdioMCPClient(executable, db_path, lean_workspace, label)
    try:
        client.initialize(timeout_s=timeout_s)
    except Exception:
        client.close()
        raise
    return client


def _retrieval_query(task: dict[str, Any]) -> str:
    """Search text for Config B (statement + title + category)."""
    return " ".join(
        part
        for part in (
            str(task.get("title") or ""),
            str(task.get("statement") or ""),
            str(task.get("category") or ""),
        )
        if part
    )


def run_config_b(
    tasks: list[dict[str, Any]],
    *,
    executable: Path,
    lean_workspace: Path,
    seed_items: list[dict[str, Any]],
    timeout_s: float,
) -> dict[str, Any]:
    """Config B: retrieval-only over the knowledge tools.

    The agent can search a pre-seeded corpus but has no reasoning or
    verification operators, so it cannot emit an audited verdict.  A task is
    marked with ``retrieval_exact_match`` when a retrieved item states the
    exact expected result; ``passed`` still stays False because no verdict or
    Lean artifact was produced.
    """
    started = time.perf_counter()
    outcomes: list[dict[str, Any]] = []
    task_wire = WireMeter()
    seed_wire = WireMeter()
    seed_failures = 0
    with tempfile.TemporaryDirectory(prefix="mathmind_eval_b_") as tmp:
        db_path = Path(tmp) / "knowledge.db"
        client = _start_client(
            executable=executable,
            db_path=db_path,
            lean_workspace=lean_workspace,
            label="config B",
            timeout_s=timeout_s,
        )
        try:
            seed_wire, _stored, seed_failures = _seed_knowledge_base(client, seed_items, timeout_s)
            for task in tasks:
                before = client.meter.snapshot()
                call = client.call_tool(
                    "knowledge_search",
                    {"query": _retrieval_query(task), "limit": 5},
                    timeout_s,
                )
                wire = client.meter.delta(before)
                task_wire.merge(wire)
                results = call.payload.get("results") if isinstance(call.payload, dict) else None
                results = [item for item in results if isinstance(item, dict)] if isinstance(results, list) else []
                statements = []
                for result in results:
                    item = result.get("item") or {}
                    statements.append(normalize_text(item.get("statement_text")))
                    statements.append(normalize_text(item.get("canonical_form")))
                exact = any(
                    normalize_text(task["ground_truth"]["exact_statement"]) == statement
                    for statement in statements
                    if statement
                )
                scores = [float(result.get("score") or 0.0) for result in results]
                hit = bool(scores) and max(scores) >= 0.15
                error_text = None
                if call.rpc_error is not None:
                    error_text = json.dumps(call.rpc_error)
                elif call.is_error:
                    error_text = json.dumps(call.payload.get("error_code") or call.payload)[:300]
                outcomes.append(
                    _task_outcome(
                        task,
                        config_id="B",
                        passed=False,
                        failure=(
                            "retrieval-only agent cannot emit an audited verdict "
                            "(external LLM driver required)"
                        ),
                        predicted={"verification_status": "INCONCLUSIVE", "retrieval_only": True},
                        duration_ms=call.duration_ms,
                        wire=wire,
                        tool_calls=1,
                        tools_called=["knowledge_search"],
                        error=error_text,
                        auxiliary={
                            "retrieved_count": len(results),
                            "max_retrieval_score": round(max(scores), 4) if scores else 0.0,
                            "retrieval_hit": hit,
                            "retrieval_exact_match": exact,
                        },
                    )
                )
            handshake = client.handshake_meter
            command = client.command
        finally:
            client.close()
    return _config_report(
        config_id="B",
        description="Retrieval-only: knowledge tools over stdio, no reasoning/verification operators.",
        driver="retrieval",
        requires_external_llm_driver=True,
        outcomes=outcomes,
        handshake=handshake,
        seeding=seed_wire,
        task_wire=task_wire,
        seed_items=len(seed_items),
        seed_failures=seed_failures,
        duration_ms=(time.perf_counter() - started) * 1000.0,
        server_command=command,
    )


def run_config_c(
    tasks: list[dict[str, Any]],
    *,
    executable: Path,
    lean_workspace: Path,
    seed_items: list[dict[str, Any]],
    timeout_s: float,
    seed: int = DEFAULT_SEED,
) -> dict[str, Any]:
    """Config C: the live Rust MCP surface, one scripted primary tool call per task."""
    started = time.perf_counter()
    outcomes: list[dict[str, Any]] = []
    task_wire = WireMeter()
    seed_wire = WireMeter()
    seed_failures = 0
    with tempfile.TemporaryDirectory(prefix="mathmind_eval_c_") as tmp:
        db_path = Path(tmp) / "knowledge.db"
        client = _start_client(
            executable=executable,
            db_path=db_path,
            lean_workspace=lean_workspace,
            label="config C",
            timeout_s=timeout_s,
        )
        try:
            seed_wire, _stored, seed_failures = _seed_knowledge_base(client, seed_items, timeout_s)
            for task in tasks:
                expectation = task["expectation"]
                arguments = dict(expectation["arguments"])
                if expectation["tool"] in SEED_ACCEPTING_TOOLS:
                    arguments.setdefault("seed", seed)
                before = client.meter.snapshot()
                try:
                    call = client.call_tool(
                        expectation["tool"], arguments, timeout_s
                    )
                except HarnessError as exc:
                    task_wire.merge(client.meter.delta(before))
                    outcomes.append(
                        _task_outcome(
                            task,
                            config_id="C",
                            passed=False,
                            failure=str(exc),
                            predicted={},
                            tools_called=[expectation["tool"]],
                            error=str(exc),
                        )
                    )
                    continue
                wire = client.meter.delta(before)
                task_wire.merge(wire)
                tool_error = None
                if call.rpc_error is not None:
                    tool_error = f"JSON-RPC error: {json.dumps(call.rpc_error)}"
                elif call.is_error:
                    tool_error = (
                        "tool error: "
                        + json.dumps(call.payload.get("error_code") or call.payload)[:300]
                    )
                graded = grade_task(task, call.payload, tool_error=tool_error)
                outcomes.append(
                    _task_outcome(
                        task,
                        config_id="C",
                        passed=graded["passed"],
                        failure=graded["failure"],
                        predicted=graded["predicted"],
                        checks=graded["checks"],
                        duration_ms=call.duration_ms,
                        wire=wire,
                        tool_calls=1,
                        tools_called=[expectation["tool"]],
                        error=tool_error,
                        lean_artifact=graded["lean_artifact"],
                    )
                )
            handshake = client.handshake_meter
            command = client.command
        finally:
            client.close()
    return _config_report(
        config_id="C",
        description="Full MathMind Rust MCP surface over stdio (live executable).",
        driver="mathmind_rust_mcp",
        requires_external_llm_driver=False,
        outcomes=outcomes,
        handshake=handshake,
        seeding=seed_wire,
        task_wire=task_wire,
        seed_items=len(seed_items),
        seed_failures=seed_failures,
        duration_ms=(time.perf_counter() - started) * 1000.0,
        server_command=command,
    )


def _config_report(
    *,
    config_id: str,
    description: str,
    driver: str,
    requires_external_llm_driver: bool,
    outcomes: list[dict[str, Any]],
    handshake: WireMeter,
    seeding: WireMeter,
    task_wire: WireMeter,
    seed_items: int,
    seed_failures: int,
    duration_ms: float,
    server_command: list[str],
) -> dict[str, Any]:
    """Per-config metrics: accuracy by verdict class, wire, and Lean kernel counts."""
    total = len(outcomes)
    passed = sum(1 for outcome in outcomes if outcome["passed"])
    by_verdict: dict[str, Any] = {}
    for verdict in VERDICT_CLASSES:
        group = [outcome for outcome in outcomes if outcome["verdict_class"] == verdict]
        group_passed = sum(1 for outcome in group if outcome["passed"])
        by_verdict[verdict] = {
            "passed": group_passed,
            "total": len(group),
            "accuracy": round(group_passed / len(group), 4) if group else 0.0,
        }

    verify_outcomes = [outcome for outcome in outcomes if outcome["expectation_kind"] == "verify"]
    verify_attempts = [
        outcome for outcome in outcomes if "verify_lean" in outcome["tools_called"]
    ]
    artifacts = [outcome["lean_artifact"] for outcome in verify_attempts if outcome["lean_artifact"]]
    kernel_verified = sum(1 for artifact in artifacts if artifact.get("verified") is True)
    kernel_statement_matched = sum(1 for artifact in artifacts if artifact.get("statement_matched") is True)
    kernel_no_sorry = sum(1 for artifact in artifacts if artifact.get("has_sorry") is False)
    kernel_no_unintended = sum(1 for artifact in artifacts if not artifact.get("unintended_axioms"))

    durations = [float(outcome["duration_ms"]) for outcome in outcomes]
    total_wire = WireMeter()
    total_wire.merge(handshake)
    total_wire.merge(seeding)
    total_wire.merge(task_wire)

    return {
        "config_id": config_id,
        "description": description,
        "driver": driver,
        "requires_external_llm_driver": requires_external_llm_driver,
        "server_command": server_command,
        "tasks_total": total,
        "tasks_passed": passed,
        "exact_accuracy": round(passed / total, 4) if total else 0.0,
        "by_verdict": by_verdict,
        "lean_kernel": {
            "kernel_tasks_total": len(verify_outcomes),
            "kernel_checks": len(verify_attempts),
            "kernel_tasks_not_attempted": len(verify_outcomes) - len(verify_attempts),
            "kernel_verified": kernel_verified,
            "kernel_rejected": len(verify_attempts) - kernel_verified,
            "statement_matched": kernel_statement_matched,
            "no_sorry": kernel_no_sorry,
            "no_unintended_axioms": kernel_no_unintended,
            "note": "Counts are real tool outcomes; a check is a verify_lean call, not an LLM attempt.",
        },
        "wire": {
            "handshake": handshake.to_dict(),
            "knowledge_seeding": seeding.to_dict(),
            "task_calls": task_wire.to_dict(),
            "total": total_wire.to_dict(),
        },
        "knowledge_seed": {"items_offered": seed_items, "store_failures": seed_failures},
        "duration_ms": round(duration_ms, 3),
        "median_task_ms": round(sorted(durations)[len(durations) // 2], 3) if durations else 0.0,
        "task_results": outcomes,
    }


def summarize_multiseed(
    config_reports: list[dict[str, Any]], seeds: list[int]
) -> dict[str, Any]:
    """Aggregate per-seed Config reports into multi-seed statistics.

    Reports accuracy mean/sample-std/95% CI half-width across seeds,
    per-task pass rates, and the false-verification count (predicted
    VERIFIED where ground truth is not VERIFIED) — the safety metric
    that must stay 0. Pure function over report dicts (unit-testable
    without running any config).
    """
    if len(config_reports) != len(seeds):
        raise HarnessError("multiseed: reports/seeds length mismatch")
    accuracies: list[float] = []
    per_task: dict[str, dict[str, Any]] = {}
    false_verifications = 0
    total_outcomes = 0
    for report in config_reports:
        accuracies.append(float(report.get("exact_accuracy", 0.0)))
        for outcome in report.get("task_results") or []:
            total_outcomes += 1
            entry = per_task.setdefault(
                outcome["task_id"], {"passes": 0, "runs": 0, "pass_rate": 0.0}
            )
            entry["runs"] += 1
            if outcome.get("passed"):
                entry["passes"] += 1
            predicted_status = (outcome.get("predicted") or {}).get(
                "verification_status"
            )
            if (
                predicted_status == "VERIFIED"
                and outcome.get("ground_truth_status") != "VERIFIED"
            ):
                false_verifications += 1
    for entry in per_task.values():
        entry["pass_rate"] = (
            round(entry["passes"] / entry["runs"], 4) if entry["runs"] else 0.0
        )
    n = len(accuracies)
    mean = sum(accuracies) / n if n else 0.0
    if n > 1:
        variance = sum((value - mean) ** 2 for value in accuracies) / (n - 1)
        std = math.sqrt(variance)
    else:
        std = 0.0
    ci95_halfwidth = 1.96 * std / math.sqrt(n) if n else 0.0
    return {
        "seeds": list(seeds),
        "per_seed_accuracy": [round(value, 4) for value in accuracies],
        "mean_accuracy": round(mean, 4),
        "sample_std": round(std, 4),
        "ci95_halfwidth": round(ci95_halfwidth, 4),
        "per_task_pass_rate": per_task,
        "false_verifications": false_verifications,
        "false_verification_rate": round(
            false_verifications / total_outcomes, 4
        )
        if total_outcomes
        else 0.0,
        "total_outcomes": total_outcomes,
    }


# ---------------------------------------------------------------------------
# Report assembly
# ---------------------------------------------------------------------------


def _lean_toolchain(path: Path) -> str:
    """Pinned Lean toolchain of the workspace, when present."""
    toolchain = path / "lean-toolchain"
    return toolchain.read_text(encoding="utf-8").strip() if toolchain.is_file() else ""


def _binary_version(executable: Path) -> str:
    """`mathmind-mcp --version` output, best effort."""
    if not executable.is_file():
        return ""
    try:
        completed = subprocess.run(
            [str(executable), "--version"],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return ""
    return (completed.stdout or completed.stderr).strip().splitlines()[0] if completed.stdout or completed.stderr else ""


def build_report(
    *,
    document: dict[str, Any],
    dataset_path: Path,
    configs: dict[str, Any],
    executable: Path,
    lean_workspace: Path,
    started_at: str,
    duration_s: float,
    seed: int,
) -> dict[str, Any]:
    """Assemble the full reproducible results document."""
    tasks = document["tasks"]
    category_counts: dict[str, int] = {}
    kind_counts: dict[str, int] = {}
    verdict_counts: dict[str, int] = {}
    for task in tasks:
        category_counts[task["category"]] = category_counts.get(task["category"], 0) + 1
        kind_counts[task["expectation"]["kind"]] = kind_counts.get(task["expectation"]["kind"], 0) + 1
        verdict_counts[task["verdict_class"]] = verdict_counts.get(task["verdict_class"], 0) + 1

    comparison = {
        "exact_accuracy": {
            config_id: report["exact_accuracy"] for config_id, report in configs.items()
        },
        "solve_accuracy": {
            config_id: report["by_verdict"]["solve"]["accuracy"] for config_id, report in configs.items()
        },
        "refute_accuracy": {
            config_id: report["by_verdict"]["refute"]["accuracy"] for config_id, report in configs.items()
        },
        "verify_accuracy": {
            config_id: report["by_verdict"]["verify"]["accuracy"] for config_id, report in configs.items()
        },
        "lean_kernel_verified": {
            config_id: report["lean_kernel"]["kernel_verified"] for config_id, report in configs.items()
        },
        "wire_bytes_total": {
            config_id: report["wire"]["total"]["bytes_total"] for config_id, report in configs.items()
        },
        "wire_estimated_tokens_total": {
            config_id: report["wire"]["total"]["estimated_tokens_bytes_div_4"]
            for config_id, report in configs.items()
        },
    }

    return {
        "schema_version": "1.0",
        "benchmark": "hard_math_eval",
        "generated_at": started_at,
        "reproducibility": {
            "command": sys.argv,
            "seed": seed,
            "git_commit": git_revision(),
            "python_version": platform.python_version(),
            "platform": platform.platform(),
            "machine": platform.machine(),
            "dataset_path": str(dataset_path),
            "dataset_sha256": sha256_file(dataset_path),
            "server_executable": str(executable),
            "server_executable_bytes": executable.stat().st_size if executable.is_file() else 0,
            "server_executable_sha256": sha256_file(executable),
            "server_version": _binary_version(executable),
            "lean_workspace": str(lean_workspace),
            "lean_toolchain": _lean_toolchain(lean_workspace),
            "duration_s": round(duration_s, 3),
        },
        "dataset": {
            "name": document.get("name"),
            "task_count": len(tasks),
            "categories": dict(sorted(category_counts.items())),
            "expectation_kinds": dict(sorted(kind_counts.items())),
            "verdict_classes": dict(sorted(verdict_counts.items())),
        },
        "metric_definitions": {
            "exact_accuracy": "passed tasks / tasks; no partial credit",
            "solve": "invariant, recurrence, analogy, abstraction and bounded-support tasks",
            "refute": "counterexample tasks and false-transfer analogy tasks",
            "verify": "Lean 4 tasks (positive kernel checks and adversarial negative controls)",
            "wire_bytes": "exact UTF-8 bytes of newline-delimited JSON-RPC frames",
            "token_estimate": "ceil(bytes / 4); a documented heuristic, not a tokenizer",
            "lean_kernel_verified": "verify_lean artifacts with verified=true (all four audit stages)",
        },
        "configurations": configs,
        "comparison": comparison,
        "honesty": {
            "fabricated_llm_scores": False,
            "llm_driver_note": (
                "Config A is a no-tool stub and Config B is retrieval-only. Neither contains a "
                "language model: their scores are tool-access lower bounds, not LLM scores. A full "
                "LLM-in-the-loop comparison requires an external LLM driver, which this harness "
                "does not bundle and does not simulate."
            ),
            "lean_note": (
                "Lean kernel counts come from real verify_lean calls against the local Lean 4 "
                "workspace. Positive tasks pass only when the four-stage audit returns "
                "verified=true; negative controls pass only when it rejects the proof."
            ),
            "bounded_support_note": (
                "One task (hme_support_01) expects bounded support only. It is counted as an "
                "exact tool-behaviour match, never as a proof of the inequality."
            ),
            "environment_note": (
                "Single host, single run; timings and wire sizes are reproducible in structure, "
                "not bit-identical across hosts or Lean cache states."
            ),
        },
    }


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Command-line interface."""
    parser = argparse.ArgumentParser(
        description="Reproducible hard-math evaluation of MathMind Configs A/B/C.",
    )
    parser.add_argument("--dataset", type=Path, default=DEFAULT_DATASET)
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument("--server-exe", type=Path, default=DEFAULT_SERVER_EXE)
    parser.add_argument("--lean-workspace", type=Path, default=DEFAULT_LEAN_WORKSPACE)
    parser.add_argument(
        "--configs",
        nargs="+",
        default=["A", "B", "C"],
        choices=["A", "B", "C"],
    )
    parser.add_argument("--task-id", action="append", default=None)
    parser.add_argument("--seed", type=int, default=DEFAULT_SEED)
    parser.add_argument(
        "--seeds",
        type=str,
        default=None,
        help="Comma-separated seeds for multi-seed Config C statistics "
        "(e.g. --seeds 1,2,3). Overrides --seed for Config C runs; the "
        "first seed's report remains configs['C'].",
    )
    parser.add_argument(
        "--timeout-s",
        type=float,
        default=180.0,
        help="Per-tool-call timeout (the Lean timeout inside a task is separate).",
    )
    parser.add_argument("--quiet", action="store_true")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    """Run the harness, write the JSON report, and print a compact summary."""
    args = parse_args(argv)
    document = load_dataset(args.dataset)
    tasks = select_tasks(document, args.task_id)
    if not args.server_exe.is_file() and any(config in args.configs for config in ("B", "C")):
        raise HarnessError(f"MCP server executable not found: {args.server_exe}")
    if not args.lean_workspace.is_dir() and "C" in args.configs:
        raise HarnessError(f"Lean workspace not found: {args.lean_workspace}")

    seed_items = _load_seed_items(SEED_PATH)
    started_at = utc_now_iso()
    started = time.perf_counter()
    configs: dict[str, Any] = {}
    if "A" in args.configs:
        configs["A"] = run_config_a(tasks)
    if "B" in args.configs:
        configs["B"] = run_config_b(
            tasks,
            executable=args.server_exe,
            lean_workspace=args.lean_workspace,
            seed_items=seed_items,
            timeout_s=args.timeout_s,
        )
    multiseed_summary: dict[str, Any] | None = None
    effective_seed = args.seed
    if "C" in args.configs:
        seeds: list[int] | None = None
        if args.seeds:
            try:
                seeds = [int(part) for part in args.seeds.split(",") if part.strip()]
            except ValueError as exc:
                raise HarnessError(f"invalid --seeds value {args.seeds!r}") from exc
            if not seeds:
                raise HarnessError("--seeds must list at least one seed")
        if seeds:
            c_reports = [
                run_config_c(
                    tasks,
                    executable=args.server_exe,
                    lean_workspace=args.lean_workspace,
                    seed_items=seed_items,
                    timeout_s=args.timeout_s,
                    seed=seed_value,
                )
                for seed_value in seeds
            ]
            configs["C"] = c_reports[0]
            effective_seed = seeds[0]
            multiseed_summary = summarize_multiseed(c_reports, seeds)
        else:
            configs["C"] = run_config_c(
                tasks,
                executable=args.server_exe,
                lean_workspace=args.lean_workspace,
                seed_items=seed_items,
                timeout_s=args.timeout_s,
                seed=args.seed,
            )
    duration_s = time.perf_counter() - started
    report = build_report(
        document=document,
        dataset_path=args.dataset,
        configs=configs,
        executable=args.server_exe,
        lean_workspace=args.lean_workspace,
        started_at=started_at,
        duration_s=duration_s,
        seed=effective_seed,
    )
    if multiseed_summary is not None:
        report["multiseed"] = multiseed_summary
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    if not args.quiet:
        print(f"hard_math_eval: {len(tasks)} tasks -> {args.output}")
        for config_id, config in configs.items():
            kernel = config["lean_kernel"]
            print(
                f"  Config {config_id}: exact {config['tasks_passed']}/{config['tasks_total']} "
                f"({config['exact_accuracy']:.3f}) | solve {config['by_verdict']['solve']['accuracy']:.3f} "
                f"| refute {config['by_verdict']['refute']['accuracy']:.3f} "
                f"| verify {config['by_verdict']['verify']['accuracy']:.3f} "
                f"| kernel {kernel['kernel_verified']}/{kernel['kernel_checks']} "
                f"| wire {config['wire']['total']['bytes_total']} B "
                f"(~{config['wire']['total']['estimated_tokens_bytes_div_4']} tok est)"
            )
        if multiseed_summary is not None:
            print(
                f"  multiseed seeds={multiseed_summary['seeds']}: "
                f"mean {multiseed_summary['mean_accuracy']:.3f} "
                f"±{multiseed_summary['ci95_halfwidth']:.3f} (95% CI) | "
                f"false-verifications {multiseed_summary['false_verifications']}"
                f"/{multiseed_summary['total_outcomes']}"
            )
        print(f"  duration {duration_s:.1f}s; no LLM scores are fabricated (A/B need an external driver).")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except HarnessError as error:
        print(f"eval_harness: {error}", file=sys.stderr)
        raise SystemExit(1) from error
