"""Mathematical correctness tests for Modules A (Structure), B (Representation), C (Invariant), and D (Analogy)."""

from __future__ import annotations

import pytest

from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import UnsupportedNotationError
from mathmind.engines.analogy import (
    CLASS_EXACT_ISOMORPHISM,
    CLASS_HEURISTIC_ANALOGY,
    CLASS_HOMOMORPHISM,
    CLASS_SUPERFICIAL_RESEMBLANCE,
    transfer_analogy,
)
from mathmind.engines.invariant import discover_invariants
from mathmind.engines.representation import (
    RELATION_APPROXIMATION,
    RELATION_EQUIVALENT,
    RELATION_IMPLIES,
    discover_representations,
)
from mathmind.engines.structure import SUPPORTED_DOMAINS, parse_and_analyze

# ---------------------------------------------------------------------------
# Module A: Mathematical Structure Engine
# ---------------------------------------------------------------------------


def test_module_a_supports_all_8_domains() -> None:
    cases = [
        ("expression", {"expression": "(x + y)^2", "domain": "expression"}),
        ("equation", {"expression": "x^2 - 1 = (x - 1)*(x + 1)", "domain": "equation"}),
        ("sequence", {"domain": "sequence", "payload": {"sequence": [1, 1, 2, 3, 5, 8]}}),
        (
            "recurrence",
            {
                "expression": "a(n+2) = a(n+1) + a(n)",
                "domain": "recurrence",
                "payload": {"initial_conditions": {"a(0)": 0, "a(1)": 1}},
            },
        ),
        ("matrix", {"domain": "matrix", "payload": {"matrix": [[1, 2], [2, 1]]}}),
        ("graph", {"domain": "graph", "payload": {"edges": [(0, 1), (1, 2), (2, 0)]}}),
        (
            "set_relation",
            {
                "domain": "set_relation",
                "payload": {"elements": [1, 2, 3], "pairs": [(1, 1), (2, 2), (3, 3), (1, 2)]},
            },
        ),
        ("combinatorics", {"expression": "C(n, 2) + n!", "domain": "combinatorics"}),
    ]
    assert set(SUPPORTED_DOMAINS) == {c[0] for c in cases}

    for expected_dom, kwargs in cases:
        res = parse_and_analyze(**kwargs)
        assert res.domain == expected_dom
        assert len(res.structural_fingerprint) == 64
        assert "op" in res.ast_tree
        assert "nodes" in res.dependency_dag
        assert res.verification_status == VerificationStatus.CANDIDATE


def test_module_a_symmetries_equivalence_and_unsupported_notation() -> None:
    sym_res = parse_and_analyze(expression="x^2 + y^2 + x*y", domain="expression")
    assert len(sym_res.symmetry_group_generators) >= 1
    assert any(g.get("x") == "y" and g.get("y") == "x" for g in sym_res.symmetry_group_generators)

    eq_res = parse_and_analyze(
        expression="(x + y)^2",
        domain="expression",
        compare_with="x^2 + 2*x*y + y^2",
    )
    assert eq_res.verification_status == VerificationStatus.CANDIDATE
    assert eq_res.evidence[0].symbolic_check is True

    neq_res = parse_and_analyze(
        expression="(x + y)^2",
        domain="expression",
        compare_with="x^2 + y^2",
    )
    assert neq_res.verification_status == VerificationStatus.REFUTED
    assert neq_res.evidence[0].counterexample is not None

    with pytest.raises(UnsupportedNotationError):
        parse_and_analyze(expression="∀ x ∈ ℝ, x^2 >= 0")


# ---------------------------------------------------------------------------
# Module B: Representation Discovery Engine
# ---------------------------------------------------------------------------


