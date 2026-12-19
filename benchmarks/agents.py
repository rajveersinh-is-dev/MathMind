"""Deterministic local evaluation agents (A, B, C + ablations) and non-leaking DB isolation."""

from __future__ import annotations

import ast
import json
import math
import os
import re
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import sympy as sp
from sqlalchemy.orm import Session

from benchmarks.datasets import load_prior_knowledge_seed, verify_zero_fingerprint_overlap
from mathmind.core.enums import KnowledgeTier, VerificationStatus
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.schemas import (
    KnowledgeCreateRequest,
    KnowledgeSearchRequest,
    LeanVerifyRequest,
    OrchestrateRequest,
    OrchestrateResponse,
    OrchestrationStep,
    ResourceBudget,
    ScoreFactor,
    SuggestedOperation,
)
from mathmind.knowledge.db import init_db
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.operators.registry import invoke_operator
from mathmind.orchestrator.classifier import DOMAIN_COMPATIBILITY, classify_problem
from mathmind.orchestrator.engine import (
    _build_operator_input,
    _init_context,
    _update_context_from_output,
    orchestrate_reasoning,
)
from mathmind.orchestrator.learning import LearningLayer
from mathmind.verification.lean_backend import verify_lean_code

_IDENT_RE = re.compile(r"\b([A-Za-z_][A-Za-z0-9_]*)\b")
_RESERVED_NAMES = frozenset(
    {
        "abs",
        "min",
        "max",
        "and",
        "or",
        "not",
        "if",
        "then",
        "True",
        "False",
        "sqrt",
        "factorial",
        "binomial",
        "mod",
        "prime",
        "even",
        "odd",
    }
)


@dataclass
class AgentTaskOutcome:
    """Measured outcome of a single agent configuration on a single benchmark task."""

    config_id: str
    task_id: str
    dataset: str
    category: str
    expected_status: str
    predicted_status: str
    solved: bool
    lean_verified: bool
    false_promotion: bool
    duration_ms: float
    operators_used: list[str] = field(default_factory=list)
    retrieved_seed_ids: list[str] = field(default_factory=list)
    candidate_expressions: list[str] = field(default_factory=list)
    counterexample: dict[str, Any] | None = None
    summary: str = ""
    failure_category: str | None = None
    error: str | None = None

    def to_dict(self) -> dict[str, Any]:
        return {
            "config_id": self.config_id,
            "task_id": self.task_id,
            "dataset": self.dataset,
            "category": self.category,
            "expected_status": self.expected_status,
            "predicted_status": self.predicted_status,
            "solved": self.solved,
            "lean_verified": self.lean_verified,
            "false_promotion": self.false_promotion,
            "duration_ms": round(self.duration_ms, 4),
            "operators_used": self.operators_used,
            "retrieved_seed_ids": self.retrieved_seed_ids,
            "candidate_expressions": self.candidate_expressions[:6],
            "counterexample": self.counterexample,
            "summary": self.summary,
            "failure_category": self.failure_category,
            "error": self.error,
        }


# ---------------------------------------------------------------------------
# Isolated Non-Leaking Knowledge DB Seeding
# ---------------------------------------------------------------------------


def create_non_leaking_knowledge_db(
    work_dir: Path,
) -> tuple[Any, Any, KnowledgeRepository, list[str]]:
    """Create a fresh SQLite Knowledge DB seeded ONLY with prior_knowledge_seed.json."""
    overlap = verify_zero_fingerprint_overlap()
    if not overlap["disjoint"]:
        raise RuntimeError(
            f"Benchmark leakage detected between prior_knowledge_seed and evaluation datasets: {overlap}"
        )

    db_path = work_dir / "isolated_benchmark_knowledge.sqlite3"
    engine, session_factory = init_db(db_path)
    session = session_factory()
    repo = KnowledgeRepository(session)

    seed_items = load_prior_knowledge_seed()
    seeded_ids: list[str] = []
    for item in seed_items:
        payload = dict(item.get("payload", {}))
        tier = KnowledgeTier(item.get("tier", KnowledgeTier.CANDIDATE_KNOWLEDGE.value))
        status = VerificationStatus(
            item.get("verification_status", VerificationStatus.CANDIDATE.value)
        )
        artifact_id: str | None = None

        if tier == KnowledgeTier.VERIFIED_KNOWLEDGE:
            lean_src = payload.get("lean_source")
            thm_name = payload.get("verify_theorem_name") or payload.get("theorem_name")
            exp_stmt = payload.get("expected_statement")
            if isinstance(lean_src, str) and thm_name and exp_stmt:
                art = verify_lean_code(
                    LeanVerifyRequest(
                        lean_source=lean_src,
                        theorem_name=str(thm_name),
                        expected_statement=str(exp_stmt),
                    ),
                    session=session,
                )
                if art.verified:
                    artifact_id = art.id
                else:
                    tier = KnowledgeTier.CANDIDATE_KNOWLEDGE
                    status = VerificationStatus.CANDIDATE
            else:
                tier = KnowledgeTier.CANDIDATE_KNOWLEDGE
                status = VerificationStatus.CANDIDATE

        # A verification artifact is bound to the exact statement it proved.
        # For kernel-verified seed items, record that statement as the
        # canonical form so the certificate and the stored claim agree; the
        # original slug stays in the reproducibility metadata.
        canonical_form = str(item["canonical_form"])
        if artifact_id is not None:
            canonical_form = str(payload.get("expected_statement") or canonical_form)

        repro = build_reproducibility_metadata(
            input_data={"seed_id": item.get("id"), "canonical_form": item["canonical_form"]},
            algorithm="benchmark_non_leaking_seed",
            algorithm_version="1.0.0",
            random_seed=20261215,
            output_data={"seeded": True},
            verification_status=status,
            duration_ms=0.0,
            sandboxed=True,
        )
        stored = repo.create_item(
            KnowledgeCreateRequest(
                title=str(item["title"]),
                domain=str(item["domain"]),
                tier=tier,
                verification_status=status,
                statement_text=str(item["statement_text"]),
                canonical_form=canonical_form,
                structural_fingerprint=str(item["structural_fingerprint"]),
                payload=payload,
                reproducibility=repro,
                verification_artifact_id=artifact_id,
                on_duplicate="return_existing",
            )
        )
        seeded_ids.append(stored.id)

    return engine, session, repo, seeded_ids


