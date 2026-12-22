"""Adaptive Intelligent Reasoning Orchestrator (M4)."""

from __future__ import annotations

import hashlib
import json
import re
import time
import uuid
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Literal

from sqlalchemy.orm import Session

from mathmind.core.cancellation import CancellationToken
from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import BudgetExceededError, CancelledError
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.schemas import (
    KnowledgeSearchRequest,
    OperatorOutput,
    OrchestrateRequest,
    OrchestrateResponse,
    OrchestrationCheckpoint,
    OrchestrationStep,
    ScoreFactor,
    SuggestedOperation,
)
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.orchestrator.classifier import DOMAIN_COMPATIBILITY, classify_problem
from mathmind.orchestrator.learning import LearningLayer

# Domain values accepted by structure-level operators (Module A). Orchestrator
# domain hints such as "integers" or "invariant" describe the *problem*, not a
# parseable structure, so they must be normalized before being forwarded.
_STRUCTURE_DOMAINS: frozenset[str] = frozenset(
    {
        "auto",
        "expression",
        "equation",
        "sequence",
        "recurrence",
        "matrix",
        "graph",
        "set_relation",
        "combinatorics",
    }
)


@dataclass
class _AdaptiveContext:
    """Mutable working memory carried across orchestration steps."""

    problem: dict[str, Any]
    goal: str | None
    problem_class: str
    expression: str | None = None
    conjecture: str | None = None
    target_statement: str | None = None
    restricted_conjecture: str | None = None
    domain_hint: str = "auto"
    assumptions: list[str] = field(default_factory=list)
    sequence: list[Any] = field(default_factory=list)
    matrix: list[list[Any]] | None = None
    edges: list[Any] | None = None
    transitions: dict[str, str] = field(default_factory=dict)
    initial_state: dict[str, Any] = field(default_factory=dict)
    current_abstraction: str | None = None
    latest_counterexample: dict[str, Any] | None = None
    discovered_invariant: str | None = None
    closed_form: str | None = None
    refuted: bool = False
    knowledge_hits: list[dict[str, Any]] = field(default_factory=list)
    executed_signatures: set[tuple[str, str]] = field(default_factory=set)
    executed_operators: list[str] = field(default_factory=list)
    boosts: dict[str, float] = field(default_factory=dict)


def _init_context(
    problem: dict[str, Any],
    goal: str | None,
    problem_class: str,
    knowledge_hits: list[dict[str, Any]],
) -> _AdaptiveContext:
    expr = problem.get("expression")
    conj = problem.get("conjecture")
    stmt = problem.get("target_statement")
    raw_asms = problem.get("assumptions")
    asms = [str(a) for a in raw_asms] if isinstance(raw_asms, list) else []

    seq = list(problem["sequence"]) if isinstance(problem.get("sequence"), list) else []
    matrix = problem.get("matrix") if isinstance(problem.get("matrix"), list) else None
    edges = problem.get("edges") if isinstance(problem.get("edges"), list) else None
    transitions = dict(problem["transitions"]) if isinstance(problem.get("transitions"), dict) else {}
    initial_state = dict(problem["initial_state"]) if isinstance(problem.get("initial_state"), dict) else {}

    ctx = _AdaptiveContext(
        problem=dict(problem),
        goal=goal,
        problem_class=problem_class,
        expression=str(expr).strip() if isinstance(expr, str) and expr.strip() else None,
        conjecture=str(conj).strip() if isinstance(conj, str) and conj.strip() else None,
        target_statement=str(stmt).strip() if isinstance(stmt, str) and stmt.strip() else None,
        domain_hint=str(problem.get("domain", "auto")),
        assumptions=asms,
        sequence=seq,
        matrix=matrix,
        edges=edges,
        transitions=transitions,
        initial_state=initial_state,
        current_abstraction=(
            str(problem["current_abstraction"])
            if isinstance(problem.get("current_abstraction"), str)
            else None
        ),
        knowledge_hits=knowledge_hits,
    )

    # Set sensible initial boosts from problem structure
    if problem_class == "cross_domain":
        ctx.boosts["transfer_analogy"] = 0.45
    elif problem_class == "conjecture_verification":
        ctx.boosts["attack_conjecture"] = 0.40
        ctx.boosts["analyze_structure"] = 0.25
    elif problem_class == "dynamical_invariant":
        ctx.boosts["discover_invariants"] = 0.45
    elif problem_class == "recurrence_sequence":
        ctx.boosts["find_recursive_structure"] = 0.40
        ctx.boosts["analyze_structure"] = 0.25
    elif problem_class == "graph_matrix":
        ctx.boosts["analyze_structure"] = 0.35
        ctx.boosts["discover_invariants"] = 0.30
    elif problem_class == "polynomial_algebra":
        if any(k in problem for k in ("modulus", "table", "operation_table")):
            ctx.boosts["abstract_problem"] = 0.45
        else:
            ctx.boosts["analyze_structure"] = 0.35
            ctx.boosts["search_representations"] = 0.25
    else:
        ctx.boosts["analyze_structure"] = 0.35

    return ctx