def test_module_b_algebraic_optimization_and_relation_types() -> None:
    # Quadratic form + symmetric polynomial + gradient KKT
    res = discover_representations(expression="x^2 + 4*x*y + y^2", domain="expression", max_depth=2)
    forms = {c.metadata.get("form_name") for c in res.candidates}
    assert "quadratic_form_diagonal" in forms
    assert "symmetric_elementary_basis" in forms
    assert "optimization_gradient_kkt" in forms

    edges = res.representation_graph.to_dict()["edges"]
    relations = {e["relation"] for e in edges}
    assert RELATION_EQUIVALENT in relations
    assert RELATION_IMPLIES in relations

    # Cycle avoidance: all node fingerprints are unique and graph is a DAG/simple without self-loops
    node_fps = [n["fingerprint"] for n in res.representation_graph.to_dict()["nodes"]]
    assert len(node_fps) == len(set(node_fps))

    # Non-polynomial expression produces APPROXIMATION Taylor edge
    trig_res = discover_representations(expression="sin(x)", domain="expression", max_depth=1)
    trig_rels = {e["relation"] for e in trig_res.representation_graph.to_dict()["edges"]}
    assert RELATION_APPROXIMATION in trig_rels


def test_module_b_recurrence_matrix_and_graph_representations() -> None:
    rec_res = discover_representations(
        expression="a(n+2) = a(n+1) + a(n)",
        domain="recurrence",
        payload={"initial_conditions": [0, 1]},
        max_depth=2,
    )
    rec_forms = {c.metadata.get("form_name") for c in rec_res.candidates}
    assert "recurrence_companion_matrix" in rec_forms
    assert "generating_function_rational" in rec_forms

    graph_res = discover_representations(
        domain="graph",
        payload={"edges": [(0, 1), (1, 2), (2, 0)]},
    )
    graph_forms = {c.metadata.get("form_name") for c in graph_res.candidates}
    assert {"graph_adjacency_matrix", "graph_laplacian", "graph_complement"} <= graph_forms

    # Tractability scores lie in (0, 1]
    assert all(0.0 < c.score <= 1.0 for c in graph_res.candidates)


# ---------------------------------------------------------------------------
# Module C: Invariant Discovery Engine
# ---------------------------------------------------------------------------


def test_module_c_linear_degree2_modular_matrix_and_graph_invariants() -> None:
    # Linear transition invariant: x + y = const
    lin = discover_invariants(
        {
            "system_type": "transition",
            "transitions": {"x": "x + 3", "y": "y - 3"},
            "initial_state": {"x": 2, "y": 8},
            "max_degree": 1,
        }
    )
    assert lin.verification_status == VerificationStatus.CANDIDATE
    assert any("x + y" in c.expression for c in lin.candidates)
    assert all(c.formalizable_lean for c in lin.candidates)
    assert all(c.verification_status != VerificationStatus.VERIFIED for c in lin.candidates)

    # Degree-2 nonlinear invariant: rotation/norm x_{t+1} = -y, y_{t+1} = x preserves x^2 + y^2
    deg2 = discover_invariants(
        {
            "system_type": "transition",
            "transitions": {"x": "-y", "y": "x"},
            "initial_state": {"x": 3, "y": 4},
            "max_degree": 2,
        }
    )
    assert deg2.verification_status == VerificationStatus.CANDIDATE
    assert any("x**2 + y**2" in c.canonical_form or "x^2" in c.expression for c in deg2.candidates)
    assert any(c.holding_conditions for c in deg2.candidates)

    # Modular invariant: x -> x + 2, y -> y + 4 preserves (x + y) mod 2 and x mod 2
    mod_res = discover_invariants(
        {
            "system_type": "transition",
            "transitions": {"x": "x + 2", "y": "y + 4"},
            "initial_state": {"x": 1, "y": 0},
            "max_degree": 1,
            "modulus": 2,
        }
    )
    assert any("mod 2" in c.expression for c in mod_res.candidates)

    # Matrix invariants (trace=5, det=4)
    mat_res = discover_invariants({"system_type": "matrix", "matrix": [[2, 1], [2, 3]]})
    mat_exprs = " | ".join(c.expression for c in mat_res.candidates)
    assert "tr(A) = 5" in mat_exprs
    assert "det(A) = 4" in mat_exprs
    assert "spec(A)" in mat_exprs

    # Graph invariants (bipartite 4-cycle)
    graph_res = discover_invariants(
        {"system_type": "graph", "edges": [(0, 1), (1, 2), (2, 3), (3, 0)]}
    )
    graph_exprs = " | ".join(c.expression for c in graph_res.candidates)
    assert "is_bipartite = True" in graph_exprs
    assert "lambda_2(L)" in graph_exprs
    assert graph_res.verification_status != VerificationStatus.VERIFIED