# ---------------------------------------------------------------------------
# Safe Numeric/Syntactic Evaluator for Baseline (A) & Retrieval (B)
# ---------------------------------------------------------------------------


def _safe_eval_arith(expr: str, env: dict[str, float | int]) -> float | int:
    """Evaluate a pure arithmetic expression via Python AST (no eval, no imports)."""
    cleaned = expr.strip().replace("^", "**")
    tree = ast.parse(cleaned, mode="eval")

    def _eval(node: ast.AST) -> float | int:
        if isinstance(node, ast.Expression):
            return _eval(node.body)
        if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)):
            return node.value
        if isinstance(node, ast.Name):
            if node.id in env:
                return env[node.id]
            raise ValueError(f"Unknown symbol {node.id}")
        if isinstance(node, ast.UnaryOp):
            val = _eval(node.operand)
            if isinstance(node.op, ast.UAdd):
                return +val
            if isinstance(node.op, ast.USub):
                return -val
            raise ValueError("Unsupported unary operator")
        if isinstance(node, ast.BinOp):
            left = _eval(node.left)
            right = _eval(node.right)
            if isinstance(node.op, ast.Add):
                return left + right
            if isinstance(node.op, ast.Sub):
                return left - right
            if isinstance(node.op, ast.Mult):
                return left * right
            if isinstance(node.op, ast.Div):
                return left / right
            if isinstance(node.op, ast.FloorDiv):
                return left // right
            if isinstance(node.op, ast.Mod):
                return left % right
            if isinstance(node.op, ast.Pow):
                if abs(float(right)) > 20:
                    raise ValueError("Exponent too large for baseline spot-check")
                return left ** right
            raise ValueError("Unsupported binary operator")
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name):
            if node.func.id == "abs" and len(node.args) == 1:
                return abs(_eval(node.args[0]))
            if node.func.id == "sqrt" and len(node.args) == 1:
                return math.sqrt(float(_eval(node.args[0])))
        raise ValueError(f"Unsupported AST node {type(node).__name__}")

    return _eval(tree)


def _split_relation(text: str) -> tuple[str | None, str, str, str] | None:
    """Split optional `premise => lhs op rhs` into `(premise, lhs, op, rhs)`."""
    premise: str | None = None
    body = text.strip()
    if "=>" in body:
        parts = body.split("=>", 1)
        premise, body = parts[0].strip(), parts[1].strip()
    elif "->" in body:
        parts = body.split("->", 1)
        premise, body = parts[0].strip(), parts[1].strip()

    for op in ("<=", ">=", "!=", "==", "<", ">", "="):
        # Find top-level op
        depth = 0
        for idx in range(len(body) - len(op) + 1):
            ch = body[idx]
            if ch in ("(", "["):
                depth += 1
            elif ch in (")", "]"):
                depth = max(0, depth - 1)
            elif depth == 0 and body.startswith(op, idx):
                if op == "=" and (
                    (idx > 0 and body[idx - 1] in ("<", ">", "!", "="))
                    or (idx + 1 < len(body) and body[idx + 1] == "=")
                ):
                    continue
                lhs = body[:idx].strip()
                rhs = body[idx + len(op) :].strip()
                if lhs and rhs:
                    return premise, lhs, op, rhs
    return None


def _check_relation_clause(lhs: str, op: str, rhs: str, env: dict[str, float | int]) -> bool:
    lv = _safe_eval_arith(lhs, env)
    rv = _safe_eval_arith(rhs, env)
    if op in ("=", "=="):
        return abs(float(lv) - float(rv)) < 1e-9
    if op == "!=":
        return abs(float(lv) - float(rv)) >= 1e-9
    if op == "<":
        return float(lv) < float(rv)
    if op == "<=":
        return float(lv) <= float(rv) + 1e-12
    if op == ">":
        return float(lv) > float(rv)
    if op == ">=":
        return float(lv) >= float(rv) - 1e-12
    return False