def _checkpoint_fingerprint(problem: dict[str, Any], goal: str | None, seed: int | None) -> str:
    """SHA-256 over canonical sorted-key JSON of (problem, goal, seed).

    Mirrors the Rust ``checkpoint_problem_fingerprint`` so checkpoints
    are portable between implementations for JSON-native problems.
    """
    canonical = json.dumps(
        {"goal": goal, "problem": problem, "seed": seed},
        sort_keys=True,
        separators=(",", ":"),
        default=str,
    )
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def _make_checkpoint(
    req: OrchestrateRequest,
    steps: list[OrchestrationStep],
    ctx: _AdaptiveContext,
    budget_exhausted: bool,
) -> OrchestrationCheckpoint:
    iterations_used = sum(
        max(1, step.output.computational_cost.iterations) for step in steps
    )
    output_bytes_used = sum(
        len(json.dumps(step.output.model_dump(), default=str).encode("utf-8"))
        for step in steps
    )
    return OrchestrationCheckpoint(
        version=1,
        problem_fingerprint=_checkpoint_fingerprint(req.problem, req.goal, req.seed),
        steps=list(steps),
        executed_signatures=sorted(ctx.executed_signatures),
        iterations_used=iterations_used,
        output_bytes_used=output_bytes_used,
        budget_exhausted=budget_exhausted,
    )


def _is_abstractable_problem(problem: dict[str, Any]) -> bool:
    return any(
        k in problem
        for k in (
            "modulus",
            "table",
            "operation_table",
            "op",
            "distance_matrix",
            "distances",
            "open_sets",
            "topology",
            "pairs",
            "relation",
            "edges",
            "adjacency",
            "matrices",
            "vectors",
        )
    )


