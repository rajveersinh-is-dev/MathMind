"""Deterministic structural problem classifier for adaptive orchestration."""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from typing import Any

PROBLEM_CLASSES: tuple[str, ...] = (
    "polynomial_algebra",
    "recurrence_sequence",
    "dynamical_invariant",
    "graph_matrix",
    "conjecture_verification",
    "cross_domain",
    "general",
)

# Domain compatibility matrix in [0.0, 1.0] per (problem_class, operator_name)
DOMAIN_COMPATIBILITY: dict[str, dict[str, float]] = {
    "polynomial_algebra": {
        "analyze_structure": 0.92,
        "search_representations": 0.94,
        "discover_invariants": 0.72,
        "transfer_analogy": 0.55,
        "find_recursive_structure": 0.35,
        "attack_conjecture": 0.85,
        "abstract_problem": 0.78,
        "refine_abstraction": 0.60,
        "experiment": 0.74,
        "generate_intermediate_lemmas": 0.90,
        "rank_reasoning_paths": 0.30,
    },
    "recurrence_sequence": {
        "analyze_structure": 0.88,
        "search_representations": 0.90,
        "discover_invariants": 0.80,
        "transfer_analogy": 0.62,
        "find_recursive_structure": 0.98,
        "attack_conjecture": 0.72,
        "abstract_problem": 0.45,
        "refine_abstraction": 0.35,
        "experiment": 0.76,
        "generate_intermediate_lemmas": 0.84,
        "rank_reasoning_paths": 0.30,
    },
    "dynamical_invariant": {
        "analyze_structure": 0.80,
        "search_representations": 0.72,
        "discover_invariants": 0.98,
        "transfer_analogy": 0.58,
        "find_recursive_structure": 0.70,
        "attack_conjecture": 0.86,
        "abstract_problem": 0.60,
        "refine_abstraction": 0.52,
        "experiment": 0.78,
        "generate_intermediate_lemmas": 0.86,
        "rank_reasoning_paths": 0.30,
    },
    "graph_matrix": {
        "analyze_structure": 0.90,
        "search_representations": 0.88,
        "discover_invariants": 0.94,
        "transfer_analogy": 0.82,
        "find_recursive_structure": 0.76,
        "attack_conjecture": 0.82,
        "abstract_problem": 0.80,
        "refine_abstraction": 0.68,
        "experiment": 0.65,
        "generate_intermediate_lemmas": 0.72,
        "rank_reasoning_paths": 0.30,
    },
    "conjecture_verification": {
        "analyze_structure": 0.86,
        "search_representations": 0.78,
        "discover_invariants": 0.70,
        "transfer_analogy": 0.55,
        "find_recursive_structure": 0.52,
        "attack_conjecture": 0.98,
        "abstract_problem": 0.68,
        "refine_abstraction": 0.75,
        "experiment": 0.84,
        "generate_intermediate_lemmas": 0.90,
        "rank_reasoning_paths": 0.30,
    },
    "cross_domain": {
        "analyze_structure": 0.78,
        "search_representations": 0.74,
        "discover_invariants": 0.82,
        "transfer_analogy": 0.98,
        "find_recursive_structure": 0.60,
        "attack_conjecture": 0.76,
        "abstract_problem": 0.84,
        "refine_abstraction": 0.72,
        "experiment": 0.58,
        "generate_intermediate_lemmas": 0.70,
        "rank_reasoning_paths": 0.30,
    },
    "general": {
        "analyze_structure": 0.90,
        "search_representations": 0.80,
        "discover_invariants": 0.74,
        "transfer_analogy": 0.62,
        "find_recursive_structure": 0.65,
        "attack_conjecture": 0.82,
        "abstract_problem": 0.70,
        "refine_abstraction": 0.60,
        "experiment": 0.78,
        "generate_intermediate_lemmas": 0.76,
        "rank_reasoning_paths": 0.30,
    },
}

_REC_PATTERN = re.compile(r"\b[A-Za-z][A-Za-z0-9_]*\s*\(\s*[A-Za-z]\w*\s*(?:[+-]\s*\d+)?\s*\)")
_INEQ_OR_IMP_PATTERN = re.compile(r"(=>|->|<=|>=|!=|<|>)")


@dataclass(frozen=True)
class ProblemClassification:
    """Deterministic structural classification of a mathematical problem dictionary."""

    problem_class: str
    confidence: float
    rationale: str
    detected_features: dict[str, Any] = field(default_factory=dict)


