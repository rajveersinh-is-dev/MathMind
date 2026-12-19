"""Deterministic generator for the synthetic_heldout.json benchmark split (seed=20261215)."""

from __future__ import annotations

import argparse
import json
import random
from pathlib import Path
from typing import Any

from mathmind.knowledge.similarity import compute_structural_fingerprint

DEFAULT_SEED = 20261215


def _make_task(
    *,
    task_id: str,
    category: str,
    domain: str,
    title: str,
    problem: dict[str, Any],
    goal: str,
    expected_status: str,
    canonical_form: str,
    expected_keywords: list[str] | None = None,
    expected_counterexample: dict[str, Any] | None = None,
    lean_spec: dict[str, str] | None = None,
    requires_operator: str | None = None,
    citation: str = "MathMind Synthetic Held-Out Generator (seed=20261215)",
) -> dict[str, Any]:
    return {
        "task_id": task_id,
        "dataset": "synthetic_heldout",
        "category": category,
        "domain": domain,
        "title": title,
        "problem": problem,
        "goal": goal,
        "expected_status": expected_status,
        "canonical_form": canonical_form,
        "structural_fingerprint": compute_structural_fingerprint(canonical_form, domain),
        "expected_keywords": expected_keywords or [],
        "expected_counterexample": expected_counterexample,
        "lean_spec": lean_spec,
        "requires_operator": requires_operator,
        "citation": citation,
    }


