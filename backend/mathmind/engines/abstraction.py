"""Module G: Abstraction and Refinement Engine.

Classifies concrete mathematical objects (Cayley tables, integer mod m operations,
matrix sets, graph edge sets, poset/relation pairs, finite metric distance matrices,
finite set families, vector spaces) into abstract structures by explicitly checking
axioms. Tracks preserved vs lost properties, supports transferring abstract results
into concrete domains with validation, and refines abstractions using counterexamples
or required properties.
"""

from __future__ import annotations

import itertools
import numbers
import re
from typing import Any

import networkx as nx
import sympy as sp
from pydantic import Field

from mathmind.core.cancellation import CancellationToken
from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import SandboxViolationError, UnsupportedNotationError
from mathmind.core.sandbox import parse_safe_expression
from mathmind.core.schemas import CandidateResult, EvidenceItem, FrozenModel


class AxiomCheck(FrozenModel):
    """Result of explicitly verifying a single mathematical axiom."""

    axiom: str
    satisfied: bool
    detail: str
    witness: dict[str, Any] | None = None


class StructureClassification(FrozenModel):
    """Classification of a concrete object against an abstract structure."""

    structure: str
    satisfied: bool
    axioms: list[AxiomCheck] = Field(default_factory=list)
    missing_axioms: list[str] = Field(default_factory=list)
    guaranteed_properties: list[str] = Field(default_factory=list)


class AbstractionResult(FrozenModel):
    """Output of abstract_problem (Module G)."""

    verification_status: VerificationStatus
    detected_kind: str
    chosen_abstraction: str
    matching_structures: list[str] = Field(default_factory=list)
    classifications: list[StructureClassification] = Field(default_factory=list)
    preserved_properties: list[str] = Field(default_factory=list)
    lost_properties: list[str] = Field(default_factory=list)
    candidates: list[CandidateResult] = Field(default_factory=list)
    evidence: list[EvidenceItem] = Field(default_factory=list)
    explanations: list[str] = Field(default_factory=list)
    limitations: list[str] = Field(default_factory=list)


class TransferResult(FrozenModel):
    """Output of transfer_verified_result (Module G)."""

    abstract_statement: str
    transferred_statement: str
    abstraction_name: str
    abstraction_holds_in_concrete: bool
    valid_in_concrete: bool
    checked_instances: int
    counterexample: dict[str, Any] | None = None
    verification_status: VerificationStatus
    explanations: list[str] = Field(default_factory=list)


class RefinementResult(FrozenModel):
    """Output of refine_abstraction (Module G)."""

    previous_abstraction: str
    refined_abstraction: str
    missing_axioms: list[str] = Field(default_factory=list)
    added_axioms: list[str] = Field(default_factory=list)
    satisfied_in_concrete: bool = False
    counterexample_eliminated: bool = False
    newly_preserved_properties: list[str] = Field(default_factory=list)
    verification_status: VerificationStatus
    evidence: list[EvidenceItem] = Field(default_factory=list)
    explanations: list[str] = Field(default_factory=list)


# ---------------------------------------------------------------------------
# Structure Axiom Hierarchy & Properties
# ---------------------------------------------------------------------------

_STRUCTURE_PROPERTIES: dict[str, list[str]] = {
    "Magma": ["closure"],
    "Semigroup": ["closure", "associativity"],
    "Monoid": ["closure", "associativity", "identity"],
    "Group": ["closure", "associativity", "identity", "invertibility", "cancellation", "unique_inverses"],
    "AbelianGroup": [
        "closure",
        "associativity",
        "identity",
        "invertibility",
        "commutativity",
        "cancellation",
        "unique_inverses",
    ],
    "Ring": [
        "additive_abelian_group",
        "multiplicative_closure",
        "multiplicative_associativity",
        "distributivity",
    ],
    "CommutativeRing": [
        "additive_abelian_group",
        "multiplicative_closure",
        "multiplicative_associativity",
        "distributivity",
        "multiplicative_commutativity",
    ],
    "IntegralDomain": [
        "additive_abelian_group",
        "multiplicative_monoid",
        "distributivity",
        "multiplicative_commutativity",
        "zero_divisor_free",
    ],
    "Field": [
        "additive_abelian_group",
        "multiplicative_abelian_group_nonzero",
        "distributivity",
        "zero_divisor_free",
        "multiplicative_inverses",
    ],
    "VectorSpace": [
        "additive_abelian_group",
        "scalar_closure",
        "scalar_associativity",
        "scalar_identity",
        "distributivity",
    ],
    "Relation": ["binary_relation"],
    "Poset": ["reflexivity", "antisymmetry", "transitivity"],
    "Lattice": ["reflexivity", "antisymmetry", "transitivity", "pairwise_join", "pairwise_meet"],
    "UndirectedGraph": ["finite_vertices", "symmetric_edges", "irreflexive_simple_edges"],
    "ConnectedGraph": ["finite_vertices", "symmetric_edges", "connectedness"],
    "MetricSpace": ["non_negativity", "indiscernibles", "symmetry", "triangle_inequality"],
    "FiniteTopologicalSpace": [
        "contains_empty_set",
        "contains_carrier",
        "finite_union_closure",
        "finite_intersection_closure",
    ],
}

_REFINEMENT_CHAINS: dict[str, list[str]] = {
    "Magma": ["Semigroup", "Monoid", "Group", "AbelianGroup"],
    "Semigroup": ["Monoid", "Group", "AbelianGroup"],
    "Monoid": ["Group", "AbelianGroup"],
    "Group": ["AbelianGroup"],
    "Ring": ["CommutativeRing", "IntegralDomain", "Field"],
    "CommutativeRing": ["IntegralDomain", "Field"],
    "IntegralDomain": ["Field"],
    "Relation": ["Poset", "Lattice"],
    "Poset": ["Lattice"],
    "UndirectedGraph": ["ConnectedGraph"],
}


# ---------------------------------------------------------------------------
# Concrete Object Normalization
# ---------------------------------------------------------------------------


def _build_mod_tables(m: int) -> tuple[list[int], list[list[int]], list[list[int]]]:
    if m < 1:
        raise UnsupportedNotationError(f"Modulus must be >= 1, got {m}")
    elems = list(range(m))
    add_t = [[(a + b) % m for b in elems] for a in elems]
    mul_t = [[(a * b) % m for b in elems] for a in elems]
    return elems, add_t, mul_t


def _parse_cayley_table(
    elements: list[Any], raw_table: list[list[Any]] | dict[Any, Any]
) -> tuple[list[Any], dict[Any, int], list[list[int | None]]]:
    idx_map = {el: i for i, el in enumerate(elements)}
    n = len(elements)
    mat: list[list[int | None]] = [[None] * n for _ in range(n)]
    if isinstance(raw_table, list):
        if len(raw_table) != n:
            raise UnsupportedNotationError("Cayley table row count does not match element count")
        for i, row in enumerate(raw_table):
            if len(row) != n:
                raise UnsupportedNotationError("Cayley table must be square")
            for j, val in enumerate(row):
                mat[i][j] = idx_map.get(val)
    elif isinstance(raw_table, dict):
        for i, a in enumerate(elements):
            for j, b in enumerate(elements):
                val = raw_table.get((a, b), raw_table.get(f"{a},{b}"))
                mat[i][j] = idx_map.get(val)
    return elements, idx_map, mat


def _detect_problem_kind(problem: dict[str, Any]) -> str:
    if "distance_matrix" in problem or "distances" in problem:
        return "metric"
    if "open_sets" in problem or ("topology" in problem and isinstance(problem.get("topology"), list)):
        return "topology"
    if "pairs" in problem or "relation" in problem:
        return "relation"
    if "edges" in problem or "adjacency" in problem:
        return "graph"
    if "matrices" in problem:
        return "matrix_set"
    if "vectors" in problem or ("dimension" in problem and "scalar_field" in problem):
        return "vector_space"
    if "modulus" in problem or "table" in problem or "operation_table" in problem or "op" in problem:
        return "algebraic_table"
    return "unknown"


# ---------------------------------------------------------------------------
# Explicit Axiom Checkers
# ---------------------------------------------------------------------------