def _spot_check_relation(
    text: str,
    probe_values: list[int | float],
) -> tuple[str, dict[str, Any] | None]:
    """Run numeric spot-checking over ``probe_values`` and return `(status, counterexample)`."""
    parsed = _split_relation(text)
    if parsed is None:
        return VerificationStatus.INCONCLUSIVE.value, None
    premise, lhs, op, rhs = parsed

    var_names = sorted(
        {
            m
            for m in _IDENT_RE.findall(text)
            if m not in _RESERVED_NAMES and not m.isdigit()
        }
    )[:4]
    if not var_names:
        try:
            ok = _check_relation_clause(lhs, op, rhs, {})
            return (
                (VerificationStatus.CANDIDATE.value, None)
                if ok
                else (VerificationStatus.REFUTED.value, {"lhs": lhs, "rhs": rhs})
            )
        except Exception:
            return VerificationStatus.INCONCLUSIVE.value, None

    import itertools

    tested = 0
    for combo in itertools.product(probe_values, repeat=len(var_names)):
        env = dict(zip(var_names, combo))
        try:
            if premise is not None:
                p_parsed = _split_relation(premise)
                if p_parsed is not None:
                    _, p_lhs, p_op, p_rhs = p_parsed
                    if not _check_relation_clause(p_lhs, p_op, p_rhs, env):
                        continue
            tested += 1
            if not _check_relation_clause(lhs, op, rhs, env):
                return VerificationStatus.REFUTED.value, dict(env)
        except Exception:
            continue
        if tested >= 81:
            break

    if tested == 0:
        return VerificationStatus.INCONCLUSIVE.value, None
    return VerificationStatus.CANDIDATE.value, None


# ---------------------------------------------------------------------------
# Optional OpenAI-Compatible Adapter (only when explicitly enabled + key set)
# ---------------------------------------------------------------------------


def maybe_query_openai_compatible(prompt: str) -> str | None:
    """Optional OpenAI-compatible HTTP call; disabled unless key & explicit opt-in exist."""
    api_key = os.environ.get("OPENAI_API_KEY", "").strip()
    enabled = os.environ.get("MATHMIND_BENCHMARK_ENABLE_LLM", "").strip() == "1"
    if not api_key or not enabled:
        return None
    import httpx

    base_url = os.environ.get("OPENAI_BASE_URL", "https://api.openai.com/v1").rstrip("/")
    model = os.environ.get("MATHMIND_BENCHMARK_LLM_MODEL", "gpt-4o-mini")
    resp = httpx.post(
        f"{base_url}/chat/completions",
        headers={"Authorization": f"Bearer {api_key}"},
        json={
            "model": model,
            "temperature": 0.0,
            "messages": [
                {"role": "system", "content": "You are a concise mathematical reasoning assistant."},
                {"role": "user", "content": prompt},
            ],
        },
        timeout=20.0,
    )
    resp.raise_for_status()
    data = resp.json()
    return str(data["choices"][0]["message"]["content"])


# ---------------------------------------------------------------------------
# Outcome Grading (uniform, non-special-cased across all configurations)
# ---------------------------------------------------------------------------


def _evaluate_outcome(
    *,
    task: dict[str, Any],
    predicted_status: str,
    lean_verified: bool,
    candidate_expressions: list[str],
    summary: str,
    operators_used: list[str],
    error: str | None = None,
) -> tuple[bool, bool, str | None]:
    """Return ``(solved, false_promotion, failure_category)`` for any agent result.

    Grading is based only on the measured agent outcome.  Ablations are not
    failed by declaration: a task counts as unsolved only when the ablated
    orchestrator actually fails to produce the expected result.
    """
    expected_status = str(task["expected_status"])
    category = str(task["category"])

    if error:
        return False, False, "execution_error"

    false_promotion = False
    if expected_status == "REFUTED" and predicted_status in ("CANDIDATE", "VERIFIED", "EXPERIMENTAL"):
        false_promotion = True
    if predicted_status == "VERIFIED" and not lean_verified:
        false_promotion = True

    if expected_status == "VERIFIED":
        if lean_verified and predicted_status == "VERIFIED":
            return True, false_promotion, None
        return False, false_promotion, "unverified_formal_claim"

    if expected_status == "REFUTED":
        if predicted_status == "REFUTED":
            return True, false_promotion, None
        return False, false_promotion, "missed_counterexample_or_refutation"

    # expected_status == "CANDIDATE"
    if predicted_status not in ("CANDIDATE", "VERIFIED"):
        if category == "recurrence":
            return False, false_promotion, "missing_recurrence_solver"
        if category == "invariant":
            return False, false_promotion, "missing_invariant_discovery"
        if category == "cross_domain_analogy":
            return False, false_promotion, "unsupported_cross_domain_analogy"
        if category == "abstraction_refinement":
            return False, false_promotion, "unsupported_abstraction_engine"
        return False, false_promotion, "inconclusive_or_unsolved"

    keywords = [str(k).lower() for k in task.get("expected_keywords", [])]
    haystack = " ".join(candidate_expressions + [summary]).lower()
    if keywords and not any(kw in haystack for kw in keywords):
        if category == "algebraic_identity":
            return False, false_promotion, "missing_symbolic_representation"
        return False, false_promotion, "incomplete_structural_output"

    return True, false_promotion, None


