"""Operator 11: Deterministic non-LLM Reasoning Path Ranker."""

from __future__ import annotations

import hashlib
import math
import time
import uuid
from typing import Any

from mathmind.core.cancellation import CancellationToken
from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import MathMindError, UnsupportedNotationError
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.schemas import (
    OPERATOR_INPUT_SCHEMAS,
    CandidateResult,
    ComputationalCost,
    EvidenceItem,
    OperatorOutput,
    RankReasoningPathsInput,
    ResourceBudget,
    SuggestedOperation,
)
from mathmind.core.worker_runner import run_with_budget
from mathmind.orchestrator.classifier import DOMAIN_COMPATIBILITY, classify_problem
from mathmind.orchestrator.learning import LearningLayer

# Producer -> consumer synergy weights in [0.0, 0.35]
PRODUCER_CONSUMER_SYNERGY: dict[tuple[str, str], float] = {
    ("analyze_structure", "search_representations"): 0.28,
    ("analyze_structure", "attack_conjecture"): 0.26,
    ("analyze_structure", "find_recursive_structure"): 0.28,
    ("analyze_structure", "discover_invariants"): 0.25,
    ("analyze_structure", "abstract_problem"): 0.24,
    ("analyze_structure", "generate_intermediate_lemmas"): 0.22,
    ("search_representations", "discover_invariants"): 0.26,
    ("search_representations", "attack_conjecture"): 0.24,
    ("search_representations", "generate_intermediate_lemmas"): 0.27,
    ("discover_invariants", "attack_conjecture"): 0.30,
    ("discover_invariants", "generate_intermediate_lemmas"): 0.28,
    ("discover_invariants", "experiment"): 0.20,
    ("find_recursive_structure", "search_representations"): 0.26,
    ("find_recursive_structure", "attack_conjecture"): 0.24,
    ("find_recursive_structure", "experiment"): 0.22,
    ("abstract_problem", "attack_conjecture"): 0.25,
    ("abstract_problem", "refine_abstraction"): 0.30,
    ("abstract_problem", "transfer_analogy"): 0.24,
    ("attack_conjecture", "refine_abstraction"): 0.32,
    ("attack_conjecture", "experiment"): 0.24,
    ("attack_conjecture", "generate_intermediate_lemmas"): 0.26,
    ("transfer_analogy", "discover_invariants"): 0.25,
    ("transfer_analogy", "attack_conjecture"): 0.26,
    ("experiment", "discover_invariants"): 0.24,
    ("experiment", "attack_conjecture"): 0.25,
    ("experiment", "generate_intermediate_lemmas"): 0.22,
    ("generate_intermediate_lemmas", "attack_conjecture"): 0.28,
}

# Intrinsic normalized baseline cost per operator in [0.0, 1.0]
BASE_OPERATOR_COST: dict[str, float] = {
    "analyze_structure": 0.12,
    "search_representations": 0.22,
    "discover_invariants": 0.28,
    "transfer_analogy": 0.26,
    "find_recursive_structure": 0.24,
    "attack_conjecture": 0.32,
    "abstract_problem": 0.20,
    "refine_abstraction": 0.22,
    "experiment": 0.35,
    "generate_intermediate_lemmas": 0.30,
    "rank_reasoning_paths": 0.10,
}

_DEFAULT_PATHS_BY_CLASS: dict[str, list[list[str]]] = {
    "polynomial_algebra": [
        ["analyze_structure", "search_representations", "generate_intermediate_lemmas"],
        ["analyze_structure", "attack_conjecture", "generate_intermediate_lemmas"],
        ["search_representations", "generate_intermediate_lemmas"],
        ["analyze_structure", "abstract_problem", "refine_abstraction"],
        ["analyze_structure", "experiment"],
    ],
    "recurrence_sequence": [
        ["analyze_structure", "find_recursive_structure", "search_representations"],
        ["find_recursive_structure", "attack_conjecture"],
        ["find_recursive_structure", "discover_invariants", "generate_intermediate_lemmas"],
        ["analyze_structure", "experiment", "find_recursive_structure"],
        ["find_recursive_structure"],
    ],
    "dynamical_invariant": [
        ["discover_invariants", "attack_conjecture", "generate_intermediate_lemmas"],
        ["discover_invariants", "generate_intermediate_lemmas"],
        ["analyze_structure", "discover_invariants", "experiment"],
        ["discover_invariants", "attack_conjecture"],
        ["discover_invariants"],
    ],
    "graph_matrix": [
        ["analyze_structure", "discover_invariants", "attack_conjecture"],
        ["analyze_structure", "search_representations", "discover_invariants"],
        ["analyze_structure", "abstract_problem", "refine_abstraction"],
        ["analyze_structure", "find_recursive_structure"],
        ["discover_invariants", "transfer_analogy"],
    ],
    "conjecture_verification": [
        ["analyze_structure", "attack_conjecture", "generate_intermediate_lemmas"],
        ["attack_conjecture", "refine_abstraction"],
        ["attack_conjecture", "experiment", "generate_intermediate_lemmas"],
        ["generate_intermediate_lemmas", "attack_conjecture"],
        ["attack_conjecture"],
    ],
    "cross_domain": [
        ["transfer_analogy", "discover_invariants", "attack_conjecture"],
        ["transfer_analogy", "attack_conjecture"],
        ["abstract_problem", "transfer_analogy"],
        ["analyze_structure", "transfer_analogy"],
        ["transfer_analogy"],
    ],
    "general": [
        ["analyze_structure", "search_representations", "attack_conjecture"],
        ["analyze_structure", "experiment", "discover_invariants"],
        ["analyze_structure", "generate_intermediate_lemmas"],
        ["analyze_structure", "attack_conjecture"],
        ["analyze_structure"],
    ],
}