def classify_problem(
    problem: dict[str, Any],
    *,
    goal: str | None = None,
) -> ProblemClassification:
    """Classify a problem dict into one of the 7 canonical structural ``problem_class`` tags."""
    if not isinstance(problem, dict):
        return ProblemClassification(
            problem_class="general",
            confidence=0.2,
            rationale="Non-dictionary problem fallback to 'general'.",
            detected_features={},
        )

    goal_low = (goal or "").strip().lower()
    domain_hint = str(problem.get("domain", "")).strip().lower()
    expr_raw = problem.get("expression") or problem.get("target_statement") or problem.get("conjecture")
    expr_str = str(expr_raw).strip() if isinstance(expr_raw, str) else ""

    features: dict[str, Any] = {
        "keys": sorted(str(k) for k in problem.keys()),
        "domain_hint": domain_hint or None,
        "has_expression": bool(expr_str),
        "goal": goal or None,
    }

    # 1. Cross-domain analogy
    if "source" in problem and "target" in problem:
        return ProblemClassification(
            problem_class="cross_domain",
            confidence=0.98,
            rationale="Problem contains paired 'source' and 'target' structures for cross-domain analogy.",
            detected_features={**features, "analogy_pair": True},
        )
    if any(k in goal_low for k in ("analogy", "isomorph", "homomorph", "cross-domain", "transfer")):
        if "source" in problem or "target" in problem or "source_claim" in problem:
            return ProblemClassification(
                problem_class="cross_domain",
                confidence=0.9,
                rationale="Goal and payload indicate cross-domain structural analogy/transfer.",
                detected_features=features,
            )

    # 2. Dynamical / transition invariants
    sys_type = str(problem.get("system_type", "")).strip().lower()
    if (
        "transitions" in problem
        or sys_type in ("transition", "dynamical")
        or ("initial_state" in problem and ("transitions" in problem or "expression" in problem))
        or (any(w in goal_low for w in ("invariant", "conserved")) and ("transitions" in problem or "matrix" in problem or "edges" in problem))
    ):
        return ProblemClassification(
            problem_class="dynamical_invariant",
            confidence=0.95,
            rationale="Problem specifies state transitions or requests invariant discovery on a dynamical system.",
            detected_features={**features, "system_type": sys_type or "transition"},
        )

    # 3. Recurrence & sequence structure
    if (
        "sequence" in problem
        or "coefficients" in problem
        or "recurrence" in problem
        or domain_hint in ("sequence", "recurrence")
        or (expr_str and _REC_PATTERN.search(expr_str))
    ):
        return ProblemClassification(
            problem_class="recurrence_sequence",
            confidence=0.95,
            rationale="Problem provides a numeric sequence, recurrence coefficients, or indexed recurrence relation.",
            detected_features={**features, "has_sequence": "sequence" in problem},
        )

    # 4. Explicit conjecture verification / refutation
    if (
        "conjecture" in problem
        or (expr_str and _INEQ_OR_IMP_PATTERN.search(expr_str))
        or domain_hint in ("integers", "naturals", "reals")
        or any(w in goal_low for w in ("refute", "counterexample", "disprove", "conjecture", "verify conjecture", "test conjecture"))
    ):
        return ProblemClassification(
            problem_class="conjecture_verification",
            confidence=0.93,
            rationale="Problem poses a conjecture, implication, inequality, or falsifiability goal.",
            detected_features={**features, "has_conjecture": True},
        )

    # 5. Graph / Matrix structures
    if (
        "matrix" in problem
        or "matrices" in problem
        or "edges" in problem
        or "adjacency" in problem
        or "adjacency_matrix" in problem
        or "distance_matrix" in problem
        or domain_hint in ("graph", "matrix")
    ):
        return ProblemClassification(
            problem_class="graph_matrix",
            confidence=0.94,
            rationale="Problem specifies graph topology, adjacency, distance matrix, or matrix operator.",
            detected_features={
                **features,
                "has_matrix": "matrix" in problem or "matrices" in problem,
                "has_graph": "edges" in problem or "adjacency" in problem or "adjacency_matrix" in problem,
            },
        )

    # 6. Polynomial / Algebraic structures (including finite algebraic tables / rings / groups / equations)
    if (
        expr_str
        or "modulus" in problem
        or "table" in problem
        or "operation_table" in problem
        or "elements" in problem
        or "target_statement" in problem
        or domain_hint in ("expression", "equation", "algebra", "algebraic", "combinatorics", "polynomial")
    ):
        return ProblemClassification(
            problem_class="polynomial_algebra",
            confidence=0.88,
            rationale="Problem specifies algebraic expression, equation, polynomial, or finite algebraic structure.",
            detected_features=features,
        )

    return ProblemClassification(
        problem_class="general",
        confidence=0.5,
        rationale="No domain-specific structural signature matched; using general reasoning profile.",
        detected_features=features,
    )