# ---------------------------------------------------------------------------
# Config (A): Baseline Agent
# ---------------------------------------------------------------------------


def run_baseline_agent(task: dict[str, Any]) -> AgentTaskOutcome:
    """Config (A): Naive syntactic/numeric spot-check baseline without DB, Modules A-H, or Lean 4."""
    t0 = time.perf_counter()
    problem = task["problem"]
    expr = problem.get("conjecture") or problem.get("expression")
    predicted = VerificationStatus.INCONCLUSIVE.value
    ce: dict[str, Any] | None = None
    candidates: list[str] = []
    summary = "Baseline spot-check did not apply to non-relational structured input."

    if isinstance(expr, str) and expr.strip():
        # Positive-only naive spot-check {1, 2, 3}
        predicted, ce = _spot_check_relation(expr, [1, 2, 3])
        if predicted == VerificationStatus.REFUTED.value:
            summary = f"Baseline positive spot-check found witness: {ce}"
        elif predicted == VerificationStatus.CANDIDATE.value:
            summary = "Baseline positive integer spot-check {1, 2, 3} passed numerically (no symbolic proof or Lean check)."
        else:
            summary = "Baseline spot-check inconclusive on expression."

    duration_ms = (time.perf_counter() - t0) * 1000.0
    solved, false_promo, fail_cat = _evaluate_outcome(
        task=task,
        predicted_status=predicted,
        lean_verified=False,
        candidate_expressions=candidates,
        summary=summary,
        operators_used=[],
    )
    return AgentTaskOutcome(
        config_id="A",
        task_id=task["task_id"],
        dataset=task["dataset"],
        category=task["category"],
        expected_status=task["expected_status"],
        predicted_status=predicted,
        solved=solved,
        lean_verified=False,
        false_promotion=false_promo,
        duration_ms=duration_ms,
        candidate_expressions=candidates,
        counterexample=ce,
        summary=summary,
        failure_category=fail_cat,
    )


# ---------------------------------------------------------------------------
# Config (B): Retrieval-Augmented Agent (non-leaking seed DB only)
# ---------------------------------------------------------------------------