def _extract_module_a_features(problem: dict[str, Any]) -> dict[str, Any]:
    """Attempt Module A parse on problem to extract structural features safely."""
    # Lazy import keeps the heavy engines package out of module import time (ARCH-03).
    from mathmind.engines.structure import parse_and_analyze

    expr = problem.get("expression") or problem.get("conjecture") or problem.get("target_statement")
    domain = str(problem.get("domain", "auto"))
    if domain not in (
        "auto",
        "expression",
        "equation",
        "sequence",
        "recurrence",
        "matrix",
        "graph",
        "set_relation",
        "combinatorics",
    ):
        domain = "auto"

    payload_keys = ("matrix", "edges", "adjacency", "adjacency_matrix", "sequence", "coefficients", "elements", "pairs")
    payload = {k: problem[k] for k in payload_keys if k in problem}
    if not expr and not payload:
        return {}
    try:
        res = parse_and_analyze(
            expression=str(expr) if expr else None,
            domain=domain,
            payload=payload,
        )
        return {
            "resolved_domain": res.domain,
            "variable_count": len(res.variables),
            "symmetry_count": len(res.symmetry_group_generators),
            "operation_histogram": res.operation_histogram,
            "structural_fingerprint": res.structural_fingerprint,
        }
    except Exception:
        return {}