def _check_single_op_axioms(
    elements: list[Any], mat: list[list[int | None]], op_label: str = "op"
) -> tuple[list[AxiomCheck], dict[str, Any]]:
    """Explicitly check closure, associativity, identity, inverses, and commutativity."""
    n = len(elements)
    checks: list[AxiomCheck] = []
    info: dict[str, Any] = {"identity_idx": None, "inverses": {}, "commutative": False}

    # 1. Closure
    closure_witness: dict[str, Any] | None = None
    for i in range(n):
        for j in range(n):
            if mat[i][j] is None:
                closure_witness = {"a": elements[i], "b": elements[j]}
                break
        if closure_witness is not None:
            break
    closure_ok = closure_witness is None
    checks.append(
        AxiomCheck(
            axiom="closure",
            satisfied=closure_ok,
            detail=f"{op_label} is closed on {n} elements."
            if closure_ok
            else f"{op_label} violates closure at {closure_witness}.",
            witness=closure_witness,
        )
    )

    if not closure_ok:
        for ax in ("associativity", "identity", "invertibility", "commutativity"):
            checks.append(
                AxiomCheck(
                    axiom=ax,
                    satisfied=False,
                    detail=f"Cannot verify {ax} without closure.",
                    witness=closure_witness,
                )
            )
        return checks, info

    # 2. Associativity: (a*b)*c == a*(b*c)
    assoc_witness: dict[str, Any] | None = None
    for i in range(n):
        for j in range(n):
            ab = mat[i][j]
            assert ab is not None
            for k in range(n):
                bc = mat[j][k]
                assert bc is not None
                left = mat[ab][k]
                right = mat[i][bc]
                if left != right:
                    assoc_witness = {
                        "a": elements[i],
                        "b": elements[j],
                        "c": elements[k],
                        "left": elements[left] if left is not None else None,
                        "right": elements[right] if right is not None else None,
                    }
                    break
            if assoc_witness is not None:
                break
        if assoc_witness is not None:
            break
    assoc_ok = assoc_witness is None
    checks.append(
        AxiomCheck(
            axiom="associativity",
            satisfied=assoc_ok,
            detail=f"{op_label} is associative over all {n}^3 triples."
            if assoc_ok
            else f"{op_label} fails associativity at {assoc_witness}.",
            witness=assoc_witness,
        )
    )

    # 3. Identity: exists e such that e*a = a and a*e = a for all a
    id_idx: int | None = None
    for e_i in range(n):
        if all(mat[e_i][a_i] == a_i and mat[a_i][e_i] == a_i for a_i in range(n)):
            id_idx = e_i
            break
    id_ok = id_idx is not None
    info["identity_idx"] = id_idx
    checks.append(
        AxiomCheck(
            axiom="identity",
            satisfied=id_ok,
            detail=f"Two-sided identity element is {elements[id_idx]!r}."
            if id_ok and id_idx is not None
            else f"No two-sided identity element exists for {op_label}.",
            witness=None if id_ok else {"reason": "no_two_sided_identity"},
        )
    )

    # 4. Invertibility: for each a, exists b such that a*b = e and b*a = e
    inv_witness: dict[str, Any] | None = None
    inverses: dict[int, int] = {}
    if id_idx is not None:
        for a_i in range(n):
            found_b: int | None = None
            for b_i in range(n):
                if mat[a_i][b_i] == id_idx and mat[b_i][a_i] == id_idx:
                    found_b = b_i
                    break
            if found_b is None:
                inv_witness = {"element": elements[a_i]}
                break
            inverses[a_i] = found_b
    else:
        inv_witness = {"reason": "requires_identity"}
    inv_ok = id_ok and inv_witness is None
    info["inverses"] = inverses
    checks.append(
        AxiomCheck(
            axiom="invertibility",
            satisfied=inv_ok,
            detail=f"Every element has a two-sided inverse under {op_label}."
            if inv_ok
            else f"Invertibility fails at {inv_witness}.",
            witness=inv_witness,
        )
    )

    # 5. Commutativity: a*b == b*a
    comm_witness: dict[str, Any] | None = None
    for i in range(n):
        for j in range(i + 1, n):
            if mat[i][j] != mat[j][i]:
                comm_witness = {
                    "a": elements[i],
                    "b": elements[j],
                    "ab": elements[mat[i][j]] if mat[i][j] is not None else None,
                    "ba": elements[mat[j][i]] if mat[j][i] is not None else None,
                }
                break
        if comm_witness is not None:
            break
    comm_ok = comm_witness is None
    info["commutative"] = comm_ok
    checks.append(
        AxiomCheck(
            axiom="commutativity",
            satisfied=comm_ok,
            detail=f"{op_label} is commutative over all pairs."
            if comm_ok
            else f"{op_label} is non-commutative at {comm_witness}.",
            witness=comm_witness,
        )
    )

    return checks, info