def test_module_c_exact_polynomial_invariants_and_rational_fallback() -> None:
    # Polynomial rotation x'=y, y'=-x: x^2+y^2 is an exact monomial-nullspace
    # invariant (symbolic identity), tagged CANDIDATE with derivation metadata.
    res = discover_invariants(
        {
            "system_type": "transition",
            "transitions": {"x": "y", "y": "-x"},
            "initial_state": {"x": 1, "y": 0},
            "max_degree": 3,
        }
    )
    exact = [c for c in res.candidates if c.metadata.get("kind") == "exact_monomial_nullspace"]
    assert exact, [c.metadata.get("kind") for c in res.candidates]
    assert all(c.verification_status == VerificationStatus.CANDIDATE for c in exact)
    assert all(isinstance(c.metadata.get("basis_size"), int) for c in exact)
    assert any("x**2" in c.canonical_form and "y**2" in c.canonical_form for c in exact)

    # Rational transition x -> 1/x is not polynomial: exact path abstains.
    fallback = discover_invariants(
        {
            "system_type": "transition",
            "transitions": {"x": "1/x"},
            "initial_state": {"x": 1},
            "max_degree": 2,
        }
    )
    assert all(
        c.metadata.get("kind") != "exact_monomial_nullspace" for c in fallback.candidates
    )


# ---------------------------------------------------------------------------
# Module D: Cross-Domain Analogy Engine
# ---------------------------------------------------------------------------


def test_module_d_isomorphism_homomorphism_superficial_and_claim_transfer() -> None:
    # Z_4 group <-> 4-cycle permutation matrix (EXACT_ISOMORPHISM, abelian holds in target)
    perm_4 = [[0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1], [1, 0, 0, 0]]
    iso_res = transfer_analogy(
        {
            "source": {"group_name": "Z_4"},
            "target": {"matrix": perm_4},
            "source_claim": "abelian",
        }
    )
    assert iso_res.classification == CLASS_EXACT_ISOMORPHISM
    assert len(iso_res.mapping) == 4
    assert iso_res.claim_transfer_status == VerificationStatus.CANDIDATE

    # Z_4 -> Z_2 non-trivial group homomorphism (not isomorphic since orders differ)
    hom_res = transfer_analogy(
        {
            "source": {"group_name": "Z_4"},
            "target": {"group_name": "Z_2"},
            "source_claim": "abelian",
        }
    )
    assert hom_res.classification == CLASS_HOMOMORPHISM
    assert hom_res.claim_transfer_status == VerificationStatus.CANDIDATE

    # False transfer: Z_4 is abelian, S_3 is NOT abelian -> claim REFUTED in target!
    ref_res = transfer_analogy(
        {
            "source": {"group_name": "Z_4"},
            "target": {"group_name": "S_3"},
            "source_claim": "abelian",
        }
    )
    assert ref_res.claim_transfer_status == VerificationStatus.REFUTED
    assert ref_res.verification_status == VerificationStatus.REFUTED

    # Non-isomorphic divergent domains -> HEURISTIC_ANALOGY or SUPERFICIAL_RESEMBLANCE
    weak_res = transfer_analogy(
        {
            "source": {"expression": "x + y"},
            "target": {"matrix": [[1, 2], [3, 4]]},
        }
    )
    assert weak_res.classification in (CLASS_HEURISTIC_ANALOGY, CLASS_SUPERFICIAL_RESEMBLANCE)