def _score_single_path(
    path: list[str],
    *,
    problem_class: str,
    objective: str,
    module_a_features: dict[str, Any],
    learning_stats_map: dict[str, Any],
) -> tuple[float, list[dict[str, Any]]]:
    """Score a 1-3 step operator path with itemized breakdown."""
    compat_map = DOMAIN_COMPATIBILITY.get(problem_class, DOMAIN_COMPATIBILITY["general"])
    by_op = learning_stats_map.get("by_operator", {}) if isinstance(learning_stats_map, dict) else {}
    total_runs = int(learning_stats_map.get("total_runs", 0)) if isinstance(learning_stats_map, dict) else 0

    # Objective weights
    if objective == "accuracy":
        w_compat, w_emp, w_syn, w_cost = 1.15, 1.0, 0.9, 0.20
    elif objective == "verification_yield":
        w_compat, w_emp, w_syn, w_cost = 1.0, 1.1, 1.0, 0.25
    elif objective == "low_cost":
        w_compat, w_emp, w_syn, w_cost = 0.85, 0.8, 0.6, 0.85
    else:  # balanced
        w_compat, w_emp, w_syn, w_cost = 1.0, 1.0, 0.85, 0.40

    # 1. Domain compatibility (average across steps + symmetry/feature bonus)
    compat_vals = [compat_map.get(op, 0.5) for op in path]
    domain_compat = sum(compat_vals) / len(compat_vals)
    if module_a_features.get("symmetry_count", 0) > 0 and (
        "search_representations" in path or "discover_invariants" in path
    ):
        domain_compat = min(1.0, domain_compat + 0.05)

    # 2. Empirical path score from LearningLayer stats (real runs only)
    emp_terms: list[float] = []
    for op in path:
        st = by_op.get(op)
        if st and int(st.get("trials", 0)) > 0:
            trials = int(st["trials"])
            succ_rate = float(st.get("success_rate", 0.0))
            ver_rate = float(st.get("verified_yields", 0)) / trials
            ucb = 0.25 * math.sqrt(math.log(total_runs + 1.0) / (trials + 1.0)) if total_runs > 0 else 0.0
            emp_val = succ_rate + (0.3 * ver_rate if objective == "verification_yield" else 0.0) + ucb
            emp_terms.append(emp_val)
        else:
            emp_terms.append(0.0)
    empirical_score = sum(emp_terms) / len(emp_terms)

    # 3. Producer-consumer synergy across consecutive steps
    synergy_sum = 0.0
    synergy_pairs: list[str] = []
    for i in range(len(path) - 1):
        pair = (path[i], path[i + 1])
        syn = PRODUCER_CONSUMER_SYNERGY.get(pair, 0.05 if path[i] != path[i + 1] else -0.15)
        synergy_sum += syn
        synergy_pairs.append(f"{pair[0]}->{pair[1]}:{syn:+.2f}")
    # Verification yield bonus for ending with lemma/conjecture verification
    if objective == "verification_yield" and path[-1] in ("generate_intermediate_lemmas", "attack_conjecture"):
        synergy_sum += 0.12

    # 4. Normalized cost penalty
    step_costs: list[float] = []
    for op in path:
        base_c = BASE_OPERATOR_COST.get(op, 0.25)
        st = by_op.get(op)
        if st and int(st.get("trials", 0)) > 0:
            emp_c = min(1.0, float(st.get("avg_duration_ms", 0.0)) / 5000.0)
            step_costs.append(0.5 * base_c + 0.5 * emp_c)
        else:
            step_costs.append(base_c)
    # Sum normalized to [0, ~1] for 1..3 steps
    norm_cost = sum(step_costs) / 3.0

    # Penalize duplicate operators in a path
    dup_penalty = 0.15 * (len(path) - len(set(path)))

    total_score = round(
        w_compat * domain_compat + w_emp * empirical_score + w_syn * synergy_sum - w_cost * norm_cost - dup_penalty,
        6,
    )

    breakdown = [
        {
            "factor": "domain_compatibility",
            "value": round(domain_compat, 6),
            "weight": w_compat,
            "explanation": f"Mean structural compatibility of {path} for '{problem_class}'.",
        },
        {
            "factor": "empirical_path_score",
            "value": round(empirical_score, 6),
            "weight": w_emp,
            "explanation": (
                f"Mean LearningLayer empirical score across {total_runs} recorded class run(s)."
                if total_runs > 0
                else "No recorded class executions yet (neutral 0.0 empirical score)."
            ),
        },
        {
            "factor": "producer_consumer_synergy",
            "value": round(synergy_sum, 6),
            "weight": w_syn,
            "explanation": (
                f"Sequential handoff synergy: {', '.join(synergy_pairs)}"
                if synergy_pairs
                else "Single-step path (no sequential handoff)."
            ),
        },
        {
            "factor": "normalized_cost_penalty",
            "value": round(-norm_cost, 6),
            "weight": w_cost,
            "explanation": f"Normalized cost across {len(path)} step(s) under '{objective}' objective.",
        },
    ]
    if dup_penalty > 0:
        breakdown.append(
            {
                "factor": "redundancy_penalty",
                "value": round(-dup_penalty, 6),
                "weight": 1.0,
                "explanation": "Penalty for repeating identical operators consecutively.",
            }
        )

    return total_score, breakdown