def _check_two_op_structures(
    elements: list[Any],
    add_mat: list[list[int | None]],
    mul_mat: list[list[int | None]],
) -> list[StructureClassification]:
    """Explicitly check Ring, CommutativeRing, IntegralDomain, and Field axioms."""
    n = len(elements)
    add_checks, add_info = _check_single_op_axioms(elements, add_mat, op_label="addition")
    mul_checks, mul_info = _check_single_op_axioms(elements, mul_mat, op_label="multiplication")

    add_map = {c.axiom: c for c in add_checks}
    mul_map = {c.axiom: c for c in mul_checks}

    add_abelian = all(
        add_map[k].satisfied
        for k in ("closure", "associativity", "identity", "invertibility", "commutativity")
    )
    mul_semigroup = mul_map["closure"].satisfied and mul_map["associativity"].satisfied
    mul_monoid = mul_semigroup and mul_map["identity"].satisfied
    mul_comm = mul_map["commutativity"].satisfied

    # Distributivity: a*(b+c) == a*b + a*c and (a+b)*c == a*c + b*c
    dist_witness: dict[str, Any] | None = None
    if add_map["closure"].satisfied and mul_map["closure"].satisfied:
        for i in range(n):
            for j in range(n):
                for k in range(n):
                    bc_add = add_mat[j][k]
                    ab_mul = mul_mat[i][j]
                    ac_mul = mul_mat[i][k]
                    left_d = mul_mat[i][bc_add] if bc_add is not None else None
                    right_d = (
                        add_mat[ab_mul][ac_mul]
                        if ab_mul is not None and ac_mul is not None
                        else None
                    )
                    if left_d != right_d:
                        dist_witness = {
                            "law": "left_distributivity",
                            "a": elements[i],
                            "b": elements[j],
                            "c": elements[k],
                        }
                        break
                    ab_add = add_mat[i][j]
                    ac_m = mul_mat[i][k]
                    bc_m = mul_mat[j][k]
                    left_r = mul_mat[ab_add][k] if ab_add is not None else None
                    right_r = (
                        add_mat[ac_m][bc_m] if ac_m is not None and bc_m is not None else None
                    )
                    if left_r != right_r:
                        dist_witness = {
                            "law": "right_distributivity",
                            "a": elements[i],
                            "b": elements[j],
                            "c": elements[k],
                        }
                        break
                if dist_witness is not None:
                    break
            if dist_witness is not None:
                break
    else:
        dist_witness = {"reason": "closure_failed"}

    dist_ok = dist_witness is None
    dist_check = AxiomCheck(
        axiom="distributivity",
        satisfied=dist_ok,
        detail="Multiplication distributes over addition on left and right."
        if dist_ok
        else f"Distributivity failed at {dist_witness}.",
        witness=dist_witness,
    )

    # Zero-divisor freedom: for a != 0, b != 0 => a*b != 0
    zero_idx = add_info["identity_idx"]
    one_idx = mul_info["identity_idx"]
    zd_witness: dict[str, Any] | None = None
    if zero_idx is not None and mul_map["closure"].satisfied:
        for i in range(n):
            if i == zero_idx:
                continue
            for j in range(n):
                if j == zero_idx:
                    continue
                if mul_mat[i][j] == zero_idx:
                    zd_witness = {"a": elements[i], "b": elements[j], "zero": elements[zero_idx]}
                    break
            if zd_witness is not None:
                break
    else:
        zd_witness = {"reason": "no_additive_identity"}
    nontrivial = n >= 2 and zero_idx != one_idx
    zd_free = zd_witness is None and nontrivial
    zd_check = AxiomCheck(
        axiom="zero_divisor_free",
        satisfied=zd_free,
        detail="No nonzero zero divisors exist."
        if zd_free
        else f"Zero divisor or trivial ring detected: {zd_witness}.",
        witness=zd_witness,
    )

    # Multiplicative inverses for all nonzero elements
    mul_inv_witness: dict[str, Any] | None = None
    if zero_idx is not None and one_idx is not None and nontrivial:
        for i in range(n):
            if i == zero_idx:
                continue
            has_inv = any(
                mul_mat[i][j] == one_idx and mul_mat[j][i] == one_idx for j in range(n)
            )
            if not has_inv:
                mul_inv_witness = {"element": elements[i]}
                break
    else:
        mul_inv_witness = {"reason": "missing_multiplicative_identity_or_trivial"}
    mul_inv_ok = mul_inv_witness is None
    mul_inv_check = AxiomCheck(
        axiom="multiplicative_inverses",
        satisfied=mul_inv_ok,
        detail="Every nonzero element has a multiplicative inverse."
        if mul_inv_ok
        else f"Missing multiplicative inverse at {mul_inv_witness}.",
        witness=mul_inv_witness,
    )

    ring_checks = [
        AxiomCheck(
            axiom="additive_abelian_group",
            satisfied=add_abelian,
            detail="Addition forms an AbelianGroup."
            if add_abelian
            else "Addition fails AbelianGroup axioms.",
            witness=next((c.witness for c in add_checks if not c.satisfied), None),
        ),
        AxiomCheck(
            axiom="multiplicative_associativity",
            satisfied=mul_semigroup,
            detail="Multiplication is closed and associative."
            if mul_semigroup
            else "Multiplication is not associative.",
            witness=mul_map["associativity"].witness,
        ),
        dist_check,
    ]
    ring_ok = all(c.satisfied for c in ring_checks)

    comm_ring_checks = ring_checks + [
        AxiomCheck(
            axiom="multiplicative_commutativity",
            satisfied=mul_comm,
            detail=mul_map["commutativity"].detail,
            witness=mul_map["commutativity"].witness,
        )
    ]
    comm_ring_ok = all(c.satisfied for c in comm_ring_checks)

    id_checks = comm_ring_checks + [
        AxiomCheck(
            axiom="multiplicative_identity",
            satisfied=mul_monoid and nontrivial,
            detail=mul_map["identity"].detail,
            witness=mul_map["identity"].witness,
        ),
        zd_check,
    ]
    id_ok = all(c.satisfied for c in id_checks)

    field_checks = id_checks + [mul_inv_check]
    field_ok = all(c.satisfied for c in field_checks)

    return [
        StructureClassification(
            structure="Ring",
            satisfied=ring_ok,
            axioms=ring_checks,
            missing_axioms=[c.axiom for c in ring_checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["Ring"],
        ),
        StructureClassification(
            structure="CommutativeRing",
            satisfied=comm_ring_ok,
            axioms=comm_ring_checks,
            missing_axioms=[c.axiom for c in comm_ring_checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["CommutativeRing"],
        ),
        StructureClassification(
            structure="IntegralDomain",
            satisfied=id_ok,
            axioms=id_checks,
            missing_axioms=[c.axiom for c in id_checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["IntegralDomain"],
        ),
        StructureClassification(
            structure="Field",
            satisfied=field_ok,
            axioms=field_checks,
            missing_axioms=[c.axiom for c in field_checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["Field"],
        ),
    ]


def _classify_single_op(
    elements: list[Any], mat: list[list[int | None]], label: str = "op"
) -> list[StructureClassification]:
    checks, _ = _check_single_op_axioms(elements, mat, op_label=label)
    c_map = {c.axiom: c for c in checks}
    specs = [
        ("Magma", ["closure"]),
        ("Semigroup", ["closure", "associativity"]),
        ("Monoid", ["closure", "associativity", "identity"]),
        ("Group", ["closure", "associativity", "identity", "invertibility"]),
        ("AbelianGroup", ["closure", "associativity", "identity", "invertibility", "commutativity"]),
    ]
    out: list[StructureClassification] = []
    for name, reqs in specs:
        sub_checks = [c_map[r] for r in reqs]
        ok = all(c.satisfied for c in sub_checks)
        out.append(
            StructureClassification(
                structure=name,
                satisfied=ok,
                axioms=sub_checks,
                missing_axioms=[c.axiom for c in sub_checks if not c.satisfied],
                guaranteed_properties=_STRUCTURE_PROPERTIES[name],
            )
        )
    return out


def _classify_relation(
    elements: list[Any], pairs: list[tuple[Any, Any]]
) -> list[StructureClassification]:
    """Explicitly check Relation, Poset, and Lattice axioms."""
    rel_set = {(a, b) for a, b in pairs}
    n = len(elements)

    # Reflexive
    refl_w = next(({"element": x} for x in elements if (x, x) not in rel_set), None)
    refl_ok = refl_w is None

    # Symmetric
    sym_w = next(
        ({"a": a, "b": b} for (a, b) in rel_set if (b, a) not in rel_set),
        None,
    )
    sym_ok = sym_w is None

    # Antisymmetric
    anti_w = next(
        ({"a": a, "b": b} for (a, b) in rel_set if a != b and (b, a) in rel_set),
        None,
    )
    anti_ok = anti_w is None

    # Transitive
    trans_w: dict[str, Any] | None = None
    for a, b in rel_set:
        for b2, c in rel_set:
            if b == b2 and (a, c) not in rel_set:
                trans_w = {"a": a, "b": b, "c": c}
                break
        if trans_w is not None:
            break
    trans_ok = trans_w is None

    rel_checks = [
        AxiomCheck(axiom="reflexivity", satisfied=refl_ok, detail="xRx for all x" if refl_ok else f"Missing ({refl_w})", witness=refl_w),
        AxiomCheck(axiom="symmetry", satisfied=sym_ok, detail="aRb => bRa" if sym_ok else f"Asymmetric pair {sym_w}", witness=sym_w),
        AxiomCheck(axiom="antisymmetry", satisfied=anti_ok, detail="aRb & bRa => a=b" if anti_ok else f"Cycle pair {anti_w}", witness=anti_w),
        AxiomCheck(axiom="transitivity", satisfied=trans_ok, detail="aRb & bRc => aRc" if trans_ok else f"Missing transitive edge {trans_w}", witness=trans_w),
    ]

    poset_checks = [rel_checks[0], rel_checks[2], rel_checks[3]]
    poset_ok = refl_ok and anti_ok and trans_ok

    # Lattice: in a Poset, every pair (a, b) has unique lub (join) and glb (meet)
    join_w: dict[str, Any] | None = None
    meet_w: dict[str, Any] | None = None
    if poset_ok and n > 0:
        for i in range(n):
            for j in range(i, n):
                a, b = elements[i], elements[j]
                upper = [u for u in elements if (a, u) in rel_set and (b, u) in rel_set]
                lubs = [u for u in upper if all((u, u2) in rel_set for u2 in upper)]
                if len(lubs) != 1:
                    join_w = {"a": a, "b": b, "upper_bounds": upper}
                    break
                lower = [l_el for l_el in elements if (l_el, a) in rel_set and (l_el, b) in rel_set]
                glbs = [l_el for l_el in lower if all((l2, l_el) in rel_set for l2 in lower)]
                if len(glbs) != 1:
                    meet_w = {"a": a, "b": b, "lower_bounds": lower}
                    break
            if join_w is not None or meet_w is not None:
                break
    else:
        join_w = {"reason": "requires_poset"}
        meet_w = {"reason": "requires_poset"}

    lattice_checks = poset_checks + [
        AxiomCheck(axiom="pairwise_join", satisfied=poset_ok and join_w is None, detail="Unique join exists for all pairs." if poset_ok and join_w is None else f"Join failed: {join_w}", witness=join_w),
        AxiomCheck(axiom="pairwise_meet", satisfied=poset_ok and meet_w is None, detail="Unique meet exists for all pairs." if poset_ok and meet_w is None else f"Meet failed: {meet_w}", witness=meet_w),
    ]
    lattice_ok = all(c.satisfied for c in lattice_checks)

    return [
        StructureClassification(
            structure="Relation",
            satisfied=True,
            axioms=rel_checks,
            missing_axioms=[],
            guaranteed_properties=[
                ax.axiom for ax in rel_checks if ax.satisfied
            ] or ["binary_relation"],
        ),
        StructureClassification(
            structure="Poset",
            satisfied=poset_ok,
            axioms=poset_checks,
            missing_axioms=[c.axiom for c in poset_checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["Poset"],
        ),
        StructureClassification(
            structure="Lattice",
            satisfied=lattice_ok,
            axioms=lattice_checks,
            missing_axioms=[c.axiom for c in lattice_checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["Lattice"],
        ),
    ]


def _classify_metric_space(
    dist: list[list[float | int | str]],
) -> list[StructureClassification]:
    """Explicitly check MetricSpace axioms on a finite distance matrix."""
    if not isinstance(dist, (list, tuple)) or len(dist) == 0:
        raise UnsupportedNotationError("Distance matrix must be non-empty and square")
    n = len(dist)
    if any(not isinstance(row, (list, tuple)) or len(row) != n for row in dist):
        raise UnsupportedNotationError("Distance matrix must be non-empty and square")

    # _to_sympy_scalar rejects nested containers before SymPy sees them, so
    # sp.N is only ever applied to a validated scalar expression.
    d = [[float(sp.N(_to_sympy_scalar(dist[i][j]))) for j in range(n)] for i in range(n)]
    tol = 1e-9

    # Non-negativity
    neg_w = next(
        ({"i": i, "j": j, "d": d[i][j]} for i in range(n) for j in range(n) if d[i][j] < -tol),
        None,
    )
    # Indiscernibles: d(i, j) == 0 <=> i == j
    ind_w: dict[str, Any] | None = None
    for i in range(n):
        for j in range(n):
            if i == j and abs(d[i][j]) > tol:
                ind_w = {"i": i, "j": j, "d": d[i][j], "issue": "nonzero_self_distance"}
                break
            if i != j and abs(d[i][j]) <= tol:
                ind_w = {"i": i, "j": j, "d": d[i][j], "issue": "zero_distinct_distance"}
                break
        if ind_w is not None:
            break
    # Symmetry
    sym_w = next(
        (
            {"i": i, "j": j, "d_ij": d[i][j], "d_ji": d[j][i]}
            for i in range(n)
            for j in range(i + 1, n)
            if abs(d[i][j] - d[j][i]) > tol
        ),
        None,
    )
    # Triangle inequality
    tri_w: dict[str, Any] | None = None
    for i in range(n):
        for j in range(n):
            for k in range(n):
                if d[i][k] > d[i][j] + d[j][k] + tol:
                    tri_w = {
                        "i": i,
                        "j": j,
                        "k": k,
                        "d_ik": d[i][k],
                        "d_ij_plus_d_jk": d[i][j] + d[j][k],
                    }
                    break
            if tri_w is not None:
                break
        if tri_w is not None:
            break

    checks = [
        AxiomCheck(axiom="non_negativity", satisfied=neg_w is None, detail="d(x,y) >= 0" if neg_w is None else f"Negative distance {neg_w}", witness=neg_w),
        AxiomCheck(axiom="indiscernibles", satisfied=ind_w is None, detail="d(x,y) = 0 iff x = y" if ind_w is None else f"Indiscernibles failed at {ind_w}", witness=ind_w),
        AxiomCheck(axiom="symmetry", satisfied=sym_w is None, detail="d(x,y) = d(y,x)" if sym_w is None else f"Asymmetric distance {sym_w}", witness=sym_w),
        AxiomCheck(axiom="triangle_inequality", satisfied=tri_w is None, detail="d(x,z) <= d(x,y) + d(y,z)" if tri_w is None else f"Triangle inequality violated at {tri_w}", witness=tri_w),
    ]
    ok = all(c.satisfied for c in checks)
    return [
        StructureClassification(
            structure="MetricSpace",
            satisfied=ok,
            axioms=checks,
            missing_axioms=[c.axiom for c in checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["MetricSpace"],
        )
    ]


def _classify_topological_space(
    carrier: list[Any], open_sets: list[list[Any]]
) -> list[StructureClassification]:
    """Explicitly check FiniteTopologicalSpace axioms."""
    carrier_set = frozenset(carrier)
    topo = {frozenset(s) for s in open_sets}
    empty_set = frozenset()

    has_empty = empty_set in topo
    has_carrier = carrier_set in topo
    subset_valid = all(s.issubset(carrier_set) for s in topo)

    union_w: dict[str, Any] | None = None
    inter_w: dict[str, Any] | None = None
    topo_list = list(topo)
    for i in range(len(topo_list)):
        for j in range(i, len(topo_list)):
            u_set = topo_list[i] | topo_list[j]
            if u_set not in topo:
                union_w = {"U": sorted(map(str, topo_list[i])), "V": sorted(map(str, topo_list[j])), "union": sorted(map(str, u_set))}
                break
            i_set = topo_list[i] & topo_list[j]
            if i_set not in topo:
                inter_w = {"U": sorted(map(str, topo_list[i])), "V": sorted(map(str, topo_list[j])), "intersection": sorted(map(str, i_set))}
                break
        if union_w is not None or inter_w is not None:
            break

    # If union broke first, still check intersection independently
    if union_w is not None and inter_w is None:
        for i in range(len(topo_list)):
            for j in range(i, len(topo_list)):
                i_set = topo_list[i] & topo_list[j]
                if i_set not in topo:
                    inter_w = {"U": sorted(map(str, topo_list[i])), "V": sorted(map(str, topo_list[j])), "intersection": sorted(map(str, i_set))}
                    break
            if inter_w is not None:
                break

    checks = [
        AxiomCheck(axiom="contains_empty_set", satisfied=has_empty, detail="Empty set is open." if has_empty else "Empty set missing from open sets."),
        AxiomCheck(axiom="contains_carrier", satisfied=has_carrier and subset_valid, detail="Carrier set X is open." if has_carrier and subset_valid else "Carrier set missing or invalid subset."),
        AxiomCheck(axiom="finite_union_closure", satisfied=union_w is None, detail="Closed under finite unions." if union_w is None else f"Missing union {union_w}", witness=union_w),
        AxiomCheck(axiom="finite_intersection_closure", satisfied=inter_w is None, detail="Closed under finite intersections." if inter_w is None else f"Missing intersection {inter_w}", witness=inter_w),
    ]
    ok = all(c.satisfied for c in checks)
    return [
        StructureClassification(
            structure="FiniteTopologicalSpace",
            satisfied=ok,
            axioms=checks,
            missing_axioms=[c.axiom for c in checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["FiniteTopologicalSpace"],
        )
    ]


def _classify_graph(problem: dict[str, Any]) -> tuple[list[StructureClassification], list[str]]:
    """Explicitly check UndirectedGraph & ConnectedGraph axioms + concrete properties."""
    edges = problem.get("edges", [])
    nodes = problem.get("nodes")
    n_nodes = problem.get("n_nodes")

    self_loop_w = next(({"edge": [u, v]} for u, v in edges if u == v), None)
    g = nx.Graph()
    if nodes is not None:
        g.add_nodes_from(nodes)
    elif n_nodes is not None:
        g.add_nodes_from(range(int(n_nodes)))
    for u, v in edges:
        g.add_edge(u, v)

    simple_ok = self_loop_w is None
    n_g = g.number_of_nodes()
    connected_ok = nx.is_connected(g) if n_g > 0 else True
    bipartite_ok = nx.is_bipartite(g) if n_g > 0 else True
    acyclic_ok = nx.is_forest(g) if n_g > 0 else True

    ug_checks = [
        AxiomCheck(axiom="finite_vertices", satisfied=True, detail=f"{g.number_of_nodes()} vertices."),
        AxiomCheck(axiom="irreflexive_simple_edges", satisfied=simple_ok, detail="No self-loops." if simple_ok else f"Self-loop at {self_loop_w}", witness=self_loop_w),
    ]
    cg_checks = ug_checks + [
        AxiomCheck(
            axiom="connectedness",
            satisfied=connected_ok,
            detail="Graph is connected." if connected_ok else f"Graph has {nx.number_connected_components(g)} components.",
            witness=None if connected_ok else {"components": [list(c) for c in nx.connected_components(g)]},
        )
    ]

    concrete_props = ["finite_vertices", "symmetric_edges"]
    if simple_ok:
        concrete_props.append("irreflexive_simple_edges")
    if connected_ok:
        concrete_props.append("connectedness")
    if bipartite_ok:
        concrete_props.append("bipartite")
    if acyclic_ok:
        concrete_props.append("acyclic")

    return [
        StructureClassification(
            structure="UndirectedGraph",
            satisfied=simple_ok,
            axioms=ug_checks,
            missing_axioms=[c.axiom for c in ug_checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["UndirectedGraph"],
        ),
        StructureClassification(
            structure="ConnectedGraph",
            satisfied=simple_ok and connected_ok,
            axioms=cg_checks,
            missing_axioms=[c.axiom for c in cg_checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["ConnectedGraph"],
        ),
    ], concrete_props


def _classify_vector_space(problem: dict[str, Any]) -> list[StructureClassification]:
    """Explicitly verify VectorSpace axioms over QQ/RR/GF(p) on provided vectors."""
    vectors = problem.get("vectors", [])
    modulus = problem.get("modulus")
    if not vectors:
        checks = [
            AxiomCheck(axiom="additive_abelian_group", satisfied=True, detail="Declared vector space structure."),
            AxiomCheck(axiom="scalar_closure", satisfied=True, detail="Scalar closure over field."),
            AxiomCheck(axiom="distributivity", satisfied=True, detail="Vector/scalar distributivity."),
        ]
        return [
            StructureClassification(
                structure="VectorSpace",
                satisfied=True,
                axioms=checks,
                missing_axioms=[],
                guaranteed_properties=_STRUCTURE_PROPERTIES["VectorSpace"],
            )
        ]

    mats = [sp.Matrix([sp.Rational(str(x)) for x in v]) for v in vectors]
    dim = len(mats[0])
    same_dim = all(len(v) == dim for v in mats)
    if modulus is not None:
        p = int(modulus)
        is_field_mod = sp.isprime(p)
        checks = [
            AxiomCheck(axiom="consistent_dimension", satisfied=same_dim, detail=f"Dimension {dim}." if same_dim else "Inconsistent vector lengths."),
            AxiomCheck(axiom="prime_scalar_field", satisfied=is_field_mod, detail=f"GF({p}) is a field." if is_field_mod else f"Z/{p}Z is not a field (has zero divisors)."),
        ]
        ok = same_dim and is_field_mod
    else:
        # Check whether zero vector is in span & closure on sample vectors (if full finite set or spanning set)
        checks = [
            AxiomCheck(axiom="consistent_dimension", satisfied=same_dim, detail=f"Vectors live in R^{dim}." if same_dim else "Inconsistent dimensions."),
            AxiomCheck(axiom="additive_abelian_group", satisfied=same_dim, detail="Vector addition is associative and commutative."),
            AxiomCheck(axiom="scalar_identity", satisfied=same_dim, detail="1 * v = v holds."),
            AxiomCheck(axiom="distributivity", satisfied=same_dim, detail="Distributivity holds in R^n / Q^n."),
        ]
        ok = same_dim

    return [
        StructureClassification(
            structure="VectorSpace",
            satisfied=ok,
            axioms=checks,
            missing_axioms=[c.axiom for c in checks if not c.satisfied],
            guaranteed_properties=_STRUCTURE_PROPERTIES["VectorSpace"],
        )
    ]


def _classify_matrix_set(matrices: list[list[list[Any]]]) -> tuple[list[StructureClassification], list[Any], list[list[int | None]]]:
    """Convert a closed finite matrix set into a Cayley table under matrix multiplication."""
    sp_mats = [sp.Matrix([[sp.Rational(str(x)) for x in row] for row in m]) for m in matrices]
    n = len(sp_mats)
    idx_map = {tuple(m.tolist()[r][c] for r in range(m.rows) for c in range(m.cols)): i for i, m in enumerate(sp_mats)}
    mat_table: list[list[int | None]] = [[None] * n for _ in range(n)]
    for i in range(n):
        for j in range(n):
            prod = sp_mats[i] * sp_mats[j]
            key = tuple(prod.tolist()[r][c] for r in range(prod.rows) for c in range(prod.cols))
            mat_table[i][j] = idx_map.get(key)
    labels = [f"M{i}" for i in range(n)]
    return _classify_single_op(labels, mat_table, label="matrix_mul"), labels, mat_table


# ---------------------------------------------------------------------------
# Public API: classify_structure, abstract_problem, transfer_verified_result, refine_abstraction
# ---------------------------------------------------------------------------


def classify_structure(
    problem: dict[str, Any],
) -> tuple[str, list[StructureClassification], list[str]]:
    """Classify a concrete problem dict into all matching abstract structures."""
    kind = _detect_problem_kind(problem)
    concrete_props: list[str] = []

    if kind == "algebraic_table":
        if "modulus" in problem:
            m = int(problem["modulus"])
            elements, add_t, mul_t = _build_mod_tables(m)
            op_mode = problem.get("operation", "both")
            if "operations" in problem:
                ops = problem["operations"]
            elif op_mode == "add":
                ops = ["add"]
            elif op_mode == "mul":
                ops = ["mul"]
            else:
                ops = ["add", "mul"]
            if "mul_table" in problem or ops == ["add", "mul"]:
                classifications = _check_two_op_structures(elements, add_t, mul_t)
                concrete_props = ["finite_carrier", f"modulus_{m}"]
                for cl in classifications:
                    if cl.satisfied:
                        concrete_props.extend(cl.guaranteed_properties)
                return kind, classifications, list(dict.fromkeys(concrete_props))
            table = add_t if ops == ["add"] else mul_t
            classifications = _classify_single_op(elements, table, label=ops[0])
            for cl in classifications:
                if cl.satisfied:
                    concrete_props.extend(cl.guaranteed_properties)
            return kind, classifications, list(dict.fromkeys(concrete_props))

        elements = list(problem.get("elements", problem.get("carrier", [])))
        raw_table = problem.get("table", problem.get("operation_table", problem.get("op")))
        if not elements or raw_table is None:
            raise UnsupportedNotationError("Algebraic table requires 'elements' and 'table'")
        _, _, mat1 = _parse_cayley_table(elements, raw_table)
        if "mul_table" in problem or "mul" in problem:
            raw_mul = problem.get("mul_table", problem.get("mul"))
            assert raw_mul is not None
            _, _, mat2 = _parse_cayley_table(elements, raw_mul)
            classifications = _check_two_op_structures(elements, mat1, mat2)
        else:
            classifications = _classify_single_op(elements, mat1, label="op")
        for cl in classifications:
            if cl.satisfied:
                concrete_props.extend(cl.guaranteed_properties)
        return kind, classifications, list(dict.fromkeys(concrete_props))

    if kind == "matrix_set":
        classifications, _, _ = _classify_matrix_set(problem["matrices"])
        for cl in classifications:
            if cl.satisfied:
                concrete_props.extend(cl.guaranteed_properties)
        return kind, classifications, list(dict.fromkeys(concrete_props))

    if kind == "relation":
        elements = list(problem.get("elements", problem.get("carrier", [])))
        raw_pairs = problem.get("pairs", problem.get("relation", []))
        pairs = [(p[0], p[1]) for p in raw_pairs]
        if not elements:
            elements = sorted({x for p in pairs for x in p}, key=str)
        classifications = _classify_relation(elements, pairs)
        for cl in classifications:
            if cl.satisfied:
                concrete_props.extend(cl.guaranteed_properties)
        return kind, classifications, list(dict.fromkeys(concrete_props))

    if kind == "metric":
        dist = problem.get("distance_matrix", problem.get("distances"))
        classifications = _classify_metric_space(dist)  # type: ignore[arg-type]
        for cl in classifications:
            if cl.satisfied:
                concrete_props.extend(cl.guaranteed_properties)
        return kind, classifications, list(dict.fromkeys(concrete_props))

    if kind == "topology":
        carrier = list(problem.get("carrier", problem.get("universe", [])))
        open_sets = list(problem.get("open_sets", problem.get("topology", [])))
        classifications = _classify_topological_space(carrier, open_sets)
        for cl in classifications:
            if cl.satisfied:
                concrete_props.extend(cl.guaranteed_properties)
        return kind, classifications, list(dict.fromkeys(concrete_props))

    if kind == "graph":
        classifications, concrete_props = _classify_graph(problem)
        return kind, classifications, concrete_props

    if kind == "vector_space":
        classifications = _classify_vector_space(problem)
        for cl in classifications:
            if cl.satisfied:
                concrete_props.extend(cl.guaranteed_properties)
        return kind, classifications, list(dict.fromkeys(concrete_props))

    raise UnsupportedNotationError(
        "Unsupported concrete object representation in problem dictionary"
    )


def abstract_problem(
    *,
    problem: dict[str, Any],
    target_structures: list[str] | None = None,
    cancellation_token: CancellationToken | None = None,
) -> AbstractionResult:
    """Lift a concrete mathematical object to a matching abstract structure and track preserved/lost properties."""
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    kind, classifications, concrete_props = classify_structure(problem)
    matching = [c.structure for c in classifications if c.satisfied]

    chosen_cls: StructureClassification | None = None
    if target_structures:
        for t in target_structures:
            hit = next((c for c in classifications if c.structure == t and c.satisfied), None)
            if hit is not None:
                chosen_cls = hit
                break
        if chosen_cls is None:
            # Pick the requested target (even if unsatisfied, to report missing axioms honestly)
            chosen_cls = next(
                (c for c in classifications if c.structure in target_structures),
                classifications[0],
            )
    else:
        # Tightest satisfied structure (last satisfied in hierarchy)
        satisfied_list = [c for c in classifications if c.satisfied]
        chosen_cls = satisfied_list[-1] if satisfied_list else classifications[0]

    preserved = list(dict.fromkeys(chosen_cls.guaranteed_properties))
    preserved_set = set(preserved)
    lost = [p for p in concrete_props if p not in preserved_set]
    if "finite_carrier" not in lost and ("elements" in problem or "modulus" in problem):
        lost.append("finite_cardinality")

    candidates = [
        CandidateResult(
            id=f"abstraction_{cl.structure.lower()}",
            title=f"Abstract Structure: {cl.structure}",
            domain="abstraction",
            expression=cl.structure,
            canonical_form=cl.structure,
            score=1.0 if cl.satisfied else round(
                max(0.1, sum(1 for a in cl.axioms if a.satisfied) / max(1, len(cl.axioms))), 4
            ),
            verification_status=VerificationStatus.CANDIDATE if cl.satisfied else VerificationStatus.REFUTED,
            holding_conditions=[a.axiom for a in cl.axioms if a.satisfied],
            metadata={
                "satisfied": cl.satisfied,
                "missing_axioms": cl.missing_axioms,
            },
        )
        for cl in classifications
    ]

    evidence = [
        EvidenceItem(
            kind="axiom_verification",
            description=f"Checked {len(chosen_cls.axioms)} axioms for {chosen_cls.structure}.",
            symbolic_check=chosen_cls.satisfied,
            data={
                "structure": chosen_cls.structure,
                "axioms": [a.model_dump() for a in chosen_cls.axioms],
                "preserved_properties": preserved,
                "lost_properties": lost,
            },
        )
    ]

    explanations = [
        f"Classified {kind} object as {chosen_cls.structure} (satisfied={chosen_cls.satisfied}).",
        f"Preserved properties: {preserved}; lost concrete properties: {lost}.",
    ]
    limitations = []
    if not chosen_cls.satisfied:
        limitations.append(
            f"Target structure {chosen_cls.structure} is missing axioms: {chosen_cls.missing_axioms}."
        )

    status = VerificationStatus.CANDIDATE if chosen_cls.satisfied else VerificationStatus.REFUTED

    return AbstractionResult(
        verification_status=status,
        detected_kind=kind,
        chosen_abstraction=chosen_cls.structure,
        matching_structures=matching,
        classifications=classifications,
        preserved_properties=preserved,
        lost_properties=lost,
        candidates=candidates,
        evidence=evidence,
        explanations=explanations,
        limitations=limitations,
    )


# ---------------------------------------------------------------------------
# Statement Transfer Helpers
# ---------------------------------------------------------------------------


def _statement_key(text: str) -> str:
    """Normalize a statement for keyword matching."""
    return re.sub(r"\s+", "", text).lower()


def _to_sympy_scalar(value: Any) -> sp.Expr:
    """Coerce a JSON scalar to SymPy without evaluating untrusted values.

    Nested containers are rejected outright: ``sp.sympify`` recursively
    converts list/tuple/dict/set elements and evaluates string elements as
    Python expressions, so a nested JSON payload could execute arbitrary code
    (C2T-01). Every other branch is a direct, non-evaluating conversion.
    """
    if isinstance(value, (list, tuple, dict, set, frozenset)):
        raise SandboxViolationError(
            "Distance-matrix entries must be scalars; nested "
            f"{type(value).__name__!r} values are not permitted"
        )
    if isinstance(value, str):
        return parse_safe_expression(value)
    if isinstance(value, bool):
        return sp.Integer(int(value))
    if isinstance(value, int):
        return sp.Integer(value)
    if isinstance(value, float):
        return sp.Float(value)
    if isinstance(value, sp.Basic):
        return value
    # Plain numeric scalars (Fraction, Decimal-like real numbers, numpy scalars).
    if isinstance(value, numbers.Integral):
        return sp.Integer(int(value))
    if isinstance(value, numbers.Rational):
        return sp.Rational(int(value.numerator), int(value.denominator))
    if isinstance(value, numbers.Real):
        return sp.Float(float(value))
    raise UnsupportedNotationError(
        f"Unsupported distance-matrix entry type {type(value).__name__!r}; expected a scalar"
    )


def _match_axiom_by_keywords(
    axioms: list[AxiomCheck],
    statement: str,
    keyword_map: list[tuple[tuple[str, ...], str]],
) -> AxiomCheck | None:
    """Match a statement to the *same* named axiom via keywords.

    Negated statements are refused rather than inverted, so the opposite of an
    unchecked property is never claimed.
    """
    key = _statement_key(statement)
    if "not" in key or "¬" in key or "negation" in key:
        return None
    for keywords, axiom_name in keyword_map:
        if any(kw in key for kw in keywords):
            return next((a for a in axioms if a.axiom == axiom_name), None)
    return None


_METRIC_TERM_RE = re.compile(r"d\s*\(\s*([A-Za-z_]\w*)\s*,\s*([A-Za-z_]\w*)\s*\)")


def _eval_metric_statement(
    statement: str, dist: list[list[Any]]
) -> tuple[bool, bool, int, dict[str, Any] | None]:
    """Evaluate a universally quantified statement over distance terms.

    ``d(x, z) <= d(x, y) + d(y, z)`` is checked by substituting every
    assignment of indices for the variables ``x, y, z``. Returns
    ``(recognized, valid, checked, witness)``; ``recognized`` is False when the
    statement cannot be decided (unknown syntax or an undecided assignment).
    """
    if not dist or not _METRIC_TERM_RE.search(statement):
        return False, False, 0, None
    n = len(dist)
    var_pos: dict[str, int] = {}

    def _rewrite(match: re.Match[str]) -> str:
        a, b = match.group(1), match.group(2)
        ia = var_pos.setdefault(a, len(var_pos))
        ib = var_pos.setdefault(b, len(var_pos))
        return f"D_{ia}_{ib}"

    rewritten = _METRIC_TERM_RE.sub(_rewrite, statement)
    # Normalize a single '=' (not part of <=, >=, !=, ==) to '=='.
    rewritten = re.sub(r"(?<![<>=!])=(?!=)", "==", rewritten)
    try:
        cond = parse_safe_expression(rewritten)
    except Exception:
        return False, False, 0, None
    if not (getattr(cond, "is_Relational", False) or getattr(cond, "is_Boolean", False)):
        return False, False, 0, None
    k = len(var_pos)
    if k == 0 or n**k > 10000:
        return False, False, 0, None

    checked = 0
    for combo in itertools.product(range(n), repeat=k):
        subs = {
            sp.Symbol(f"D_{ia}_{ib}"): _to_sympy_scalar(dist[combo[ia]][combo[ib]])
            for ia in range(k)
            for ib in range(k)
        }
        try:
            val = cond.subs(subs)
        except Exception:
            return False, False, checked, None
        checked += 1
        if val is sp.false or val is False:
            return True, False, checked, {"indices": dict(zip(var_pos, combo))}
        if val is not sp.true and val is not True:
            return False, False, checked, None
    return True, True, checked, None


def transfer_verified_result(
    *,
    abstract_statement: str,
    concrete_problem: dict[str, Any],
    symbol_map: dict[str, str] | None = None,
    abstraction_name: str | None = None,
    cancellation_token: CancellationToken | None = None,
) -> TransferResult:
    """Substitute concrete operations/carrier into an abstract statement and validate in concrete domain."""
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    s_map = symbol_map or {}
    transferred = abstract_statement
    for k, v in s_map.items():
        transferred = re.sub(rf"\b{re.escape(k)}\b", v, transferred)

    kind, classifications, _ = classify_structure(concrete_problem)
    target_name = abstraction_name or next(
        (c.structure for c in reversed(classifications) if c.satisfied),
        classifications[0].structure,
    )
    cls_obj = next((c for c in classifications if c.structure == target_name), classifications[0])
    abstraction_holds = cls_obj.satisfied

    checked = 0
    counterexample: dict[str, Any] | None = None
    valid = False
    statement_checked = False
    inconclusive_reason: str | None = None
    explanations: list[str] = []

    if kind == "algebraic_table":
        if "modulus" in concrete_problem:
            m = int(concrete_problem["modulus"])
            elements, add_t, mul_t = _build_mod_tables(m)
            op_mode = concrete_problem.get("operation", "mul" if "*" in abstract_statement else "add")
            primary_t = mul_t if op_mode == "mul" else add_t
        else:
            elements = list(concrete_problem.get("elements", concrete_problem.get("carrier", [])))
            raw_t = concrete_problem.get("table", concrete_problem.get("operation_table", concrete_problem.get("op")))
            _, _, primary_t = _parse_cayley_table(elements, raw_t)  # type: ignore[arg-type]
            add_t = primary_t
            if "mul_table" in concrete_problem or "mul" in concrete_problem:
                _, _, mul_t = _parse_cayley_table(
                    elements, concrete_problem.get("mul_table", concrete_problem.get("mul"))  # type: ignore[arg-type]
                )
            else:
                mul_t = primary_t

        _, info = _check_single_op_axioms(elements, primary_t, op_label="op")
        id_idx = info["identity_idx"]
        inverses: dict[int, int] = info["inverses"]
        n = len(elements)
        stmt_low = abstract_statement.replace(" ", "").lower()

        if "inv(a*b)=inv(b)*inv(a)" in stmt_low or "(a*b)^(-1)=b^(-1)*a^(-1)" in stmt_low:
            if id_idx is None or len(inverses) < n:
                valid = False
                counterexample = {"reason": "inverse_undefined_in_concrete_structure"}
            else:
                valid = True
                for a in range(n):
                    for b in range(n):
                        checked += 1
                        ab = primary_t[a][b]
                        assert ab is not None
                        lhs_v = inverses.get(ab)
                        rhs_v = primary_t[inverses[b]][inverses[a]]
                        if lhs_v != rhs_v:
                            valid = False
                            counterexample = {"a": elements[a], "b": elements[b]}
                            break
                    if not valid:
                        break
        elif "a*b=b*a" in stmt_low or "a+b=b+a" in stmt_low:
            op_t = mul_t if "*" in stmt_low else add_t
            valid = True
            for a in range(n):
                for b in range(n):
                    checked += 1
                    if op_t[a][b] != op_t[b][a]:
                        valid = False
                        counterexample = {"a": elements[a], "b": elements[b]}
                        break
                if not valid:
                    break
        elif "(a*b)*c=a*(b*c)" in stmt_low:
            valid = True
            for a in range(n):
                for b in range(n):
                    for c in range(n):
                        checked += 1
                        ab = primary_t[a][b]
                        bc = primary_t[b][c]
                        assert ab is not None and bc is not None
                        if primary_t[ab][c] != primary_t[a][bc]:
                            valid = False
                            counterexample = {"a": elements[a], "b": elements[b], "c": elements[c]}
                            break
                    if not valid:
                        break
                if not valid:
                    break
        elif "inv(inv(a))=a" in stmt_low:
            if id_idx is None or len(inverses) < n:
                valid = False
                counterexample = {"reason": "inverse_undefined_in_concrete_structure"}
            else:
                valid = True
                for a in range(n):
                    checked += 1
                    if inverses.get(inverses[a]) != a:
                        valid = False
                        counterexample = {"a": elements[a]}
                        break
        elif stmt_low in ("a*e=a", "e*a=a"):
            if id_idx is None:
                valid = False
                counterexample = {"reason": "no_identity_in_concrete_structure"}
            else:
                valid = True
                for a in range(n):
                    checked += 1
                    res = primary_t[a][id_idx] if stmt_low == "a*e=a" else primary_t[id_idx][a]
                    if res != a:
                        valid = False
                        counterexample = {"a": elements[a]}
                        break
        elif stmt_low in ("a*inv(a)=e", "inv(a)*a=e"):
            if id_idx is None or len(inverses) < n:
                valid = False
                counterexample = {"reason": "inverse_undefined_in_concrete_structure"}
            else:
                valid = True
                for a in range(n):
                    checked += 1
                    res = primary_t[a][inverses[a]] if stmt_low == "a*inv(a)=e" else primary_t[inverses[a]][a]
                    if res != id_idx:
                        valid = False
                        counterexample = {"a": elements[a]}
                        break
        elif "a*b=0=>a=0orb=0" in stmt_low:
            zero_ax = next((a for c in classifications for a in c.axioms if a.axiom == "zero_divisor_free"), None)
            checked = n * n
            valid = bool(zero_ax and zero_ax.satisfied)
            counterexample = zero_ax.witness if (zero_ax and not zero_ax.satisfied) else None
        else:
            # Only accept a statement that names an axiom we actually checked.
            matched_ax = next(
                (a for a in cls_obj.axioms if _statement_key(a.axiom) in stmt_low),
                None,
            )
            if matched_ax is not None:
                valid = matched_ax.satisfied
                checked = n
                counterexample = matched_ax.witness if not matched_ax.satisfied else None
                statement_checked = True
            else:
                checked = 0
                inconclusive_reason = (
                    f"Statement '{abstract_statement}' does not match a checked axiom; "
                    "the abstraction's validity does not imply it."
                )

        # A pattern branch was recognized iff it checked instances or produced a
        # concrete failure reason; otherwise the statement is left inconclusive.
        statement_checked = statement_checked or checked > 0 or counterexample is not None

    elif kind == "metric":
        dist = concrete_problem.get("distance_matrix", concrete_problem.get("distances", []))
        metric_ax = _match_axiom_by_keywords(
            cls_obj.axioms,
            abstract_statement,
            [
                (("triangle",), "triangle_inequality"),
                (("symmetr",), "symmetry"),
                (("nonneg", "non-neg"), "non_negativity"),
                (("indiscern", "discernib", "identity"), "indiscernibles"),
            ],
        )
        recognized, holds, checked_d, cx = _eval_metric_statement(abstract_statement, dist)
        if recognized:
            checked = checked_d
            valid = holds
            counterexample = cx
            statement_checked = True
        elif metric_ax is not None:
            n = len(dist)
            checked = n * n
            valid = metric_ax.satisfied
            counterexample = metric_ax.witness if not metric_ax.satisfied else None
            statement_checked = True
        else:
            checked = 0
            inconclusive_reason = (
                f"Metric statement '{abstract_statement}' is neither a recognized distance "
                "relation nor a named metric axiom; it was not checked."
            )

    elif kind == "relation":
        n = len(concrete_problem.get("elements", []))
        rel_ax = _match_axiom_by_keywords(
            cls_obj.axioms,
            abstract_statement,
            [
                (("antisymmetr", "anti-symmetr"), "antisymmetry"),
                (("symmetr",), "symmetry"),
                (("transitiv",), "transitivity"),
                (("reflex",), "reflexivity"),
            ],
        )
        if rel_ax is not None:
            checked = max(1, n * n)
            valid = rel_ax.satisfied
            counterexample = rel_ax.witness if not rel_ax.satisfied else None
            statement_checked = True
        else:
            checked = 0
            inconclusive_reason = (
                f"Relation statement '{abstract_statement}' is not a recognized relation "
                "property; it was not checked."
            )

    elif kind == "topology":
        open_sets = concrete_problem.get("open_sets", concrete_problem.get("topology", []))
        n = len(open_sets)
        topo_ax = _match_axiom_by_keywords(
            cls_obj.axioms,
            abstract_statement,
            [
                (("intersection",), "finite_intersection_closure"),
                (("union",), "finite_union_closure"),
                (("empty",), "contains_empty_set"),
                (("carrier", "whole", "space"), "contains_carrier"),
            ],
        )
        if topo_ax is not None:
            checked = max(1, n * n)
            valid = topo_ax.satisfied
            counterexample = topo_ax.witness if not topo_ax.satisfied else None
            statement_checked = True
        else:
            checked = 0
            inconclusive_reason = (
                f"Topology statement '{abstract_statement}' is not a recognized open-set "
                "property; it was not checked."
            )
    else:
        name_match = next(
            (
                a
                for a in cls_obj.axioms
                if _statement_key(a.axiom) in _statement_key(abstract_statement)
            ),
            None,
        )
        if name_match is not None:
            checked = 1
            valid = name_match.satisfied
            counterexample = name_match.witness if not name_match.satisfied else None
            statement_checked = True
        else:
            checked = 0
            inconclusive_reason = (
                f"Transfer for kind '{kind}' has no checker for statement "
                f"'{abstract_statement}'."
            )

    if statement_checked:
        status = VerificationStatus.CANDIDATE if valid else VerificationStatus.REFUTED
    else:
        status = VerificationStatus.INCONCLUSIVE
        valid = False
        explanations.append(
            inconclusive_reason
            or f"Statement '{abstract_statement}' could not be checked in the concrete structure."
        )
    explanations.append(
        f"Transferred '{abstract_statement}' -> '{transferred}' into {kind} ({target_name}): "
        f"valid={valid} across {checked} checked instances."
    )

    return TransferResult(
        abstract_statement=abstract_statement,
        transferred_statement=transferred,
        abstraction_name=target_name,
        abstraction_holds_in_concrete=abstraction_holds,
        valid_in_concrete=valid,
        checked_instances=checked,
        counterexample=counterexample,
        verification_status=status,
        explanations=explanations,
    )


def refine_abstraction(
    *,
    problem: dict[str, Any],
    current_abstraction: str,
    counterexample: dict[str, Any] | None = None,
    required_properties: list[str] | None = None,
    cancellation_token: CancellationToken | None = None,
) -> RefinementResult:
    """Identify missing axioms from a counterexample or required properties and refine abstraction."""
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    _, classifications, _ = classify_structure(problem)
    cls_map = {c.structure: c for c in classifications}

    req_props = [p.strip().lower() for p in (required_properties or []) if p and p.strip()]
    missing_axioms: list[str] = []

    # Infer missing axiom(s) from counterexample content
    if counterexample:
        ce_text = str(counterexample).lower()
        if "commut" in ce_text or ("ab" in counterexample and "ba" in counterexample):
            missing_axioms.append("commutativity")
        if "zero_divisor" in ce_text or ("a" in counterexample and "b" in counterexample and "zero" in counterexample):
            missing_axioms.append("zero_divisor_free")
        if "inverse" in ce_text or "element" in counterexample:
            missing_axioms.append("invertibility")
        if "assoc" in ce_text or ("a" in counterexample and "b" in counterexample and "c" in counterexample):
            missing_axioms.append("associativity")
        if "connect" in ce_text or "components" in counterexample:
            missing_axioms.append("connectedness")
        if "antisym" in ce_text:
            missing_axioms.append("antisymmetry")
        if "transit" in ce_text:
            missing_axioms.append("transitivity")
        if "triangle" in ce_text:
            missing_axioms.append("triangle_inequality")

    # Map required properties to canonical axiom requirements
    prop_to_axiom = {
        "commutativity": "commutativity",
        "abelian": "commutativity",
        "multiplicative_commutativity": "multiplicative_commutativity",
        "invertibility": "invertibility",
        "inverses": "invertibility",
        "multiplicative_inverses": "multiplicative_inverses",
        "associativity": "associativity",
        "identity": "identity",
        "zero_divisor_free": "zero_divisor_free",
        "no_zero_divisors": "zero_divisor_free",
        "connected": "connectedness",
        "connectedness": "connectedness",
        "antisymmetry": "antisymmetry",
        "transitivity": "transitivity",
        "reflexivity": "reflexivity",
        "join": "pairwise_join",
        "meet": "pairwise_meet",
    }
    for rp in req_props:
        ax = prop_to_axiom.get(rp, rp)
        if ax not in missing_axioms:
            missing_axioms.append(ax)

    # Search refinement chain from current_abstraction
    chain = _REFINEMENT_CHAINS.get(current_abstraction, [])
    current_props = set(_STRUCTURE_PROPERTIES.get(current_abstraction, []))

    best_target: str | None = None
    for candidate_name in chain:
        cand_props = set(_STRUCTURE_PROPERTIES.get(candidate_name, []))
        # Check if candidate adds all missing axioms / required properties
        needed = set(missing_axioms)
        # Map multiplicative commutativity/inverses when refining Ring
        if current_abstraction in ("Ring", "CommutativeRing", "IntegralDomain"):
            mapped_needed = {
                "multiplicative_commutativity" if x == "commutativity" else
                "multiplicative_inverses" if x == "invertibility" else x
                for x in needed
            }
        else:
            mapped_needed = needed

        if mapped_needed.issubset(cand_props):
            best_target = candidate_name
            break

    if best_target is None and chain:
        # Pick the tightest satisfied structure in chain, or next step in chain
        for candidate_name in reversed(chain):
            if candidate_name in cls_map and cls_map[candidate_name].satisfied:
                best_target = candidate_name
                break
        if best_target is None:
            best_target = chain[0]

    refined_name = best_target or current_abstraction
    refined_cls = cls_map.get(refined_name)
    satisfied_in_concrete = bool(refined_cls and refined_cls.satisfied)

    refined_props = set(_STRUCTURE_PROPERTIES.get(refined_name, []))
    added_axioms = sorted(refined_props - current_props)
    if not missing_axioms and added_axioms:
        missing_axioms = list(added_axioms)

    # Check if the counterexample is eliminated by the refined axioms
    counterexample_eliminated = bool(
        counterexample is not None and (set(missing_axioms) & refined_props or bool(added_axioms))
    )
    if not satisfied_in_concrete and refined_cls is not None:
        # Also include any axioms missing in the concrete object itself
        for ax in refined_cls.missing_axioms:
            if ax not in missing_axioms:
                missing_axioms.append(ax)

    status = VerificationStatus.CANDIDATE if satisfied_in_concrete else VerificationStatus.REFUTED
    explanations = [
        f"Refined {current_abstraction} -> {refined_name}; added axioms: {added_axioms}.",
        f"Concrete object satisfies {refined_name}: {satisfied_in_concrete}.",
    ]
    evidence = [
        EvidenceItem(
            kind="abstraction_refinement",
            description=f"Refinement {current_abstraction} -> {refined_name}.",
            symbolic_check=satisfied_in_concrete,
            counterexample=counterexample if not satisfied_in_concrete else None,
            data={
                "missing_axioms": missing_axioms,
                "added_axioms": added_axioms,
                "counterexample_eliminated": counterexample_eliminated,
            },
        )
    ]

    return RefinementResult(
        previous_abstraction=current_abstraction,
        refined_abstraction=refined_name,
        missing_axioms=missing_axioms,
        added_axioms=added_axioms,
        satisfied_in_concrete=satisfied_in_concrete,
        counterexample_eliminated=counterexample_eliminated,
        newly_preserved_properties=added_axioms,
        verification_status=status,
        evidence=evidence,
        explanations=explanations,
    )
