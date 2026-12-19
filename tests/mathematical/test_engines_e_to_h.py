"""Mathematical correctness tests for Modules E (Recursion), F (Counterexample), G (Abstraction), and H (Experiment)."""

from __future__ import annotations

import sympy as sp

from mathmind.core.enums import VerificationStatus
from mathmind.engines.abstraction import (
    abstract_problem,
    refine_abstraction,
    transfer_verified_result,
)
from mathmind.engines.counterexample import attack_conjecture
from mathmind.engines.experiment import run_experiment
from mathmind.engines.recursion import find_recursive_structure

# ---------------------------------------------------------------------------
# Module E: Recursive Structure Discovery Engine
# ---------------------------------------------------------------------------


def test_module_e_fibonacci_polynomial_fixed_point_matrix_and_circular_rejection() -> None:
    # 1. Fibonacci linear recurrence + closed form via rsolve
    fib = find_recursive_structure(sequence=[0, 1, 1, 2, 3, 5, 8, 13, 21], max_order=6)
    assert fib.verification_status == VerificationStatus.CANDIDATE
    assert fib.linear_recurrence is not None
    assert fib.linear_recurrence.order == 2
    assert fib.linear_recurrence.coefficients == ["1", "1"]
    assert fib.linear_recurrence.closed_form is not None
    # Verify rsolve closed form reproduces Fibonacci at n=7 (13) and n=8 (21)
    cf = sp.sympify(fib.linear_recurrence.closed_form)
    n_sym = next(iter(cf.free_symbols))
    assert int(sp.simplify(cf.subs(n_sym, 7))) == 13
    assert int(sp.simplify(cf.subs(n_sym, 8))) == 21
    assert fib.linear_recurrence.generating_function is not None

    # 2. Polynomial sequence via finite differences: a(n) = n^2 + 1
    quad_seq = find_recursive_structure(sequence=[1, 2, 5, 10, 17, 26, 37], max_order=6)
    assert quad_seq.finite_differences is not None
    assert quad_seq.finite_differences.degree == 2
    assert quad_seq.finite_differences.polynomial_closed_form is not None
    poly_expr = sp.sympify(quad_seq.finite_differences.polynomial_closed_form)
    n_poly = next(iter(poly_expr.free_symbols))
    assert sp.simplify(poly_expr - (n_poly**2 + 1)) == 0

    # 3. Fixed point equation x = cos(x) or x = (x + 2/x)/2 or x = x/2 + 1 (unique fixed point x=2)
    fp = find_recursive_structure(expression="x = x/2 + 1")
    assert fp.fixed_point is not None
    assert "2" in fp.fixed_point.fixed_points
    assert fp.fixed_point.contractive_at_fixed_points == [True]

    # 4. Block-diagonal & Kronecker self-similar matrix
    kron_mat = [
        [1, 2, 0, 0],
        [3, 4, 0, 0],
        [0, 0, 1, 2],
        [0, 0, 3, 4],
    ]
    mat_res = find_recursive_structure(matrix=kron_mat)
    assert mat_res.matrix_structure is not None
    assert mat_res.matrix_structure.is_block_diagonal_reducible is True
    assert mat_res.matrix_structure.identical_diagonal_blocks is True
    assert mat_res.matrix_structure.kronecker_factorization is not None

    # 5. Circular / ungrounded decomposition rejection
    circ = find_recursive_structure(expression="a(n) = a(n) + 1")
    assert circ.circular_detected is True
    assert circ.well_founded is False
    assert circ.verification_status == VerificationStatus.REFUTED

    ungrounded = find_recursive_structure(expression="a(n) = a(n - 1) + a(n - 2)")
    assert ungrounded.circular_detected is True
    assert ungrounded.well_founded is False
    assert ungrounded.base_cases_verified is False


# ---------------------------------------------------------------------------
# Module F: Counterexample & Conjecture Engine
# ---------------------------------------------------------------------------