def _build_operator_input(op_name: str, ctx: _AdaptiveContext) -> dict[str, Any] | None:
    """Dynamically construct valid, context-adapted input payload for ``op_name``."""
    p = ctx.problem
    primary_expr = ctx.conjecture or ctx.expression or ctx.target_statement

    if op_name == "analyze_structure":
        payload_keys = ("matrix", "edges", "adjacency", "adjacency_matrix", "sequence", "coefficients", "elements", "pairs", "initial_conditions", "directed")
        payload = {k: p[k] for k in payload_keys if k in p}
        if not primary_expr and not payload:
            return None
        dom = ctx.domain_hint if ctx.domain_hint in _STRUCTURE_DOMAINS else "auto"
        out: dict[str, Any] = {"domain": dom, "payload": payload}
        if primary_expr:
            out["expression"] = primary_expr
        if isinstance(p.get("compare_with"), str):
            out["compare_with"] = p["compare_with"]
        return out

    if op_name == "search_representations":
        payload_keys = ("matrix", "edges", "adjacency", "adjacency_matrix", "sequence", "coefficients", "initial_conditions", "directed")
        payload = {k: p[k] for k in payload_keys if k in p}
        if not primary_expr and not payload:
            return None
        dom = ctx.domain_hint if ctx.domain_hint in _STRUCTURE_DOMAINS else "auto"
        out = {"domain": dom, "payload": payload, "max_depth": 2}
        if primary_expr:
            out["expression"] = primary_expr
        return out

    if op_name == "discover_invariants":
        if ctx.transitions:
            return {
                "system_type": "recurrence" if ctx.problem_class == "recurrence_sequence" else "transition",
                "transitions": ctx.transitions,
                "initial_state": ctx.initial_state,
                "max_degree": int(p.get("max_degree", 2)),
            }
        if ctx.matrix is not None:
            return {"system_type": "matrix", "matrix": ctx.matrix}
        if ctx.edges is not None:
            return {"system_type": "graph", "edges": [list(e[:2]) for e in ctx.edges]}
        if primary_expr:
            sys_t = "recurrence" if ctx.problem_class == "recurrence_sequence" else "algebraic"
            return {"system_type": sys_t, "expression": primary_expr, "initial_state": ctx.initial_state}
        return None

    if op_name == "transfer_analogy":
        if "source" in p and "target" in p:
            res: dict[str, Any] = {"source": p["source"], "target": p["target"]}
            if isinstance(p.get("source_claim"), str):
                res["source_claim"] = p["source_claim"]
            elif ctx.goal:
                res["source_claim"] = ctx.goal
            return res
        return None

    if op_name == "find_recursive_structure":
        if not ctx.sequence and ctx.matrix is None and not (primary_expr and ctx.problem_class == "recurrence_sequence"):
            return None
        res = {"max_order": int(p.get("max_order", 6))}
        if ctx.sequence:
            res["sequence"] = ctx.sequence
        if primary_expr:
            res["expression"] = primary_expr
        if ctx.matrix is not None:
            res["matrix"] = ctx.matrix
        return res

    if op_name == "attack_conjecture":
        target_conj = ctx.restricted_conjecture or ctx.conjecture or ctx.discovered_invariant or ctx.target_statement or ctx.expression
        if not target_conj:
            return None
        if any(bad in target_conj for bad in ("const", "Invariant under", "||", "spec(", "deg_seq", "is_bipartite")):
            return None
        # Only attack expressions that are relations/equations/inequalities or explicit conjectures
        if not any(op in target_conj for op in ("=", "<", ">", "=>", "->", "prime(", "even(", "odd(")):
            if ctx.edges is None and ctx.matrix is None:
                return None
        allowed_attack_domains = {"integers", "naturals", "reals", "algebra", "graph", "matrix"}
        if ctx.domain_hint in allowed_attack_domains:
            atk_dom = ctx.domain_hint
        elif ctx.edges is not None:
            atk_dom = "graph"
        elif ctx.matrix is not None:
            atk_dom = "matrix"
        elif ctx.problem_class == "polynomial_algebra":
            atk_dom = "algebra"
        else:
            atk_dom = "integers"
        return {
            "conjecture": target_conj,
            "domain": atk_dom,
            "variables": list(p.get("variables", [])) if isinstance(p.get("variables"), list) else [],
            "assumptions": ctx.assumptions,
            "search_bound": int(p.get("search_bound", 15)),
            "trials": int(p.get("trials", 120)),
        }

    if op_name == "abstract_problem":
        if not _is_abstractable_problem(p):
            return None
        targets = list(p.get("target_structures", [])) if isinstance(p.get("target_structures"), list) else []
        if ctx.current_abstraction and ctx.current_abstraction not in targets:
            targets.append(ctx.current_abstraction)
        return {"problem": p, "target_structures": targets}

    if op_name == "refine_abstraction":
        if not _is_abstractable_problem(p) or not ctx.current_abstraction:
            return None
        req_props = list(p.get("required_properties", [])) if isinstance(p.get("required_properties"), list) else []
        if not req_props and ctx.latest_counterexample is None:
            req_props = ["commutativity", "invertibility"]
        return {
            "problem": p,
            "current_abstraction": ctx.current_abstraction,
            "counterexample": ctx.latest_counterexample,
            "required_properties": req_props,
        }

    if op_name == "experiment":
        exp_expr = ctx.closed_form or ctx.restricted_conjecture or primary_expr
        if not exp_expr:
            return None
        # ExperimentInput expects algebraic expression/equation (not '=>' implications)
        if "=>" in exp_expr or "->" in exp_expr:
            if "=>" in exp_expr:
                exp_expr = exp_expr.split("=>", 1)[1].strip()
            elif "->" in exp_expr:
                exp_expr = exp_expr.split("->", 1)[1].strip()
        exp_type = str(p.get("experiment_type", "symbolic_sweep"))
        if exp_type not in ("symbolic_sweep", "numerical_eval", "monte_carlo", "bounded_exhaustive", "asymptotic_scaling"):
            exp_type = "symbolic_sweep"
        return {
            "experiment_type": exp_type,
            "expression": exp_expr,
            "parameters": dict(p.get("parameters", {})) if isinstance(p.get("parameters"), dict) else {},
            "predicate": p.get("predicate"),
            "trials": min(int(p.get("trials", 50)), 200),
        }

    if op_name == "generate_intermediate_lemmas":
        stmt = ctx.restricted_conjecture or ctx.target_statement or ctx.conjecture or ctx.discovered_invariant or ctx.expression
        if not stmt:
            return None
        return {
            "target_statement": stmt,
            "domain": ctx.domain_hint if ctx.domain_hint != "auto" else "algebra",
            "assumptions": ctx.assumptions,
            "max_lemmas": int(p.get("max_lemmas", 6)),
        }

    return None