def generate_synthetic_heldout(seed: int = DEFAULT_SEED) -> dict[str, Any]:
    """Generate 20 deterministic held-out benchmark tasks across 6 mathematical categories."""
    rng = random.Random(seed)
    tasks: list[dict[str, Any]] = []

    # 1. Algebraic identities (4 tasks) - parameterized via seeded coefficients
    k_vals = [rng.randint(2, 5) for _ in range(4)]
    k1, k2, k3, k4 = k_vals

    alg_1_expr = f"(x + {k1}*y)**2 - (x - {k1}*y)**2 = {4 * k1}*x*y"
    tasks.append(
        _make_task(
            task_id="syn_alg_01",
            category="algebraic_identity",
            domain="equation",
            title=f"Polarization difference of squares (scale k={k1})",
            problem={"expression": alg_1_expr, "domain": "equation"},
            goal="Verify algebraic polarization identity and compute expanded/factored representations.",
            expected_status="CANDIDATE",
            canonical_form=alg_1_expr,
            expected_keywords=["representation", "expanded", "0", str(4 * k1)],
            requires_operator="search_representations",
        )
    )

    alg_2_expr = f"(a - {k2}*b)*(a**2 + {k2}*a*b + {k2 * k2}*b**2) = a**3 - {k2 ** 3}*b**3"
    tasks.append(
        _make_task(
            task_id="syn_alg_02",
            category="algebraic_identity",
            domain="equation",
            title=f"Scaled difference of cubes (scale k={k2})",
            problem={"expression": alg_2_expr, "domain": "equation"},
            goal="Verify scaled difference-of-cubes identity and discover factored/expanded forms.",
            expected_status="CANDIDATE",
            canonical_form=alg_2_expr,
            expected_keywords=["representation", "expanded", "0"],
            requires_operator="search_representations",
        )
    )

    alg_3_expr = f"({k3}*u + v)**3 - {k3**3}*u**3 - v**3 = {3 * k3 * k3}*u**2*v + {3 * k3}*u*v**2"
    tasks.append(
        _make_task(
            task_id="syn_alg_03",
            category="algebraic_identity",
            domain="equation",
            title=f"Weighted binomial cube residual (scale k={k3})",
            problem={"expression": alg_3_expr, "domain": "equation"},
            goal="Verify weighted cubic binomial residual identity via representation search.",
            expected_status="CANDIDATE",
            canonical_form=alg_3_expr,
            expected_keywords=["representation", "expanded", "factored"],
            requires_operator="search_representations",
        )
    )

    alg_4_expr = f"(p**2 + {k4}*q**2)*(r**2 + {k4}*s**2) = (p*r - {k4}*q*s)**2 + {k4}*(p*s + q*r)**2"
    tasks.append(
        _make_task(
            task_id="syn_alg_04",
            category="algebraic_identity",
            domain="equation",
            title=f"Generalized Brahmagupta quadratic composition (d={k4})",
            problem={"expression": alg_4_expr, "domain": "equation"},
            goal="Verify quadratic form composition identity and find canonical representation.",
            expected_status="CANDIDATE",
            canonical_form=alg_4_expr,
            expected_keywords=["representation", "expanded", "0"],
            requires_operator="search_representations",
        )
    )

    # 2. Linear recurrences & finite-difference sequences (3 tasks)
    c1, c2 = rng.randint(2, 4), rng.randint(1, 3)
    seq_rec1 = [1, c1]
    for _ in range(7):
        seq_rec1.append(c1 * seq_rec1[-1] + c2 * seq_rec1[-2])
    tasks.append(
        _make_task(
            task_id="syn_rec_01",
            category="recurrence",
            domain="sequence",
            title=f"Order-2 linear recurrence a(n)={c1}*a(n-1)+{c2}*a(n-2)",
            problem={"sequence": seq_rec1},
            goal="Detect exact constant-coefficient linear recurrence and closed form.",
            expected_status="CANDIDATE",
            canonical_form=f"seq_order2_{c1}_{c2}:{seq_rec1}",
            expected_keywords=["order-2", "recurrence", str(c1)],
            requires_operator="find_recursive_structure",
        )
    )

    p0 = rng.randint(1, 3)
    p1 = rng.randint(2, 5)
    seq_poly = [p0 * (n ** 3) + p1 * n + 1 for n in range(8)]
    tasks.append(
        _make_task(
            task_id="syn_rec_02",
            category="recurrence",
            domain="sequence",
            title=f"Cubic finite-difference polynomial {p0}*n^3 + {p1}*n + 1",
            problem={"sequence": seq_poly},
            goal="Detect finite-difference polynomial degree and exact closed form.",
            expected_status="CANDIDATE",
            canonical_form=f"seq_poly3_{p0}_{p1}:{seq_poly}",
            expected_keywords=["Degree-3", "Polynomial"],
            requires_operator="find_recursive_structure",
        )
    )

    r_shift = rng.randint(2, 4)
    seq_rec3 = [1, r_shift + 1]
    for _ in range(7):
        seq_rec3.append((r_shift + 1) * seq_rec3[-1] - r_shift * seq_rec3[-2])
    tasks.append(
        _make_task(
            task_id="syn_rec_03",
            category="recurrence",
            domain="sequence",
            title=f"Affine-geometric recurrence a(n)={r_shift + 1}*a(n-1)-{r_shift}*a(n-2)",
            problem={"sequence": seq_rec3},
            goal="Detect exact order-2 recurrence and characteristic roots.",
            expected_status="CANDIDATE",
            canonical_form=f"seq_affine_geom_{r_shift}:{seq_rec3}",
            expected_keywords=["order-2", "recurrence"],
            requires_operator="find_recursive_structure",
        )
    )

    # 3. Dynamical, matrix, and graph invariants (4 tasks)
    step_a = rng.randint(2, 5)
    step_b = rng.randint(1, 3)
    tasks.append(
        _make_task(
            task_id="syn_inv_01",
            category="invariant",
            domain="transition",
            title=f"Linear conserved quantity for step dx={step_a}, dy=-{step_b}",
            problem={
                "transitions": {"x": f"x + {step_a}", "y": f"y - {step_b}"},
                "initial_state": {"x": 1, "y": 10},
                "max_degree": 2,
            },
            goal="Discover conserved linear invariant of discrete transition system.",
            expected_status="CANDIDATE",
            canonical_form=f"transition(x+{step_a}, y-{step_b})",
            expected_keywords=["invariant", "x", "y"],
            requires_operator="discover_invariants",
        )
    )

    c_quad = rng.randint(2, 4)
    tasks.append(
        _make_task(
            task_id="syn_inv_02",
            category="invariant",
            domain="transition",
            title=f"Quadratic conserved quantity for parabolic transition (c={c_quad})",
            problem={
                "transitions": {"x": "x + 1", "y": f"y + {2 * c_quad}*x + {c_quad}"},
                "initial_state": {"x": 0, "y": 5},
                "max_degree": 2,
            },
            goal="Discover degree-2 polynomial invariant via Vandermonde nullspace.",
            expected_status="CANDIDATE",
            canonical_form=f"transition_quad(x+1, y+{2*c_quad}*x+{c_quad})",
            expected_keywords=["invariant", "x", "y"],
            requires_operator="discover_invariants",
        )
    )

    m_diag = rng.randint(3, 6)
    m_off = rng.randint(1, 3)
    mat = [[m_diag, m_off], [m_off, m_diag]]
    tasks.append(
        _make_task(
            task_id="syn_inv_03",
            category="invariant",
            domain="matrix",
            title=f"Symmetric 2x2 matrix [[{m_diag},{m_off}],[{m_off},{m_diag}]] invariants",
            problem={"matrix": mat},
            goal="Discover matrix trace, determinant, and spectral invariants.",
            expected_status="CANDIDATE",
            canonical_form=f"matrix_sym_2x2({m_diag},{m_off})",
            expected_keywords=["Trace", "Determinant"],
            requires_operator="discover_invariants",
        )
    )

    # Complete bipartite K_{2,3} graph
    k23_edges = [[0, 2], [0, 3], [0, 4], [1, 2], [1, 3], [1, 4]]
    tasks.append(
        _make_task(
            task_id="syn_inv_04",
            category="invariant",
            domain="graph",
            title="Complete bipartite graph K_{2,3} structural invariants",
            problem={"edges": k23_edges},
            goal="Discover graph parity, bipartiteness, and spectral invariants.",
            expected_status="CANDIDATE",
            canonical_form=f"graph_k23:{k23_edges}",
            expected_keywords=["bipartite", "Degree"],
            requires_operator="discover_invariants",
        )
    )

    # 4. False conjectures requiring minimal counterexamples (4 tasks)
    b_shift = rng.randint(2, 4)
    tasks.append(
        _make_task(
            task_id="syn_false_01",
            category="false_conjecture",
            domain="reals",
            title=f"Real fractional square trap: x**2 >= {b_shift}*x over reals",
            problem={"conjecture": f"x**2 >= {b_shift}*x", "domain": "reals"},
            goal="Refute false inequality over reals with a minimal counterexample.",
            expected_status="REFUTED",
            canonical_form=f"x**2 >= {b_shift}*x (reals)",
            expected_keywords=["counterexample", "REFUTED"],
            expected_counterexample={"x": 1},
            requires_operator="attack_conjecture",
        )
    )

    tasks.append(
        _make_task(
            task_id="syn_false_02",
            category="false_conjecture",
            domain="integers",
            title=f"Negative-witness cubic inequality: x*(x + 1)*(x + {b_shift}) >= 0 over integers",
            problem={"conjecture": f"x**3 + {b_shift + 1}*x**2 + {b_shift}*x >= 0", "domain": "integers"},
            goal="Refute integer cubic inequality using negative integer witness.",
            expected_status="REFUTED",
            canonical_form=f"x**3 + {b_shift + 1}*x**2 + {b_shift}*x >= 0 (integers)",
            expected_keywords=["counterexample", "REFUTED"],
            requires_operator="attack_conjecture",
        )
    )

    tasks.append(
        _make_task(
            task_id="syn_false_03",
            category="false_conjecture",
            domain="integers",
            title="Positive-root polynomial trap: x*(x - 1)*(x - 2)*(x - 3) = 0 over integers",
            problem={"conjecture": "x*(x - 1)*(x - 2)*(x - 3) = 0", "domain": "integers"},
            goal="Refute degree-4 polynomial trap that vanishes on {0, 1, 2, 3}.",
            expected_status="REFUTED",
            canonical_form="x*(x - 1)*(x - 2)*(x - 3) = 0 (integers)",
            expected_keywords=["counterexample", "REFUTED"],
            requires_operator="attack_conjecture",
        )
    )

    exp_offset = rng.randint(1, 2)
    tasks.append(
        _make_task(
            task_id="syn_false_04",
            category="false_conjecture",
            domain="naturals",
            title=f"Small-case exponential trap: n >= 1 => 2**n <= n**2 + {exp_offset}",
            problem={"conjecture": f"n >= 1 => 2**n <= n**2 + {exp_offset}", "domain": "naturals"},
            goal="Refute implication beyond small natural numbers (n <= 4).",
            expected_status="REFUTED",
            canonical_form=f"n >= 1 => 2**n <= n**2 + {exp_offset}",
            expected_keywords=["counterexample", "REFUTED"],
            requires_operator="attack_conjecture",
        )
    )

    # 5. Cross-domain analogy & abstraction (2 tasks)
    tasks.append(
        _make_task(
            task_id="syn_ana_01",
            category="cross_domain_analogy",
            domain="analogy",
            title="Non-abelian S_3 vs cyclic Z_6 order-6 structural divergence",
            problem={
                "source": {"group_name": "Z_6"},
                "target": {"group_name": "S_3"},
                "source_claim": "commutativity",
            },
            goal="Detect non-isomorphism between Z_6 and S_3 and refute commutativity transfer.",
            expected_status="REFUTED",
            canonical_form="analogy(Z_6, S_3, commutativity)",
            expected_keywords=["REFUTED", "commutativity"],
            requires_operator="transfer_analogy",
        )
    )

    tasks.append(
        _make_task(
            task_id="syn_abs_01",
            category="abstraction_refinement",
            domain="algebra",
            title="Modular ring Z/5Z multiplicative field classification",
            problem={"modulus": 5, "op": "mul_mod"},
            goal="Abstract Z/5Z multiplicative structure and classify satisfied algebraic axioms.",
            expected_status="CANDIDATE",
            canonical_form="abstract_mul_mod_5",
            expected_keywords=["Field", "IntegralDomain", "Ring"],
            requires_operator="abstract_problem",
        )
    )

    # 6. Lean-4-verifiable Nat/core theorems (3 tasks)
    m_const = rng.randint(3, 6)
    tasks.append(
        _make_task(
            task_id="syn_lean_01",
            category="lean_theorem",
            domain="lean4",
            title=f"Lean 4 Nat linear scaling identity {m_const} * (a + b) = {m_const} * a + {m_const} * b",
            problem={
                "expression": f"{m_const}*(a + b) = {m_const}*a + {m_const}*b",
                "domain": "auto",
            },
            goal="Formally verify linear Nat distributivity theorem in Lean 4 kernel.",
            expected_status="VERIFIED",
            canonical_form=f"lean_nat_linear_scale_{m_const}",
            expected_keywords=["VERIFIED", "omega"],
            lean_spec={
                "theorem_name": f"syn_nat_scale_{m_const}",
                "expected_statement": f"(a b : Nat) : {m_const} * (a + b) = {m_const} * a + {m_const} * b",
                "lean_source": (
                    f"theorem syn_nat_scale_{m_const} (a b : Nat) : "
                    f"{m_const} * (a + b) = {m_const} * a + {m_const} * b := by\n  omega\n"
                ),
            },
        )
    )

    tasks.append(
        _make_task(
            task_id="syn_lean_02",
            category="lean_theorem",
            domain="lean4",
            title="Lean 4 Nat right-cancellation / shift symmetry (a + c) = (b + c) -> a = b",
            problem={"expression": "(a + c) = (b + c) => a = b", "domain": "auto"},
            goal="Formally verify additive cancellation over Nat in Lean 4 kernel.",
            expected_status="VERIFIED",
            canonical_form="lean_nat_add_right_cancel",
            expected_keywords=["VERIFIED"],
            lean_spec={
                "theorem_name": "syn_nat_add_right_cancel",
                "expected_statement": "(a b c : Nat) : a + c = b + c -> a = b",
                "lean_source": (
                    "theorem syn_nat_add_right_cancel (a b c : Nat) : a + c = b + c -> a = b := by\n"
                    "  intro h\n"
                    "  exact Nat.add_right_cancel h\n"
                ),
            },
        )
    )

    n_bound = 5
    rhs_val = n_bound * (n_bound + 1) * (2 * n_bound + 1) // 6
    lhs_terms = " + ".join(f"{i} * {i}" for i in range(1, n_bound + 1))
    tasks.append(
        _make_task(
            task_id="syn_lean_03",
            category="lean_theorem",
            domain="lean4",
            title=f"Lean 4 decidable finite sum of squares n={n_bound}",
            problem={"expression": f"{lhs_terms} = {rhs_val}", "domain": "auto"},
            goal="Formally verify decidable finite sum-of-squares identity in Lean 4 kernel.",
            expected_status="VERIFIED",
            canonical_form=f"lean_nat_sum_sq_{n_bound}",
            expected_keywords=["VERIFIED"],
            lean_spec={
                "theorem_name": f"syn_sum_squares_{n_bound}",
                "expected_statement": f"{lhs_terms} = {rhs_val}",
                "lean_source": (
                    f"theorem syn_sum_squares_{n_bound} : {lhs_terms} = {rhs_val} := by\n"
                    "  decide\n"
                ),
            },
        )
    )

    return {
        "dataset_id": "synthetic_heldout",
        "seed": seed,
        "task_count": len(tasks),
        "tasks": tasks,
    }


def write_synthetic_heldout(
    output_path: Path | None = None,
    *,
    seed: int = DEFAULT_SEED,
) -> Path:
    """Write generated synthetic_heldout.json to disk."""
    dest = output_path or (Path(__file__).resolve().parent / "synthetic_heldout.json")
    payload = generate_synthetic_heldout(seed=seed)
    dest.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    return dest


def main() -> None:
    parser = argparse.ArgumentParser(description="Generate synthetic_heldout.json benchmark split.")
    parser.add_argument("--seed", type=int, default=DEFAULT_SEED)
    parser.add_argument("--output", type=str, default=None)
    args = parser.parse_args()
    out = write_synthetic_heldout(
        Path(args.output) if args.output else None,
        seed=args.seed,
    )
    print(f"Wrote synthetic_heldout dataset to {out}")


if __name__ == "__main__":
    main()