def test_module_f_minimal_counterexamples_and_domain_restrictions() -> None:
    # 1. Euler's prime-generating polynomial n^2 + n + 41 -> minimal witness n=40 (40^2+40+41 = 41^2)
    euler_conj = "n^2 + n + 41 is prime"
    euler_res = attack_conjecture(
        conjecture=euler_conj,
        domain="naturals",
        search_bound=45,
        trials=100,
    )
    assert euler_res.original_conjecture == euler_conj
    assert euler_res.refuted is True
    assert euler_res.verification_status == VerificationStatus.REFUTED
    assert euler_res.minimal_counterexample is not None
    assert euler_res.minimal_counterexample.assignment["n"] == 40

    # 2. x^2 > x over integers -> minimal counterexample x=0 (or x=1, both have |x|<=1; 0 has norm 0)
    ineq_conj = "x^2 > x"
    ineq_res = attack_conjecture(conjecture=ineq_conj, domain="integers", search_bound=10)
    assert ineq_res.original_conjecture == ineq_conj
    assert ineq_res.refuted is True
    assert ineq_res.minimal_counterexample is not None
    assert ineq_res.minimal_counterexample.assignment["x"] == 0
    assert len(ineq_res.suggested_restrictions) >= 1
    # Ensure suggested restriction eliminates counterexamples without mutating original_conjecture
    assert ineq_res.original_conjecture == "x^2 > x"
    assert any(s.eliminated_counterexamples == s.total_counterexamples for s in ineq_res.suggested_restrictions)

    # 3. Graph false conjecture: "bipartite => connected" refuted by 2K2
    g_res = attack_conjecture(conjecture="bipartite => connected", domain="graph", trials=50)
    assert g_res.refuted is True
    assert g_res.verification_status == VerificationStatus.REFUTED

    # 4. Matrix false conjecture: A*B = B*A refuted by non-commuting 2x2 matrices
    m_res = attack_conjecture(conjecture="A*B = B*A", domain="matrix", trials=50)
    assert m_res.refuted is True
    assert m_res.verification_status == VerificationStatus.REFUTED

    # 5. True algebraic identity remains CANDIDATE (never VERIFIED)
    id_res = attack_conjecture(conjecture="(x + y)^2 = x^2 + 2*x*y + y^2", domain="algebra")
    assert id_res.refuted is False
    assert id_res.symbolic_identity is True
    assert id_res.verification_status == VerificationStatus.CANDIDATE


# ---------------------------------------------------------------------------
# Module G: Abstraction & Refinement Engine
# ---------------------------------------------------------------------------


def test_module_g_structures_axioms_transfer_and_refinement() -> None:
    # Z/5Z (prime) -> Field; Z/6Z (composite) -> CommutativeRing (not IntegralDomain/Field)
    z5 = abstract_problem(problem={"modulus": 5})
    assert "Field" in z5.matching_structures
    assert z5.chosen_abstraction == "Field"
    assert "finite_carrier" in z5.lost_properties
    assert "modulus_5" in z5.lost_properties

    z6 = abstract_problem(problem={"modulus": 6})
    assert "CommutativeRing" in z6.matching_structures
    assert "Field" not in z6.matching_structures
    assert "IntegralDomain" not in z6.matching_structures

    # Monoid vs Group: Z/4Z under multiplication is Monoid (0 has no inverse)
    z4_mul = abstract_problem(problem={"modulus": 4, "operation": "mul"})
    assert "Monoid" in z4_mul.matching_structures
    assert "Group" not in z4_mul.matching_structures

    # Poset & Lattice: divisibility / Boolean lattice on {0, 1}
    lat = abstract_problem(
        problem={
            "elements": ["bot", "a", "b", "top"],
            "pairs": [
                ("bot", "bot"), ("a", "a"), ("b", "b"), ("top", "top"),
                ("bot", "a"), ("bot", "b"), ("bot", "top"),
                ("a", "top"), ("b", "top"),
            ],
        }
    )
    assert "Poset" in lat.matching_structures
    assert "Lattice" in lat.matching_structures

    # Metric space
    metric = abstract_problem(
        problem={
            "distance_matrix": [
                [0, 1, 2],
                [1, 0, 1],
                [2, 1, 0],
            ]
        }
    )
    assert metric.chosen_abstraction == "MetricSpace"
    assert metric.verification_status == VerificationStatus.CANDIDATE

    # Finite topological space
    topo = abstract_problem(
        problem={
            "carrier": [1, 2],
            "open_sets": [[], [1], [1, 2]],
        }
    )
    assert topo.chosen_abstraction == "FiniteTopologicalSpace"
    assert topo.verification_status == VerificationStatus.CANDIDATE

    # Back-transfer on Z/5Z addition (AbelianGroup)
    xfer = transfer_verified_result(
        abstract_statement="a + b = b + a",
        concrete_problem={"modulus": 5, "operation": "add"},
        abstraction_name="AbelianGroup",
    )
    assert xfer.valid_in_concrete is True
    assert xfer.verification_status == VerificationStatus.CANDIDATE

    # Refinement from Monoid -> Group on Z/5Z under addition
    ref = refine_abstraction(
        problem={"modulus": 5, "operation": "add"},
        current_abstraction="Monoid",
        required_properties=["invertibility"],
    )
    assert ref.refined_abstraction == "Group"
    assert ref.satisfied_in_concrete is True
    assert "invertibility" in ref.added_axioms