def _update_context_from_output(
    op_name: str,
    out: OperatorOutput,
    ctx: _AdaptiveContext,
) -> None:
    """Adapt orchestrator working memory and downstream operator priorities from step output."""
    ctx.executed_operators.append(op_name)
    # Decay existing boosts slightly so newer signals dominate
    ctx.boosts = {k: round(v * 0.4, 4) for k, v in ctx.boosts.items()}

    if op_name == "analyze_structure":
        resolved_dom = str(out.reproducibility.output.get("domain", ""))
        if resolved_dom in ("equation", "combinatorics"):
            ctx.boosts["attack_conjecture"] = ctx.boosts.get("attack_conjecture", 0.0) + 0.40
            ctx.boosts["search_representations"] = ctx.boosts.get("search_representations", 0.0) + 0.30
        elif resolved_dom in ("sequence", "recurrence"):
            ctx.boosts["find_recursive_structure"] = ctx.boosts.get("find_recursive_structure", 0.0) + 0.45
            ctx.boosts["search_representations"] = ctx.boosts.get("search_representations", 0.0) + 0.25
        elif resolved_dom in ("matrix", "graph"):
            ctx.boosts["discover_invariants"] = ctx.boosts.get("discover_invariants", 0.0) + 0.40
            ctx.boosts["search_representations"] = ctx.boosts.get("search_representations", 0.0) + 0.25
        elif resolved_dom == "set_relation":
            ctx.boosts["abstract_problem"] = ctx.boosts.get("abstract_problem", 0.0) + 0.45
        else:
            ctx.boosts["search_representations"] = ctx.boosts.get("search_representations", 0.0) + 0.40
            ctx.boosts["generate_intermediate_lemmas"] = ctx.boosts.get("generate_intermediate_lemmas", 0.0) + 0.25

    elif op_name == "search_representations":
        if out.candidates:
            ctx.boosts["generate_intermediate_lemmas"] = ctx.boosts.get("generate_intermediate_lemmas", 0.0) + 0.36
            ctx.boosts["discover_invariants"] = ctx.boosts.get("discover_invariants", 0.0) + 0.28
            ctx.boosts["attack_conjecture"] = ctx.boosts.get("attack_conjecture", 0.0) + 0.25

    elif op_name == "discover_invariants":
        if out.candidates:
            top_cand = out.candidates[0]
            lean_stmt = top_cand.formalizable_lean or ""
            stripped_lean = re.sub(
                r"^theorem\s+\S+(?:\s*\([^)]*\))*\s*:\s*",
                "",
                lean_stmt.strip(),
            )
            if (
                stripped_lean
                and stripped_lean != lean_stmt.strip()
                and "Matrix" not in stripped_lean
                and "trace" not in stripped_lean
                and "%" not in stripped_lean
            ):
                ctx.discovered_invariant = stripped_lean
            else:
                ctx.discovered_invariant = top_cand.expression
            # Pass domain="invariant" hint when generating intermediate lemmas for invariants
            if ctx.domain_hint == "auto":
                ctx.domain_hint = "invariant"
            ctx.boosts["generate_intermediate_lemmas"] = ctx.boosts.get("generate_intermediate_lemmas", 0.0) + 0.42
            ctx.boosts["attack_conjecture"] = ctx.boosts.get("attack_conjecture", 0.0) + 0.30
        else:
            ctx.boosts["experiment"] = ctx.boosts.get("experiment", 0.0) + 0.35

    elif op_name == "find_recursive_structure":
        lin_rec = out.reproducibility.output.get("linear_recurrence")
        if isinstance(lin_rec, dict) and lin_rec.get("closed_form"):
            ctx.closed_form = str(lin_rec["closed_form"])
        if out.verification_status == VerificationStatus.REFUTED:
            ctx.refuted = True
            ctx.boosts["experiment"] = ctx.boosts.get("experiment", 0.0) + 0.30
        elif out.candidates:
            ctx.boosts["search_representations"] = ctx.boosts.get("search_representations", 0.0) + 0.35
            ctx.boosts["experiment"] = ctx.boosts.get("experiment", 0.0) + 0.32
            ctx.boosts["generate_intermediate_lemmas"] = ctx.boosts.get("generate_intermediate_lemmas", 0.0) + 0.28

    elif op_name == "attack_conjecture":
        if out.verification_status == VerificationStatus.REFUTED:
            ctx.refuted = True
            min_ce = out.reproducibility.output.get("minimal_counterexample")
            if isinstance(min_ce, dict):
                ctx.latest_counterexample = min_ce.get("assignment", min_ce)
            else:
                for ev in out.evidence:
                    if ev.counterexample:
                        ctx.latest_counterexample = ev.counterexample
                        break
            sugs = out.reproducibility.output.get("suggested_restrictions")
            if isinstance(sugs, list) and sugs:
                first_sug = sugs[0]
                if isinstance(first_sug, dict) and first_sug.get("restricted_conjecture"):
                    ctx.restricted_conjecture = str(first_sug["restricted_conjecture"])
                    if first_sug.get("condition"):
                        ctx.assumptions = list(dict.fromkeys(ctx.assumptions + [str(first_sug["condition"])]))
            # Pivot away from attack_conjecture instead of blindly repeating
            ctx.boosts["attack_conjecture"] = -0.80
            if _is_abstractable_problem(ctx.problem) and ctx.current_abstraction:
                ctx.boosts["refine_abstraction"] = ctx.boosts.get("refine_abstraction", 0.0) + 0.55
            else:
                ctx.boosts["experiment"] = ctx.boosts.get("experiment", 0.0) + 0.45
                ctx.boosts["generate_intermediate_lemmas"] = ctx.boosts.get("generate_intermediate_lemmas", 0.0) + 0.35
        else:
            ctx.boosts["generate_intermediate_lemmas"] = ctx.boosts.get("generate_intermediate_lemmas", 0.0) + 0.45

    elif op_name == "abstract_problem":
        chosen = out.reproducibility.output.get("chosen_abstraction")
        if isinstance(chosen, str) and chosen:
            ctx.current_abstraction = chosen
        ctx.boosts["refine_abstraction"] = ctx.boosts.get("refine_abstraction", 0.0) + 0.42
        if out.verification_status == VerificationStatus.REFUTED:
            ctx.refuted = True

    elif op_name == "refine_abstraction":
        refined = out.reproducibility.output.get("refined_abstraction")
        if isinstance(refined, str) and refined:
            ctx.current_abstraction = refined
        ctx.boosts["abstract_problem"] = ctx.boosts.get("abstract_problem", 0.0) + 0.30
        if ctx.expression or ctx.conjecture:
            ctx.boosts["generate_intermediate_lemmas"] = ctx.boosts.get("generate_intermediate_lemmas", 0.0) + 0.32

    elif op_name == "transfer_analogy":
        if out.verification_status == VerificationStatus.REFUTED:
            ctx.refuted = True
            ctx.boosts["discover_invariants"] = ctx.boosts.get("discover_invariants", 0.0) + 0.35
        else:
            ctx.boosts["discover_invariants"] = ctx.boosts.get("discover_invariants", 0.0) + 0.35
            ctx.boosts["attack_conjecture"] = ctx.boosts.get("attack_conjecture", 0.0) + 0.25

    elif op_name == "experiment":
        if ctx.discovered_invariant is None and out.candidates:
            ctx.boosts["generate_intermediate_lemmas"] = ctx.boosts.get("generate_intermediate_lemmas", 0.0) + 0.32
        if not ctx.refuted:
            ctx.boosts["attack_conjecture"] = ctx.boosts.get("attack_conjecture", 0.0) + 0.28