def _run_rank_reasoning_paths_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    learning_stats_map: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Top-level picklable worker executing deterministic 1-3 step path ranking."""
    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    parsed = RankReasoningPathsInput.model_validate(input_dict)
    classification = classify_problem(parsed.problem)
    p_class = classification.problem_class
    mod_a_feats = _extract_module_a_features(parsed.problem)

    if parsed.candidate_paths is not None:
        if not parsed.candidate_paths:
            raise UnsupportedNotationError("candidate_paths cannot be an empty list when provided")
        paths_to_eval: list[list[str]] = []
        for path in parsed.candidate_paths:
            if not path or len(path) > 3:
                raise UnsupportedNotationError(
                    f"Each reasoning path must contain 1 to 3 operators, got {len(path)}"
                )
            for op in path:
                if op not in OPERATOR_INPUT_SCHEMAS:
                    raise UnsupportedNotationError(f"Unknown operator {op!r} in candidate path", token=op)
            paths_to_eval.append(list(path))
    else:
        paths_to_eval = [list(p) for p in _DEFAULT_PATHS_BY_CLASS.get(p_class, _DEFAULT_PATHS_BY_CLASS["general"])]

    stats_map = learning_stats_map or {"problem_class": p_class, "total_runs": 0, "by_operator": {}}
    scored_items: list[tuple[float, list[str], list[dict[str, Any]]]] = []
    for path in paths_to_eval:
        sc, bd = _score_single_path(
            path,
            problem_class=p_class,
            objective=parsed.objective,
            module_a_features=mod_a_feats,
            learning_stats_map=stats_map,
        )
        scored_items.append((sc, path, bd))

    scored_items.sort(key=lambda item: (-item[0], len(item[1]), item[1]))
    top_items = scored_items[: parsed.max_paths]

    candidates: list[CandidateResult] = []
    for rank_idx, (sc, path, bd) in enumerate(top_items, start=1):
        path_str = " -> ".join(path)
        pid = hashlib.sha256(f"{p_class}::{parsed.objective}::{path_str}".encode("utf-8")).hexdigest()[:12]
        candidates.append(
            CandidateResult(
                id=f"path_{rank_idx}_{pid}",
                title=f"Rank #{rank_idx}: {path_str}",
                domain=p_class,
                expression=path_str,
                canonical_form=path_str,
                score=sc,
                verification_status=VerificationStatus.CANDIDATE,
                holding_conditions=[f"problem_class={p_class}", f"objective={parsed.objective}"],
                formalizable_lean=None,
                metadata={
                    "rank": rank_idx,
                    "path": path,
                    "step_count": len(path),
                    "problem_class": p_class,
                    "objective": parsed.objective,
                    "score_breakdown": bd,
                },
            )
        )

    top_path = top_items[0][1]
    explanations = [
        f"Classified problem into '{p_class}' ({classification.rationale}).",
        f"Evaluated {len(scored_items)} candidate 1-3 step path(s) under objective '{parsed.objective}'; "
        f"top path is {' -> '.join(top_path)} (score={top_items[0][0]:.4f}).",
    ]
    evidence = [
        EvidenceItem(
            kind="reasoning_path_ranking",
            description=f"Scored {len(scored_items)} paths deterministically with LearningLayer stats (total_runs={stats_map.get('total_runs', 0)}).",
            symbolic_check=True,
            data={
                "problem_class": p_class,
                "module_a_features": mod_a_feats,
                "top_path": top_path,
                "total_learning_runs": stats_map.get("total_runs", 0),
            },
        )
    ]
    suggested = [
        SuggestedOperation(
            operator_name=top_path[0],
            reason=f"Execute first step of top-ranked reasoning path ({' -> '.join(top_path)})",
            suggested_parameters={},
        )
    ]
    limitations = [
        "Path ranking scores heuristic compatibility, empirical telemetry, and cost; "
        "it does not verify mathematical truth until operators execute."
    ]

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0
    repro = build_reproducibility_metadata(
        input_data=parsed.model_dump(),
        algorithm="operator_rank_reasoning_paths",
        algorithm_version="1.0.0",
        parameters={"problem_class": p_class, "objective": parsed.objective, "max_paths": parsed.max_paths},
        random_seed=seed,
        output_data={"top_path": top_path, "ranked_count": len(candidates)},
        verification_status=VerificationStatus.CANDIDATE,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    output = OperatorOutput(
        operation_id=str(uuid.uuid4()),
        operator_name="rank_reasoning_paths",
        input_summary=f"path ranking ({p_class}, objective={parsed.objective})",
        candidates=candidates,
        mathematical_explanations=explanations,
        verification_status=VerificationStatus.CANDIDATE,
        evidence=evidence,
        computational_cost=ComputationalCost(
            wall_ms=round(wall_ms, 4),
            cpu_ms=round(cpu_ms, 4),
            iterations=len(scored_items),
            memory_peak_mb=0.0,
        ),
        known_limitations=limitations,
        reproducibility=repro,
        suggested_next_operations=suggested,
    )
    return output.model_dump(mode="json")


def rank_reasoning_paths(
    inp: RankReasoningPathsInput | dict[str, Any],
    *,
    budget: ResourceBudget | None = None,
    cancellation_token: CancellationToken | None = None,
    execution_mode: str | None = None,
    seed: int | None = 20261215,
    learning_layer: LearningLayer | None = None,
) -> OperatorOutput:
    """Invoke ``rank_reasoning_paths`` safely inside budgeted worker execution."""
    try:
        parsed = (
            inp
            if isinstance(inp, RankReasoningPathsInput)
            else RankReasoningPathsInput.model_validate(inp)
        )
    except MathMindError:
        raise

    p_class = classify_problem(parsed.problem).problem_class
    stats_map = (
        learning_layer.get_operator_stats_map(p_class)
        if learning_layer is not None
        else {"problem_class": p_class, "total_runs": 0, "by_operator": {}}
    )
    mode = execution_mode if execution_mode in ("subprocess", "in_process") else None
    worker_res = run_with_budget(
        _run_rank_reasoning_paths_worker,
        args=(parsed.model_dump(), seed, stats_map),
        budget=budget,
        cancellation_token=cancellation_token,
        execution_mode=mode,  # type: ignore[arg-type]
    )
    out = OperatorOutput.model_validate(worker_res.value)
    cost = out.computational_cost.model_copy(
        update={
            "wall_ms": round(max(out.computational_cost.wall_ms, worker_res.wall_ms), 4),
            "memory_peak_mb": worker_res.memory_peak_mb,
        }
    )
    return out.model_copy(update={"computational_cost": cost})