# ---------------------------------------------------------------------------
# Module H: Mathematical Experimentation Engine
# ---------------------------------------------------------------------------


def test_module_h_seeded_reproducibility_modes_and_asymptotic_scaling() -> None:
    # Seeded Monte Carlo reproducibility
    r1 = run_experiment(
        experiment_type="monte_carlo",
        expression="x^2 + y^2",
        parameters={"x": {"min": -5, "max": 5, "type": "int"}, "y": {"min": -5, "max": 5, "type": "int"}},
        predicate="x**2 + y**2 >= 0",
        trials=50,
        seed=20261215,
    )
    r2 = run_experiment(
        experiment_type="monte_carlo",
        expression="x^2 + y^2",
        parameters={"x": {"min": -5, "max": 5, "type": "int"}, "y": {"min": -5, "max": 5, "type": "int"}},
        predicate="x**2 + y**2 >= 0",
        trials=50,
        seed=20261215,
    )
    assert r1.summary.numeric_mean == r2.summary.numeric_mean
    assert r1.summary.sample_records == r2.summary.sample_records
    assert r1.summary.predicate_pass_rate == 1.0
    assert r1.verification_status in (VerificationStatus.EXPERIMENTAL, VerificationStatus.CANDIDATE)
    assert r1.verification_status != VerificationStatus.VERIFIED

    # Bounded exhaustive
    exh = run_experiment(
        experiment_type="bounded_exhaustive",
        expression="n*(n + 1)/2",
        parameters={"n": {"min": 1, "max": 10, "step": 1, "type": "int"}},
        predicate="result == n * (n + 1) // 2",
    )
    assert exh.summary.exhaustive_completed is True
    assert exh.summary.predicate_pass_count == 10
    assert exh.verification_status == VerificationStatus.CANDIDATE

    # Parameter sweep
    sweep = run_experiment(
        experiment_type="symbolic_sweep",
        expression="(x + 1)^2 - (x^2 + 2*x + 1)",
        parameters={"x": [0, 1, 2, 3, 4]},
    )
    assert sweep.summary.numeric_max == 0.0
    assert sweep.verification_status == VerificationStatus.EXPERIMENTAL

    # Asymptotic scaling O(n^2)
    scale = run_experiment(
        experiment_type="asymptotic_scaling",
        expression="3*n^2 + 2*n + 1",
        parameters={"n": [8, 16, 32, 64, 128, 256]},
        seed=20261215,
    )
    assert scale.summary.value_scaling is not None
    assert scale.summary.value_scaling.best_model == "O(n^2)"
    assert scale.summary.value_scaling.best_r2 > 0.99
    assert scale.verification_status == VerificationStatus.EXPERIMENTAL