class AdaptiveOrchestrator:
    """Adaptive multi-step reasoning orchestrator integrating LearningLayer and Knowledge Memory."""

    def __init__(
        self,
        *,
        session: Session | None = None,
        repository: KnowledgeRepository | None = None,
        learning_layer: LearningLayer | None = None,
        execution_mode: Literal["subprocess", "in_process"] | None = None,
        lean_workspace: str | Path | None = None,
        verify_with_lean: bool = False,
        lean_timeout_s: float = 30.0,
        checkpoint_sink: Any | None = None,
        strategy: Literal["ucb1", "thompson"] | None = None,
        strategy_seed: int = 0,
    ) -> None:
        self.session = session or (repository.session if repository is not None else None)
        self.repository = repository or (KnowledgeRepository(self.session) if self.session is not None else None)
        if learning_layer is not None:
            self.learning_layer = learning_layer
        elif strategy is not None:
            self.learning_layer = LearningLayer(
                self.session, strategy=strategy, seed=strategy_seed
            )
        else:
            self.learning_layer = LearningLayer(self.session)
        self.execution_mode = execution_mode
        # Opt-in Lean promotion stage (parity with the Rust
        # ``verify_operator_result`` path). Off by default: existing
        # behaviour and epistemic labelling are unchanged.
        self.lean_workspace = lean_workspace
        self.verify_with_lean = verify_with_lean
        self.lean_timeout_s = lean_timeout_s
        # Optional callable invoked with an OrchestrationCheckpoint
        # after every completed step (persist it to resume later).
        self.checkpoint_sink = checkpoint_sink

    def _query_knowledge_memory(self, problem: dict[str, Any], goal: str | None) -> list[dict[str, Any]]:
        if self.repository is None:
            return []
        query_parts = [
            str(problem.get(k))
            for k in ("conjecture", "expression", "target_statement", "title")
            if isinstance(problem.get(k), str) and problem.get(k)
        ]
        if goal:
            query_parts.append(goal)
        query_str = " ".join(query_parts).strip()
        if not query_str:
            return []
        try:
            resp = self.repository.search_knowledge(
                KnowledgeSearchRequest(query=query_str, limit=5)
            )
            return [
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
        except Exception:
            return []

    def orchestrate(
        self,
        request: OrchestrateRequest | dict[str, Any],
        *,
        cancellation_token: CancellationToken | None = None,
    ) -> OrchestrateResponse:
        """Execute adaptive multi-step reasoning loop up to ``request.max_steps``."""
        req = (
            request
            if isinstance(request, OrchestrateRequest)
            else OrchestrateRequest.model_validate(request)
        )
        t_start = time.perf_counter()

        if cancellation_token is not None:
            cancellation_token.raise_if_cancelled()

        classification = classify_problem(req.problem, goal=req.goal)
        p_class = classification.problem_class
        knowledge_hits = self._query_knowledge_memory(req.problem, req.goal)
        ctx = _init_context(req.problem, req.goal, p_class, knowledge_hits)

        compat_map = DOMAIN_COMPATIBILITY.get(p_class, DOMAIN_COMPATIBILITY["general"])
        candidate_ops = [op for op in compat_map.keys() if op != "rank_reasoning_paths"]

        steps: list[OrchestrationStep] = []
        budget_exhausted = False

        # Resume seeding from a prior partial run's checkpoint.
        start_step = 0
        if req.checkpoint is not None:
            checkpoint = req.checkpoint
            if checkpoint.version != 1:
                raise ValueError(
                    f"unsupported checkpoint version {checkpoint.version} (expected 1)"
                )
            expected_fp = _checkpoint_fingerprint(req.problem, req.goal, req.seed)
            if checkpoint.problem_fingerprint != expected_fp:
                raise ValueError(
                    "checkpoint problem fingerprint does not match this request "
                    "(problem/goal/seed); refusing to mix reasoning traces"
                )
            if len(checkpoint.steps) > req.max_steps:
                raise ValueError(
                    f"checkpoint holds {len(checkpoint.steps)} completed steps but "
                    f"max_steps is {req.max_steps}; raise max_steps to resume"
                )
            for prior_step in checkpoint.steps:
                _update_context_from_output(
                    prior_step.operator_name, prior_step.output, ctx
                )
            ctx.executed_signatures.update(
                (str(op), str(sig)) for op, sig in checkpoint.executed_signatures
            )
            steps = list(checkpoint.steps)
            start_step = len(steps)

        for step_idx in range(start_step, req.max_steps):
            if cancellation_token is not None:
                cancellation_token.raise_if_cancelled()

            elapsed_s = time.perf_counter() - t_start
            rem_wall_s = req.budget.max_wall_time_s - elapsed_s
            if rem_wall_s <= 0.05:
                if not steps:
                    raise BudgetExceededError(
                        f"Orchestration exceeded wall-time budget ({req.budget.max_wall_time_s}s)",
                        budget_kind="wall_time",
                        limit=req.budget.max_wall_time_s,
                    )
                budget_exhausted = True
                break

            step_budget = req.budget.model_copy(update={"max_wall_time_s": max(0.05, rem_wall_s)})

            # Score every viable unexecuted (operator, input) candidate via LearningLayer
            telemetry = self.learning_layer.get_telemetry(problem_class=p_class, session=self.session)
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
                # Gentle penalty if operator already ran (with different args) so diversity is preferred
                repeat_pen = -0.35 if op_name in ctx.executed_operators else 0.0
                eff_domain_fit = round(max(0.0, base_fit + boost + repeat_pen), 6)

                total_score, factors = self.learning_layer.score_operator(
                    p_class,
                    op_name,
                    eff_domain_fit,
                    telemetry=telemetry,
                    session=self.session,
                )
                if boost != 0.0 or repeat_pen != 0.0:
                    factors = list(factors) + [
                        ScoreFactor(
                            factor="adaptive_context_shift",
                            value=round(boost + repeat_pen, 6),
                            weight=1.0,
                            explanation=f"Adaptive state adjustment after prior steps {ctx.executed_operators}.",
                        )
                    ]
                scored_choices.append((total_score, op_name, op_input, factors))

            if not scored_choices:
                break

            scored_choices.sort(key=lambda item: (-item[0], item[1]))
            best_score, chosen_op, chosen_input, rationale = scored_choices[0]
            sig_str = json.dumps(chosen_input, sort_keys=True, default=str)
            ctx.executed_signatures.add((chosen_op, sig_str))

            from mathmind.operators.registry import invoke_operator

            try:
                op_output = invoke_operator(
                    chosen_op,
                    chosen_input,
                    budget=step_budget,
                    cancellation_token=cancellation_token,
                    execution_mode=self.execution_mode,
                    seed=req.seed,
                    session=self.session,
                    repository=self.repository,
                    problem_class=p_class,
                )
            except CancelledError:
                raise
            except BudgetExceededError:
                if not steps:
                    raise
                budget_exhausted = True
                break

            steps.append(
                OrchestrationStep(
                    step_index=step_idx,
                    operator_name=chosen_op,
                    rationale_breakdown=rationale,
                    output=op_output,
                )
            )
            _update_context_from_output(chosen_op, op_output, ctx)

            if self.checkpoint_sink is not None:
                self.checkpoint_sink(
                    _make_checkpoint(req, steps, ctx, budget_exhausted)
                )

        # Optional Lean promotion stage: verify formalizable candidates
        # (completing bare skeletons with bounded proof attempts). Only a
        # full passing kernel artifact promotes a candidate to VERIFIED.
        if self.verify_with_lean:
            from mathmind.verification.proof_attempts import (
                verify_candidates_with_proof_attempts,
            )

            verified_steps: list[OrchestrationStep] = []
            for step in steps:
                new_candidates, artifacts, new_limitations, new_evidence = (
                    verify_candidates_with_proof_attempts(
                        list(step.output.candidates),
                        timeout_s=self.lean_timeout_s,
                        lean_workspace=self.lean_workspace,
                        cancellation_token=cancellation_token,
                    )
                )
                extra_limitations = list(new_limitations)
                if self.repository is not None:
                    for artifact in artifacts:
                        try:
                            self.repository.save_verification_artifact(artifact)
                        except Exception as exc:  # persistence must not fail the run
                            extra_limitations.append(
                                f"Verification artifact {artifact.id} could not be "
                                f"persisted: {exc}"
                            )
                cand_statuses = [c.verification_status for c in new_candidates]
                if VerificationStatus.REFUTED in cand_statuses:
                    step_status = VerificationStatus.REFUTED
                elif VerificationStatus.VERIFIED in cand_statuses:
                    step_status = VerificationStatus.VERIFIED
                elif VerificationStatus.CANDIDATE in cand_statuses:
                    step_status = VerificationStatus.CANDIDATE
                elif VerificationStatus.EXPERIMENTAL in cand_statuses:
                    step_status = VerificationStatus.EXPERIMENTAL
                else:
                    step_status = step.output.verification_status
                new_output = step.output.model_copy(
                    update={
                        "candidates": new_candidates,
                        "verification_status": step_status,
                        "known_limitations": [
                            *step.output.known_limitations,
                            *extra_limitations,
                        ],
                        "evidence": [*step.output.evidence, *new_evidence],
                    }
                )
                new_repro = new_output.reproducibility.model_copy(
                    update={"verification_status": step_status}
                )
                new_output = new_output.model_copy(update={"reproducibility": new_repro})
                verified_steps.append(
                    step.model_copy(update={"output": new_output})
                )
            steps = verified_steps

        # Compute final epistemic status (never VERIFIED unless Lean-verified step returned VERIFIED)
        statuses = [s.output.verification_status for s in steps]
        if VerificationStatus.REFUTED in statuses:
            final_status = VerificationStatus.REFUTED
        elif VerificationStatus.VERIFIED in statuses:
            final_status = VerificationStatus.VERIFIED
        elif VerificationStatus.CANDIDATE in statuses:
            final_status = VerificationStatus.CANDIDATE
        elif VerificationStatus.EXPERIMENTAL in statuses:
            final_status = VerificationStatus.EXPERIMENTAL
        elif statuses:
            final_status = VerificationStatus.INCONCLUSIVE
        else:
            final_status = VerificationStatus.INCONCLUSIVE

        # Collect deduplicated next suggested operations
        suggested_next: list[SuggestedOperation] = []
        seen_sug: set[str] = set()
        for st in reversed(steps):
            for sug in st.output.suggested_next_operations:
                if sug.operator_name not in seen_sug:
                    seen_sug.add(sug.operator_name)
                    suggested_next.append(sug)

        wall_ms = (time.perf_counter() - t_start) * 1000.0
        op_chain = " -> ".join(s.operator_name for s in steps) if steps else "none"
        summary = (
            f"Classified problem as '{p_class}' (knowledge hits={len(knowledge_hits)}). "
            f"Executed {len(steps)} adaptive step(s) [{op_chain}] with final status {final_status.value}."
        )
        if budget_exhausted:
            summary += " Stopped early due to cumulative wall-time budget."
        if start_step > 0:
            summary += (
                f" Resumed from a checkpoint with {start_step} prior step(s); "
                "completed operator calls were not re-executed."
            )

        repro = build_reproducibility_metadata(
            input_data=req.model_dump(exclude={"checkpoint": {"steps"}}),
            algorithm="adaptive_reasoning_orchestrator",
            algorithm_version="1.0.0",
            parameters={
                "problem_class": p_class,
                "max_steps": req.max_steps,
                "knowledge_hits": len(knowledge_hits),
            },
            random_seed=req.seed,
            output_data={
                "step_count": len(steps),
                "operator_chain": [s.operator_name for s in steps],
                "final_status": final_status.value,
                "knowledge_hit_ids": [h["id"] for h in knowledge_hits],
            },
            verification_status=final_status,
            duration_ms=wall_ms,
            sandboxed=True,
        )

        return OrchestrateResponse(
            orchestration_id=f"orch_{uuid.uuid4().hex[:16]}",
            problem_class=p_class,
            steps=steps,
            final_verification_status=final_status,
            summary=summary,
            suggested_next_operations=suggested_next[:5],
            reproducibility=repro,
            checkpoint=(
                _make_checkpoint(req, steps, ctx, budget_exhausted) if steps else None
            ),
        )


def orchestrate_reasoning(
    request: OrchestrateRequest | dict[str, Any],
    *,
    session: Session | None = None,
    repository: KnowledgeRepository | None = None,
    learning_layer: LearningLayer | None = None,
    cancellation_token: CancellationToken | None = None,
    execution_mode: Literal["subprocess", "in_process"] | None = None,
    lean_workspace: str | Path | None = None,
    verify_with_lean: bool = False,
    lean_timeout_s: float = 30.0,
    checkpoint_sink: Any | None = None,
    strategy: Literal["ucb1", "thompson"] | None = None,
    strategy_seed: int = 0,
) -> OrchestrateResponse:
    """Functional entrypoint for adaptive multi-step reasoning orchestration."""
    orch = AdaptiveOrchestrator(
        session=session,
        repository=repository,
        learning_layer=learning_layer,
        execution_mode=execution_mode,
        lean_workspace=lean_workspace,
        verify_with_lean=verify_with_lean,
        lean_timeout_s=lean_timeout_s,
        checkpoint_sink=checkpoint_sink,
        strategy=strategy,
        strategy_seed=strategy_seed,
    )
    return orch.orchestrate(request, cancellation_token=cancellation_token)