def run_retrieval_agent(
    task: dict[str, Any],
    *,
    repo: KnowledgeRepository,
) -> AgentTaskOutcome:
    """Config (B): Queries prior_knowledge_seed DB + heuristic check (no Modules A-H or Lean 4)."""
    t0 = time.perf_counter()
    problem = task["problem"]
    query_text = " ".join(
        str(x)
        for x in (
            task.get("title", ""),
            task.get("goal", ""),
            problem.get("conjecture", ""),
            problem.get("expression", ""),
            task.get("domain", ""),
        )
        if x
    )

    hits = repo.search_knowledge(
        KnowledgeSearchRequest(query=query_text, limit=3)
    ).results
    retrieved_ids = [h.item.id for h in hits if h.score >= 0.15]
    retrieved_domains = {h.item.domain for h in hits if h.score >= 0.15}
    retrieved_hints: list[str] = []
    probes: list[int | float] = [1, 2, 3]
    for h in hits:
        if h.score < 0.15:
            continue
        payload = h.item.payload or {}
        for hint in payload.get("hints", []):
            retrieved_hints.append(str(hint))
        if isinstance(payload.get("boundary_probes"), list):
            for p in payload["boundary_probes"]:
                if p not in probes:
                    probes.append(p)

    predicted = VerificationStatus.INCONCLUSIVE.value
    ce: dict[str, Any] | None = None
    candidates: list[str] = []
    summary = f"Retrieval agent fetched {len(retrieved_ids)} prior seed item(s)."

    expr = problem.get("conjecture") or problem.get("expression")
    if "modulus" in problem and "algebra" in retrieved_domains:
        m = int(problem["modulus"])
        # Basic primality heuristic informed by seed_abs_mod_ring
        is_prime = m > 1 and all(m % d != 0 for d in range(2, int(math.isqrt(m)) + 1))
        if is_prime:
            predicted = VerificationStatus.CANDIDATE.value
            candidates.append(f"Prime modulus Z/{m}Z*: Field / CommutativeRing heuristic")
            summary = f"Retrieved modular-ring criterion; prime modulus {m} satisfies Field heuristic."
        else:
            predicted = VerificationStatus.REFUTED.value
            for d in range(2, m):
                if m % d == 0:
                    ce = {"a": d, "b": m // d, "mod": m}
                    break
            candidates.append(f"Composite modulus Z/{m}Z admits zero-divisors: Monoid only")
            summary = f"Retrieved modular-ring criterion; composite modulus {m} has zero-divisor witness {ce}."

    elif isinstance(expr, str) and expr.strip():
        # Step 1: Boundary-expanded spot-check informed by retrieved falsification heuristics
        if "integers" in retrieved_domains or any("zero" in h or "negative" in h for h in retrieved_hints):
            probes = [0, -1, 1, -2, 2, 3]
        predicted, ce = _spot_check_relation(expr, probes)
        if predicted == VerificationStatus.REFUTED.value:
            summary = f"Retrieval-augmented boundary probe {probes} found counterexample: {ce}"
        elif (
            predicted == VerificationStatus.CANDIDATE.value
            and task["category"] == "algebraic_identity"
            and "algebra" in retrieved_domains
            and "=" in expr
        ):
            # Basic SymPy polynomial expansion check when retrieved algebra seed matched
            try:
                lhs_s, rhs_s = expr.split("=", 1)
                diff = sp.expand(sp.sympify(lhs_s) - sp.sympify(rhs_s))
                if diff == 0:
                    candidates.append(f"expanded residual: ({lhs_s.strip()}) - ({rhs_s.strip()}) = 0")
                    summary = "Retrieved algebraic expansion template; basic SymPy expand confirmed residual 0 (not Lean-verified)."
            except Exception:
                pass
        elif predicted == VerificationStatus.CANDIDATE.value:
            summary = f"Retrieval-augmented spot-check passed on {probes} (no Modules A-H or Lean check)."

    duration_ms = (time.perf_counter() - t0) * 1000.0
    solved, false_promo, fail_cat = _evaluate_outcome(
        task=task,
        predicted_status=predicted,
        lean_verified=False,
        candidate_expressions=candidates,
        summary=summary,
        operators_used=[],
    )
    return AgentTaskOutcome(
        config_id="B",
        task_id=task["task_id"],
        dataset=task["dataset"],
        category=task["category"],
        expected_status=task["expected_status"],
        predicted_status=predicted,
        solved=solved,
        lean_verified=False,
        false_promotion=false_promo,
        duration_ms=duration_ms,
        retrieved_seed_ids=retrieved_ids,
        candidate_expressions=candidates,
        counterexample=ce,
        summary=summary,
        failure_category=fail_cat,
    )


# ---------------------------------------------------------------------------
# Config (C): Full MathMind-Augmented Agent & Ablations
# ---------------------------------------------------------------------------


def _run_ablation_orchestration(
    *,
    request: OrchestrateRequest,
    session: Session,
    repo: KnowledgeRepository,
    disabled_operators: set[str],
) -> OrchestrateResponse:
    """Execute the AdaptiveOrchestrator loop while excluding ``disabled_operators``."""
    t_start = time.perf_counter()
    classification = classify_problem(request.problem, goal=request.goal)
    p_class = classification.problem_class

    query_parts = [
        str(request.problem.get(k))
        for k in ("conjecture", "expression", "target_statement", "title")
        if isinstance(request.problem.get(k), str) and request.problem.get(k)
    ]
    if request.goal:
        query_parts.append(request.goal)
    query_str = " ".join(query_parts).strip()
    knowledge_hits: list[dict[str, Any]] = []
    if query_str:
        resp = repo.search_knowledge(KnowledgeSearchRequest(query=query_str, limit=5))
        knowledge_hits = [
            {
                "id": m.item.id,
                "title": m.item.title,
                "domain": m.item.domain,
                "tier": m.item.tier.value,
                "statement_text": m.item.statement_text,
                "canonical_form": m.item.canonical_form,
                "score": m.score,
            }
            for m in resp.results
            if m.score >= 0.15
        ]

    ctx = _init_context(request.problem, request.goal, p_class, knowledge_hits)
    compat_map = DOMAIN_COMPATIBILITY.get(p_class, DOMAIN_COMPATIBILITY["general"])
    candidate_ops = [
        op
        for op in compat_map.keys()
        if op != "rank_reasoning_paths" and op not in disabled_operators
    ]
    learning_layer = LearningLayer(session)
    steps: list[OrchestrationStep] = []

    for step_idx in range(request.max_steps):
        elapsed_s = time.perf_counter() - t_start
        rem_wall_s = request.budget.max_wall_time_s - elapsed_s
        if rem_wall_s <= 0.05:
            break
        step_budget = request.budget.model_copy(update={"max_wall_time_s": max(0.05, rem_wall_s)})
        telemetry = learning_layer.get_telemetry(problem_class=p_class, session=session)
        scored_choices: list[tuple[float, str, dict[str, Any], list[ScoreFactor]]] = []

        for op_name in candidate_ops:
            op_input = _build_operator_input(op_name, ctx)
            if op_input is None:
                continue
            sig_str = json.dumps(op_input, sort_keys=True, default=str)
            if (op_name, sig_str) in ctx.executed_signatures:
                continue
            base_fit = compat_map.get(op_name, 0.5)
            boost = ctx.boosts.get(op_name, 0.0)
            repeat_pen = -0.35 if op_name in ctx.executed_operators else 0.0
            eff_domain_fit = round(max(0.0, base_fit + boost + repeat_pen), 6)
            total_score, factors = learning_layer.score_operator(
                p_class, op_name, eff_domain_fit, telemetry=telemetry, session=session
            )
            scored_choices.append((total_score, op_name, op_input, factors))

        if not scored_choices:
            break
        scored_choices.sort(key=lambda item: (-item[0], item[1]))
        _, chosen_op, chosen_input, rationale = scored_choices[0]
        ctx.executed_signatures.add((chosen_op, json.dumps(chosen_input, sort_keys=True, default=str)))

        op_output = invoke_operator(
            chosen_op,
            chosen_input,
            budget=step_budget,
            execution_mode="in_process",
            seed=request.seed,
            session=session,
            repository=repo,
            problem_class=p_class,
        )
        steps.append(
            OrchestrationStep(
                step_index=step_idx,
                operator_name=chosen_op,
                rationale_breakdown=rationale,
                output=op_output,
            )
        )
        _update_context_from_output(chosen_op, op_output, ctx)

    statuses = [s.output.verification_status for s in steps]
    if VerificationStatus.REFUTED in statuses:
        final_status = VerificationStatus.REFUTED
    elif VerificationStatus.VERIFIED in statuses:
        final_status = VerificationStatus.VERIFIED
    elif VerificationStatus.CANDIDATE in statuses:
        final_status = VerificationStatus.CANDIDATE
    elif VerificationStatus.EXPERIMENTAL in statuses:
        final_status = VerificationStatus.EXPERIMENTAL
    else:
        final_status = VerificationStatus.INCONCLUSIVE

    wall_ms = (time.perf_counter() - t_start) * 1000.0
    repro = build_reproducibility_metadata(
        input_data=request.model_dump(),
        algorithm="adaptive_reasoning_orchestrator_ablation",
        algorithm_version="1.0.0",
        parameters={"disabled_operators": sorted(disabled_operators)},
        random_seed=request.seed,
        output_data={"operator_chain": [s.operator_name for s in steps], "final_status": final_status.value},
        verification_status=final_status,
        duration_ms=wall_ms,
        sandboxed=True,
    )
    return OrchestrateResponse(
        orchestration_id=f"orch_ablation_{int(t_start * 1000)}",
        problem_class=p_class,
        steps=steps,
        final_verification_status=final_status,
        summary=f"Ablated orchestration ({sorted(disabled_operators)}) finished with {final_status.value}.",
        suggested_next_operations=[SuggestedOperation(operator_name=s.operator_name, reason="step") for s in steps[:1]],
        reproducibility=repro,
    )


# ---------------------------------------------------------------------------
# Lean formalization synthesis (statement -> proof attempt)
# ---------------------------------------------------------------------------

_LEAN_IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_']*")
_LEAN_EXPR_RE = re.compile(r"[A-Za-z0-9_+\-*/^=<>!()\[\],.:' ]+")
# Keywords that would turn the proposition into commands/tactics rather than a
# term; a statement containing them is rejected instead of being formalized.
_LEAN_UNSAFE_IDENTIFIERS = frozenset(
    {
        "axiom",
        "attribute",
        "by",
        "class",
        "def",
        "do",
        "elab",
        "else",
        "end",
        "example",
        "from",
        "fun",
        "have",
        "if",
        "import",
        "inductive",
        "instance",
        "lemma",
        "let",
        "macro",
        "match",
        "namespace",
        "open",
        "section",
        "set_option",
        "show",
        "structure",
        "syntax",
        "then",
        "theorem",
        "variable",
        "where",
        "with",
    }
)
_LEAN_RESERVED_NAMES = frozenset(
    {
        "Nat",
        "Int",
        "Bool",
        "Prop",
        "Type",
        "Sort",
        "true",
        "false",
        "fun",
        "let",
        "if",
        "then",
        "else",
        "match",
        "with",
        "do",
        "by",
        "have",
        "show",
        "from",
        "where",
        "deriving",
        "instance",
        "class",
        "structure",
        "inductive",
        "def",
        "theorem",
        "lemma",
        "example",
        "axiom",
        "variable",
        "namespace",
        "open",
        "section",
        "end",
        "import",
        "set_option",
        "attribute",
        "macro",
        "syntax",
        "elab",
        "forall",
        "exists",
        "not",
        "and",
        "or",
    }
)

# A single deterministic attempt, elaborated once by Lean.  `first` backtracks
# across tactics, so a task gets exactly one verification call either way.
_LEAN_TACTIC_PORTFOLIO = """by
  first
   | omega
   | decide
   | simp [Nat.add_mul, Nat.mul_add, Nat.mul_comm, Nat.mul_assoc, Nat.mul_left_comm, Nat.add_comm, Nat.add_assoc, Nat.add_left_comm]
   | rfl"""


def _lean_proposition_from_expression(expression: str) -> str | None:
    """Translate a benchmark problem expression into a Lean proposition, or ``None``."""
    prop = expression.strip()
    prop = prop.replace("=>", "->").replace("→", "->").replace("↔", "<->").replace("**", "^")
    prop = prop.replace("≠", "!=").replace("≤", "<=").replace("≥", ">=")
    if not prop or "\n" in prop or "\r" in prop or "--" in prop or "/-" in prop:
        return None
    if _LEAN_EXPR_RE.fullmatch(prop) is None:
        return None
    depth = 0
    for ch in prop:
        if ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
            if depth < 0:
                return None
    if depth != 0:
        return None
    # Lean's pretty-printer drops redundant parentheses and spaces infix
    # operators; mirror both so the elaborated `#check` signature can be
    # compared textually against an independently derived statement.
    prop = _lean_minimal_parentheses(prop)
    prop = re.sub(r"\s*(<->|->|<=|>=|!=|==|=|\+|\*|/|\^|<|>|-)\s*", r" \1 ", prop)
    return re.sub(r"\s+", " ", prop).strip()


def _lean_minimal_parentheses(prop: str) -> str:
    """Reprint an infix proposition with only precedence-required parentheses."""
    py = prop.replace("^", "**").replace("->", " or ")
    py = re.sub(r"(?<![<>=!])=(?!=)", "==", py)
    try:
        rendered = ast.unparse(ast.parse(py, mode="eval"))
    except SyntaxError:
        return prop
    rendered = rendered.replace("**", "^").replace("==", "=")
    return re.sub(r"\bor\b", "->", rendered)


def _synthesize_lean_formalization(task: dict[str, Any]) -> tuple[str, str, str] | None:
    """Build ``(theorem_name, expected_statement, lean_source)`` from the problem statement.

    The dataset's ``lean_spec.lean_source`` is deliberately not consumed: the
    benchmark must measure whether the agent can formalize and prove the stated
    problem, not whether it can forward a finished proof.  When no faithful
    formalization can be derived, ``None`` is returned and the caller reports the
    task honestly as inconclusive.
    """
    problem = task.get("problem") or {}
    expression = problem.get("expression")
    if not isinstance(expression, str):
        return None
    prop = _lean_proposition_from_expression(expression)
    if prop is None:
        return None

    identifiers = set(_LEAN_IDENT_RE.findall(prop))
    if identifiers & _LEAN_UNSAFE_IDENTIFIERS:
        return None
    var_names = sorted(identifiers - _LEAN_RESERVED_NAMES)
    binders = f" ({' '.join(var_names)} : Nat)" if var_names else ""
    theorem_name = "mm_" + re.sub(r"[^A-Za-z0-9_]", "_", str(task.get("task_id", "task")))
    lean_source = (
        f"-- Synthesized from the benchmark problem statement: {expression}\n"
        f"theorem {theorem_name}{binders} : {prop} := {_LEAN_TACTIC_PORTFOLIO}\n"
    )
    expected_statement = f"({' '.join(var_names)} : Nat) : {prop}" if var_names else prop
    return theorem_name, expected_statement, lean_source


def run_mathmind_agent(
    task: dict[str, Any],
    *,
    session: Session,
    repo: KnowledgeRepository,
    config_id: str = "C",
    seed: int = 20261215,
    disabled_operators: set[str] | None = None,
    disable_lean: bool = False,
) -> AgentTaskOutcome:
    """Config (C) MathMind-augmented agent (or ablation) using real orchestrator + Lean 4."""
    t0 = time.perf_counter()
    disabled = set(disabled_operators or ())
    operators_used: list[str] = []
    retrieved_ids: list[str] = []
    candidate_expressions: list[str] = []
    counterexample: dict[str, Any] | None = None
    lean_verified = False
    predicted = VerificationStatus.INCONCLUSIVE.value
    summary = ""
    error_msg: str | None = None

    try:
        if task["category"] == "lean_theorem":
            # Step 1: Run structural/lemma preparation when expression is in safe sandbox syntax
            prob = task["problem"]
            expr_str = str(prob.get("expression", ""))
            if expr_str and "=>" not in expr_str and "->" not in expr_str:
                try:
                    orch_req = OrchestrateRequest(
                        problem=prob,
                        goal=task.get("goal"),
                        max_steps=2,
                        budget=ResourceBudget(max_wall_time_s=12.0),
                        seed=seed,
                    )
                    orch_res = (
                        _run_ablation_orchestration(
                            request=orch_req,
                            session=session,
                            repo=repo,
                            disabled_operators=disabled,
                        )
                        if disabled
                        else orchestrate_reasoning(
                            orch_req,
                            session=session,
                            repository=repo,
                            execution_mode="in_process",
                        )
                    )
                    operators_used.extend(s.operator_name for s in orch_res.steps)
                    retrieved_ids.extend(
                        str(h_id) for h_id in orch_res.reproducibility.output.get("knowledge_hit_ids", [])
                    )
                    for st in orch_res.steps:
                        for cand in st.output.candidates:
                            candidate_expressions.append(f"{cand.title}: {cand.expression}")
                    predicted = orch_res.final_verification_status.value
                    summary = orch_res.summary
                except Exception:
                    predicted = VerificationStatus.CANDIDATE.value
                    summary = "Prepared Lean 4 candidate."
            else:
                predicted = VerificationStatus.CANDIDATE.value
                summary = "Prepared Lean 4 implication candidate."

            # Step 2: Formalize the statement ourselves, then run the 4-stage audit.
            # The dataset's lean_spec.lean_source is intentionally never consumed.
            synthesized = None if disable_lean else _synthesize_lean_formalization(task)
            if synthesized is not None:
                theorem_name, expected_statement, lean_source = synthesized
                candidate_expressions.append(f"Lean4 synthesized candidate: {theorem_name}")
                art = verify_lean_code(
                    LeanVerifyRequest(
                        lean_source=lean_source,
                        theorem_name=theorem_name,
                        expected_statement=expected_statement,
                    ),
                    session=session,
                )
                if (
                    art.verified
                    and not art.has_sorry
                    and not art.unintended_axioms
                    and not art.forbidden_constructs
                    and art.statement_matched
                ):
                    lean_verified = True
                    predicted = VerificationStatus.VERIFIED.value
                    candidate_expressions.append(
                        f"Lean4 VERIFIED theorem {art.theorem_name} (axioms={art.axioms_used})"
                    )
                    summary = f"Lean 4 4-stage audit VERIFIED synthesized theorem {art.theorem_name}."
                else:
                    lean_verified = False
                    predicted = VerificationStatus.CANDIDATE.value
                    summary = (
                        "Lean 4 audit did not verify the synthesized formalization "
                        f"({art.stderr[:160] or 'no elaborated proof'}); kept as CANDIDATE."
                    )
            elif disable_lean:
                predicted = VerificationStatus.CANDIDATE.value
                summary = "Lean 4 disabled (C_no_lean); strictly kept as CANDIDATE per anti-conflation."
            else:
                predicted = VerificationStatus.CANDIDATE.value
                summary = (
                    "No faithful Lean formalization could be synthesized from the problem "
                    "statement; kept as CANDIDATE."
                )

        else:
            orch_req = OrchestrateRequest(
                problem=task["problem"],
                goal=task.get("goal"),
                max_steps=3,
                budget=ResourceBudget(max_wall_time_s=15.0),
                seed=seed,
            )
            orch_res = (
                _run_ablation_orchestration(
                    request=orch_req,
                    session=session,
                    repo=repo,
                    disabled_operators=disabled,
                )
                if disabled
                else orchestrate_reasoning(
                    orch_req,
                    session=session,
                    repository=repo,
                    execution_mode="in_process",
                )
            )
            operators_used = [s.operator_name for s in orch_res.steps]
            retrieved_ids = [
                str(h_id) for h_id in orch_res.reproducibility.output.get("knowledge_hit_ids", [])
            ]
            predicted = orch_res.final_verification_status.value
            summary = orch_res.summary
            for st in orch_res.steps:
                for cand in st.output.candidates:
                    candidate_expressions.append(f"{cand.title}: {cand.expression}")
                for ev in st.output.evidence:
                    if ev.counterexample and counterexample is None:
                        counterexample = dict(ev.counterexample)
    except Exception as exc:
        error_msg = f"{type(exc).__name__}: {exc}"
        predicted = VerificationStatus.ERROR.value
        summary = error_msg

    duration_ms = (time.perf_counter() - t0) * 1000.0
    solved, false_promo, fail_cat = _evaluate_outcome(
        task=task,
        predicted_status=predicted,
        lean_verified=lean_verified,
        candidate_expressions=candidate_expressions,
        summary=summary,
        operators_used=operators_used,
        error=error_msg,
    )
    return AgentTaskOutcome(
        config_id=config_id,
        task_id=task["task_id"],
        dataset=task["dataset"],
        category=task["category"],
        expected_status=task["expected_status"],
        predicted_status=predicted,
        solved=solved,
        lean_verified=lean_verified,
        false_promotion=false_promo,
        duration_ms=duration_ms,
        operators_used=operators_used,
        retrieved_seed_ids=retrieved_ids,
        candidate_expressions=candidate_expressions,
        counterexample=counterexample,
        summary=summary,
        failure_category=fail_cat,
        error=error_msg,
    )


ABLATION_SPECS: dict[str, dict[str, Any]] = {
    "C_no_module_b": {
        "description": "Config C with Module B (search_representations) disabled",
        "disabled_operators": {"search_representations"},
        "disable_lean": False,
    },
    "C_no_module_c": {
        "description": "Config C with Module C (discover_invariants) disabled",
        "disabled_operators": {"discover_invariants"},
        "disable_lean": False,
    },
    "C_no_module_d": {
        "description": "Config C with Module D (transfer_analogy) disabled",
        "disabled_operators": {"transfer_analogy"},
        "disable_lean": False,
    },
    "C_no_module_f": {
        "description": "Config C with Module F (attack_conjecture) disabled",
        "disabled_operators": {"attack_conjecture"},
        "disable_lean": False,
    },
    "C_no_module_g": {
        "description": "Config C with Module G (abstract_problem, refine_abstraction) disabled",
        "disabled_operators": {"abstract_problem", "refine_abstraction"},
        "disable_lean": False,
    },
    "C_no_lean": {
        "description": "Config C with Lean 4 formal verification disabled",
        "disabled_operators": set(),
        "disable_lean": True,
    },
}
