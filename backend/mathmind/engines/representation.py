"""Module B: Representation Discovery Engine.

Discovers alternative mathematical formulations across algebraic/polynomial,
variable-change, optimization, recurrence/sequence, and graph domains.
Constructs a NetworkX ``RepresentationGraph`` with cycle avoidance keyed by
``structural_fingerprint``, typed provenance edges (``EQUIVALENT``, ``IMPLIES``,
``APPROXIMATION``), and deterministic tractability scoring.
"""

from __future__ import annotations

import hashlib
import json
import re
import time
import uuid
from collections import deque
from dataclasses import dataclass, field
from typing import Any

import networkx as nx
import sympy as sp
from sympy.polys.polyfuncs import symmetrize

from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import MathMindError, UnsupportedNotationError
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.schemas import (
    CandidateResult,
    ComputationalCost,
    EvidenceItem,
    OperatorOutput,
    ReproducibilityMetadata,
    SearchRepresentationsInput,
    SuggestedOperation,
)
from mathmind.engines.structure import EngineResult, _parse_scalar_entry, parse_and_analyze
from mathmind.knowledge.similarity import compute_structural_fingerprint

RELATION_EQUIVALENT = "EQUIVALENT"
RELATION_IMPLIES = "IMPLIES"
RELATION_APPROXIMATION = "APPROXIMATION"

_REC_TERM_RE = re.compile(r"([A-Za-z][A-Za-z0-9_]*)\s*\(\s*([A-Za-z]\w*)\s*([+-]\s*\d+)?\s*\)")


@dataclass
class RepresentationNode:
    """A node in the representation discovery graph."""

    fingerprint: str
    form_name: str
    domain: str
    expression: str
    canonical_form: str
    tractability_score: float
    ast_node_count: int
    degree: int
    sparsity: float
    provenance: list[str] = field(default_factory=list)
    holding_conditions: list[str] = field(default_factory=list)
    metadata: dict[str, Any] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        return {
            "fingerprint": self.fingerprint,
            "form_name": self.form_name,
            "domain": self.domain,
            "expression": self.expression,
            "canonical_form": self.canonical_form,
            "tractability_score": self.tractability_score,
            "ast_node_count": self.ast_node_count,
            "degree": self.degree,
            "sparsity": self.sparsity,
            "provenance": self.provenance,
            "holding_conditions": self.holding_conditions,
            "metadata": self.metadata,
        }


class RepresentationGraph:
    """NetworkX-backed representation graph with fingerprint-based cycle avoidance."""

    def __init__(self) -> None:
        self.nx_graph: nx.DiGraph = nx.DiGraph()
        self.nodes: dict[str, RepresentationNode] = {}

    def has_fingerprint(self, fingerprint: str) -> bool:
        return fingerprint in self.nodes

    def add_node(self, node: RepresentationNode) -> bool:
        """Add node if its structural fingerprint has not been visited."""
        if node.fingerprint in self.nodes:
            return False
        self.nodes[node.fingerprint] = node
        self.nx_graph.add_node(node.fingerprint, **node.to_dict())
        return True

    def add_edge(
        self,
        source_fp: str,
        target_fp: str,
        *,
        relation: str,
        transform_name: str,
        description: str = "",
    ) -> None:
        if source_fp == target_fp:
            return
        if not self.nx_graph.has_edge(source_fp, target_fp):
            self.nx_graph.add_edge(
                source_fp,
                target_fp,
                relation=relation,
                transform_name=transform_name,
                description=description,
            )

    def to_dict(self) -> dict[str, Any]:
        return {
            "nodes": [node.to_dict() for node in self.nodes.values()],
            "edges": [
                {
                    "source": u,
                    "target": v,
                    "relation": data.get("relation", RELATION_EQUIVALENT),
                    "transform_name": data.get("transform_name", ""),
                    "description": data.get("description", ""),
                }
                for u, v, data in self.nx_graph.edges(data=True)
            ],
        }


@dataclass
class RepresentationSearchResult:
    """Result returned by Module B Representation Discovery Engine."""

    root_fingerprint: str
    domain: str
    representation_graph: RepresentationGraph
    candidates: list[CandidateResult]
    evidence: list[EvidenceItem]
    mathematical_explanations: list[str]
    verification_status: VerificationStatus
    known_limitations: list[str]
    suggested_next_operations: list[SuggestedOperation]
    reproducibility: ReproducibilityMetadata
    wall_ms: float = 0.0
    cpu_ms: float = 0.0

    def to_dict(self) -> dict[str, Any]:
        return {
            "root_fingerprint": self.root_fingerprint,
            "domain": self.domain,
            "graph": self.representation_graph.to_dict(),
            "candidates": [c.model_dump() for c in self.candidates],
            "evidence": [e.model_dump() for e in self.evidence],
            "mathematical_explanations": self.mathematical_explanations,
            "verification_status": self.verification_status.value,
            "known_limitations": self.known_limitations,
            "suggested_next_operations": [s.model_dump() for s in self.suggested_next_operations],
            "reproducibility": self.reproducibility.model_dump(),
        }

    def to_operator_output(
        self,
        *,
        operator_name: str = "search_representations",
        input_summary: str = "",
        operation_id: str | None = None,
    ) -> OperatorOutput:
        return OperatorOutput(
            operation_id=operation_id or str(uuid.uuid4()),
            operator_name=operator_name,
            input_summary=input_summary or f"{self.domain} representation search",
            candidates=self.candidates,
            mathematical_explanations=self.mathematical_explanations,
            verification_status=self.verification_status,
            evidence=self.evidence,
            computational_cost=ComputationalCost(
                wall_ms=round(self.wall_ms, 4),
                cpu_ms=round(self.cpu_ms, 4),
                iterations=len(self.representation_graph.nodes),
                memory_peak_mb=0.0,
            ),
            known_limitations=self.known_limitations,
            reproducibility=self.reproducibility,
            suggested_next_operations=self.suggested_next_operations,
        )


def _exact_scalar(value: Any) -> sp.Expr:
    """Parse a user scalar, turning JSON floats into exact decimal rationals."""
    if isinstance(value, float):
        return sp.Rational(str(value))
    return _parse_scalar_entry(value)


def _sympy_node_count(expr: sp.Basic) -> int:
    if not expr.args:
        return 1
    return 1 + sum(_sympy_node_count(arg) for arg in expr.args)


def _score_sympy_tractability(expr: sp.Expr, *, bonus: float = 0.0) -> tuple[float, int, int, float]:
    """Compute (tractability_score, ast_node_count, degree, sparsity) for a SymPy expr."""
    ast_nodes = _sympy_node_count(expr)
    syms = sorted((s for s in expr.free_symbols if isinstance(s, sp.Symbol)), key=lambda s: s.name)
    degree = 1
    sparsity = 1.0
    if syms:
        try:
            poly = sp.Poly(expr, *syms)
            degree = max(1, int(poly.total_degree()))
            terms = len(poly.terms())
            max_possible = max(1, (degree + 1) ** min(len(syms), 4))
            sparsity = round(max(0.0, min(1.0, 1.0 - (terms / (max_possible + 1)))), 4)
        except Exception:
            n_add = len(sp.Add.make_args(expr))
            sparsity = round(1.0 / max(1, n_add), 4)
    raw = (1.0 / (1.0 + 0.05 * ast_nodes + 0.08 * max(0, degree - 1))) + 0.15 * sparsity + bonus
    score = round(min(1.0, max(0.01, raw / 1.2)), 4)
    return score, ast_nodes, degree, sparsity


def _score_matrix_tractability(mat: sp.Matrix) -> tuple[float, int, int, float]:
    total = max(1, mat.rows * mat.cols)
    zeros = sum(1 for i in range(mat.rows) for j in range(mat.cols) if mat[i, j] == 0)
    sparsity = round(zeros / total, 4)
    score = round(min(1.0, max(0.05, (0.5 + 0.5 * sparsity) / (1.0 + 0.03 * total))), 4)
    return score, total, mat.rows, sparsity


def _make_expr_node(
    *,
    form_name: str,
    domain: str,
    expr: sp.Expr,
    expr_str: str | None = None,
    provenance: list[str],
    holding_conditions: list[str] | None = None,
    bonus: float = 0.0,
    metadata: dict[str, Any] | None = None,
) -> RepresentationNode:
    text = expr_str if expr_str is not None else str(expr)
    fp = compute_structural_fingerprint(text, domain)
    score, ast_nodes, degree, sparsity = _score_sympy_tractability(expr, bonus=bonus)
    return RepresentationNode(
        fingerprint=fp,
        form_name=form_name,
        domain=domain,
        expression=text,
        canonical_form=text,
        tractability_score=score,
        ast_node_count=ast_nodes,
        degree=degree,
        sparsity=sparsity,
        provenance=list(provenance),
        holding_conditions=list(holding_conditions or []),
        metadata=dict(metadata or {}),
    )


def _classify_hessian_definiteness(hessian: sp.Matrix) -> str:
    """Classify constant Hessian matrix definiteness deterministically."""
    if hessian.rows == 0:
        return "empty"
    if hessian.free_symbols:
        return "symbolic_point_dependent"
    if all(hessian[i, j] == 0 for i in range(hessian.rows) for j in range(hessian.cols)):
        return "zero_hessian"
    try:
        eigs = [complex(ev.evalf()) for ev in hessian.eigenvals().keys()]
        reals = [ev.real for ev in eigs]
        tol = 1e-9
        if all(r > tol for r in reals):
            return "positive_definite"
        if all(r < -tol for r in reals):
            return "negative_definite"
        if all(r >= -tol for r in reals):
            return "positive_semidefinite"
        if all(r <= tol for r in reals):
            return "negative_semidefinite"
        return "indefinite"
    except Exception:
        return "unclassified"


def _extract_quadratic_form_diagonal(
    expr: sp.Expr, syms: list[sp.Symbol]
) -> tuple[sp.Expr, list[str], dict[str, Any]] | None:
    """Diagonalize a homogeneous degree-2 polynomial via exact LDL^T or eigendecomposition."""
    if not (2 <= len(syms) <= 6):
        return None
    try:
        poly = sp.Poly(sp.expand(expr), *syms)
    except Exception:
        return None
    if poly.total_degree() != 2:
        return None
    # Verify purely homogeneous degree 2
    for monom, _coeff in poly.terms():
        if sum(monom) != 2:
            return None

    n = len(syms)
    q_mat = sp.zeros(n, n)
    for i in range(n):
        q_mat[i, i] = sp.Rational(poly.coeff_monomial(syms[i] ** 2))
        for j in range(i + 1, n):
            c_ij = poly.coeff_monomial(syms[i] * syms[j]) / 2
            q_mat[i, j] = c_ij
            q_mat[j, i] = c_ij

    y_syms = [sp.Symbol(f"y_{i + 1}") for i in range(n)]
    try:
        l_mat, d_mat = q_mat.LDLdecomposition()
        diag_terms = [d_mat[i, i] * (y_syms[i] ** 2) for i in range(n) if d_mat[i, i] != 0]
        diag_expr = sp.Add(*diag_terms) if diag_terms else sp.Integer(0)
        return (
            diag_expr,
            ["Diagonalized under upper-triangular change of basis y = L^T * x"],
            {
                "method": "LDLdecomposition",
                "matrix_Q": [[str(q_mat[i, j]) for j in range(n)] for i in range(n)],
                "matrix_L": [[str(l_mat[i, j]) for j in range(n)] for i in range(n)],
                "diagonal": [str(d_mat[i, i]) for i in range(n)],
            },
        )
    except Exception:
        try:
            p_mat, d_mat = q_mat.diagonalize(normalize=True)
            diag_terms = [d_mat[i, i] * (y_syms[i] ** 2) for i in range(n) if d_mat[i, i] != 0]
            diag_expr = sp.Add(*diag_terms) if diag_terms else sp.Integer(0)
            return (
                diag_expr,
                ["Diagonalized under orthogonal eigenbasis y = P^T * x"],
                {
                    "method": "orthogonal_diagonalize",
                    "matrix_Q": [[str(q_mat[i, j]) for j in range(n)] for i in range(n)],
                    "matrix_P": [[str(p_mat[i, j]) for j in range(n)] for i in range(n)],
                    "eigenvalues": [str(d_mat[i, i]) for i in range(n)],
                },
            )
        except Exception:
            return None


def _parse_linear_recurrence_spec(
    parsed_result: EngineResult,
    expression: str | None,
    payload: dict[str, Any],
) -> tuple[list[sp.Expr], list[sp.Expr] | None] | None:
    """Extract constant linear recurrence coefficients [c_1, ..., c_k] and initial values."""
    if "coefficients" in payload and isinstance(payload["coefficients"], list):
        # User-supplied strings must go through the sandbox parser, never sympify.
        coeffs = [_parse_scalar_entry(c) for c in payload["coefficients"]]
        inits_raw = payload.get("initial_conditions")
        inits = (
            [_parse_scalar_entry(v) for v in inits_raw]
            if isinstance(inits_raw, list)
            else None
        )
        return coeffs, inits

    if not expression or parsed_result.domain not in ("recurrence", "equation"):
        return None

    # Parse expression like a(n+2) = a(n+1) + a(n) or a(n+2) - 3*a(n+1) + 2*a(n) = 0
    if not isinstance(parsed_result.parsed_object, dict):
        lhs_rhs = parsed_result.parsed_object
        if isinstance(lhs_rhs, tuple) and len(lhs_rhs) == 2:
            lhs, rhs = lhs_rhs
        else:
            return None
    else:
        lhs = parsed_result.parsed_object.get("lhs")
        rhs = parsed_result.parsed_object.get("rhs")

    if lhs is None or rhs is None:
        return None

    matches = _REC_TERM_RE.findall(expression)
    if not matches:
        return None
    func_name = matches[0][0]
    idx_name = matches[0][1]
    offsets: list[int] = []
    for fn, iv, off in matches:
        if fn == func_name and iv == idx_name:
            offsets.append(int(off.replace(" ", "")) if off else 0)
    if len(offsets) < 2:
        return None

    max_off = max(offsets)
    min_off = min(offsets)
    order = max_off - min_off
    if order < 1 or order > 12:
        return None

    idx_sym = sp.Symbol(idx_name)
    residual = sp.expand(lhs - rhs)

    # Map actual AppliedUndef atoms in residual by integer shift offset
    from sympy.core.function import AppliedUndef

    atom_subs: dict[sp.Basic, sp.Symbol] = {}
    rec_syms: dict[int, sp.Symbol] = {}
    for atom in residual.atoms(AppliedUndef):
        if str(atom.func) == func_name and len(atom.args) == 1:
            off_val = sp.simplify(atom.args[0] - idx_sym)
            if off_val.is_Integer:
                off_int = int(off_val)
                sym = rec_syms.setdefault(off_int, sp.Symbol(f"__rec_{off_int}"))
                atom_subs[atom] = sym

    if max_off not in rec_syms:
        return None

    poly_res = sp.expand(residual.subs(atom_subs))
    term_syms = [
        rec_syms.setdefault(off, sp.Symbol(f"__rec_{off}"))
        for off in range(min_off, max_off + 1)
    ]
    lead_sym = rec_syms[max_off]
    lead_coeff = poly_res.coeff(lead_sym)
    if lead_coeff == 0:
        return None
    # Check linearity in recurrence terms
    rem = sp.simplify(poly_res - sum(poly_res.coeff(t) * t for t in term_syms))
    if rem != 0:
        return None

    # a(n+max_off) = sum_{j=1..order} c_j * a(n+max_off-j)
    coeffs = [
        sp.simplify(-poly_res.coeff(rec_syms[max_off - j]) / lead_coeff)
        for j in range(1, order + 1)
    ]
    # The companion matrix and the OGF formula P(x)/Q(x) are only valid for
    # constant coefficients; a coefficient depending on the index describes a
    # variable-coefficient operator, for which neither representation applies.
    if any(c.has(idx_sym) for c in coeffs):
        return None

    inits: list[sp.Expr] | None = None
    init_raw = payload.get("initial_conditions")
    if isinstance(init_raw, list) and len(init_raw) >= order:
        inits = [_parse_scalar_entry(v) for v in init_raw[:order]]
    elif isinstance(init_raw, dict):
        # The state window starts at min_off (not at 0): a recurrence written
        # from a(n+1) needs a(min_off), ..., a(min_off + order - 1).
        extracted: list[sp.Expr] = []
        for k in range(order):
            idx = min_off + k
            matched: list[sp.Expr] = []
            for key in (f"{func_name}({idx})", str(idx)):
                if key in init_raw:
                    val = _parse_scalar_entry(init_raw[key])
                    if not any(val == prev for prev in matched):
                        matched.append(val)
            if len(matched) > 1:
                raise UnsupportedNotationError(
                    f"Ambiguous initial condition for {func_name}({idx}): multiple keys disagree"
                )
            if not matched:
                extracted = []
                break
            extracted.append(matched[0])
        if len(extracted) == order:
            inits = extracted

    return coeffs, inits


def _multiplicative_log_factors(expr: sp.Expr) -> list[sp.Expr]:
    """Collect the factors whose positivity is needed for ``expand_log`` to hold."""
    if expr.is_Mul:
        out: list[sp.Expr] = []
        for arg in expr.args:
            out.extend(_multiplicative_log_factors(arg))
        return out
    if expr.is_Pow:
        return _multiplicative_log_factors(expr.base)
    return [expr]


def _log_transform_conditions(expr: sp.Expr) -> list[str] | None:
    """Sufficient positivity conditions for the real principal logarithm.

    Returns ``None`` when a factor is provably non-positive, in which case the
    linearization is not valid under any stated condition.
    """
    conditions: list[str] = []
    for factor in _multiplicative_log_factors(expr):
        if factor.is_number:
            if factor.is_positive:
                continue
            if factor.is_nonpositive or not factor.is_real:
                return None
        conditions.append(f"{factor} > 0")
    seen: set[str] = set()
    out: list[str] = []
    for cond in conditions:
        if cond not in seen:
            seen.add(cond)
            out.append(cond)
    return out


def _expand_sympy_node(
    node: RepresentationNode,
    expr: sp.Expr,
    graph: RepresentationGraph,
    *,
    allow_optimization: bool = True,
) -> list[tuple[RepresentationNode, sp.Expr, str, str]]:
    """Generate child representations from a single SymPy expression node."""
    discovered: list[tuple[RepresentationNode, sp.Expr, str, str]] = []
    syms = sorted(
        (s for s in expr.free_symbols if isinstance(s, sp.Symbol)),
        key=lambda s: s.name,
    )
    prov_base = node.provenance

    def _emit(
        form_name: str,
        new_expr: sp.Expr,
        relation: str,
        description: str,
        *,
        expr_str: str | None = None,
        holding: list[str] | None = None,
        bonus: float = 0.0,
        meta: dict[str, Any] | None = None,
    ) -> None:
        child = _make_expr_node(
            form_name=form_name,
            domain=node.domain,
            expr=new_expr,
            expr_str=expr_str,
            provenance=prov_base + [form_name],
            holding_conditions=holding,
            bonus=bonus,
            metadata=meta,
        )
        added = graph.add_node(child)
        graph.add_edge(
            node.fingerprint,
            child.fingerprint,
            relation=relation,
            transform_name=form_name,
            description=description,
        )
        if added:
            discovered.append((child, new_expr, form_name, relation))

    # 1. Expanded
    try:
        expanded = sp.expand(expr)
        if str(expanded) != str(expr) and int(sp.count_ops(expanded)) <= 512:
            _emit("expanded", expanded, RELATION_EQUIVALENT, "Algebraic expansion")
    except Exception:
        pass

    # 2. Factored
    try:
        factored = sp.factor(expr)
        if str(factored) != str(expr):
            _emit("factored", factored, RELATION_EQUIVALENT, "Polynomial/rational factorization", bonus=0.06)
    except Exception:
        pass

    # 3. Horner form
    if syms:
        try:
            horner_expr = sp.horner(expr, *syms)
            if str(horner_expr) != str(expr):
                _emit("horner", horner_expr, RELATION_EQUIVALENT, "Horner nested evaluation form", bonus=0.04)
        except Exception:
            pass

    # 4. Partial fractions
    if len(syms) == 1:
        try:
            _, denom = sp.fraction(sp.together(expr))
            if denom != 1 and denom.has(syms[0]):
                apart_expr = sp.apart(expr, syms[0])
                if str(apart_expr) != str(expr):
                    _emit(
                        "partial_fractions",
                        apart_expr,
                        RELATION_EQUIVALENT,
                        f"Partial fraction decomposition in {syms[0].name}",
                        bonus=0.05,
                    )
        except Exception:
            pass

    # 5. Symmetric elementary basis (`symmetrize`)
    if 2 <= len(syms) <= 4:
        try:
            sym_expr, rem, basis_map = symmetrize(expr, *syms, formal=True)
            if rem == 0:
                basis_str = ", ".join(f"{s} = {val}" for s, val in basis_map)
                _emit(
                    "symmetric_elementary_basis",
                    sym_expr,
                    RELATION_EQUIVALENT,
                    f"Elementary symmetric polynomial basis ({basis_str})",
                    holding=[f"Basis mapping: {basis_str}"],
                    bonus=0.08,
                    meta={"elementary_basis": {str(s): str(val) for s, val in basis_map}},
                )
        except Exception:
            pass

    # 6. Quadratic form diagonalization
    if 2 <= len(syms) <= 6:
        diag = _extract_quadratic_form_diagonal(expr, syms)
        if diag is not None:
            diag_expr, conds, diag_meta = diag
            _emit(
                "quadratic_form_diagonal",
                diag_expr,
                RELATION_EQUIVALENT,
                "Diagonalized quadratic form in canonical orthogonal/LDL coordinates",
                expr_str=str(diag_expr),
                holding=conds,
                bonus=0.08,
                meta=diag_meta,
            )

    # 7. Variable changes
    # 7a. Linear centering (depress sub-leading polynomial term)
    if len(syms) == 1:
        x = syms[0]
        try:
            poly = sp.Poly(sp.expand(expr), x)
            deg = poly.total_degree()
            if deg >= 2:
                a_lead = poly.coeff_monomial(x**deg)
                a_sub = poly.coeff_monomial(x ** (deg - 1))
                if a_lead != 0 and a_sub != 0:
                    shift = sp.simplify(a_sub / (deg * a_lead))
                    u = sp.Symbol("u")
                    centered = sp.expand(expr.subs(x, u - shift))
                    _emit(
                        "variable_change_linear_centering",
                        centered,
                        RELATION_EQUIVALENT,
                        f"Linear centering substitution {x.name} = u - ({shift}) eliminating degree-{deg - 1} term",
                        holding=[f"{x.name} = u - ({shift})"],
                        bonus=0.07,
                        meta={"substitution": {x.name: f"u - ({shift})"}},
                    )
        except Exception:
            pass

    # 7b. Symmetric sum-product variable change (2 variables)
    if len(syms) == 2:
        x, y = syms
        try:
            if sp.simplify(expr.subs({x: y, y: x}, simultaneous=True) - expr) == 0:
                sym_expr, rem, _ = symmetrize(expr, x, y, formal=True)
                if rem == 0:
                    u, v = sp.symbols("u v")
                    s1, s2 = sp.symbols("s1 s2")
                    uv_expr = sym_expr.subs({s1: u, s2: v})
                    _emit(
                        "variable_change_sum_product",
                        uv_expr,
                        RELATION_EQUIVALENT,
                        f"Symmetric sum-product substitution u = {x.name} + {y.name}, v = {x.name} * {y.name}",
                        holding=[f"u = {x.name} + {y.name}", f"v = {x.name} * {y.name}"],
                        bonus=0.08,
                        meta={"substitution": {"u": f"{x.name} + {y.name}", "v": f"{x.name} * {y.name}"}},
                    )
        except Exception:
            pass

    # 7c. Log-transform for purely multiplicative expressions
    if not expr.is_Add and (expr.is_Mul or expr.is_Pow):
        log_conditions = _log_transform_conditions(expr)
        if log_conditions is not None:
            try:
                log_expanded = sp.expand_log(sp.log(expr), force=True)
                if str(log_expanded) != f"log({expr})":
                    _emit(
                        "variable_change_log_transform",
                        log_expanded,
                        RELATION_IMPLIES,
                        "Logarithmic linearization of multiplicative expression (real principal log)",
                        holding=log_conditions,
                        bonus=0.05,
                        meta={
                            "log_branch": "real principal branch",
                            "positivity_conditions": log_conditions,
                        },
                    )
            except Exception:
                pass

    # 8. Optimization: Gradient system & Hessian definiteness + Taylor approximation
    if allow_optimization and 1 <= len(syms) <= 5:
        try:
            grad = [sp.simplify(sp.diff(expr, s)) for s in syms]
            if any(g != 0 for g in grad):
                grad_system_str = "[" + ", ".join(f"{g} = 0" for g in grad) + "]"
                hessian = sp.hessian(expr, syms)
                definiteness = _classify_hessian_definiteness(hessian)
                grad_fp = compute_structural_fingerprint(grad_system_str, "optimization")
                grad_node = RepresentationNode(
                    fingerprint=grad_fp,
                    form_name="optimization_gradient_kkt",
                    domain="optimization",
                    expression=grad_system_str,
                    canonical_form=grad_system_str,
                    tractability_score=0.72,
                    ast_node_count=sum(_sympy_node_count(g) for g in grad),
                    degree=max(1, node.degree - 1),
                    sparsity=0.5,
                    provenance=prov_base + ["optimization_gradient_kkt"],
                    holding_conditions=["Smooth unconstrained stationary point necessary condition (grad(f) = 0)"],
                    metadata={
                        "gradient": [str(g) for g in grad],
                        "hessian": [[str(hessian[i, j]) for j in range(len(syms))] for i in range(len(syms))],
                        "hessian_definiteness": definiteness,
                    },
                )
                if graph.add_node(grad_node):
                    discovered.append((grad_node, expr, "optimization_gradient_kkt", RELATION_IMPLIES))
                graph.add_edge(
                    node.fingerprint,
                    grad_fp,
                    relation=RELATION_IMPLIES,
                    transform_name="optimization_gradient_kkt",
                    description=f"First-order stationarity grad(f) = 0 with Hessian classification '{definiteness}'",
                )
        except Exception:
            pass

        # Second-order Taylor approximation around 0 for non-polynomial smooth univariate exprs
        if len(syms) == 1:
            x = syms[0]
            try:
                is_poly = expr.is_polynomial(x)
            except Exception:
                is_poly = False
            if not is_poly:
                try:
                    taylor = sp.series(expr, x, 0, 4).removeO()
                    if taylor != expr:
                        _emit(
                            "taylor_approximation_order3",
                            taylor,
                            RELATION_APPROXIMATION,
                            f"Order-3 Maclaurin polynomial approximation around {x.name} = 0",
                            holding=[f"|{x.name}| << 1"],
                            bonus=0.02,
                        )
                except Exception:
                    pass

    return discovered


def discover_representations(
    *,
    expression: str | None = None,
    domain: str = "auto",
    payload: dict[str, Any] | None = None,
    target_forms: list[str] | None = None,
    max_depth: int = 2,
) -> RepresentationSearchResult:
    """Discover alternative mathematical representations using BFS over Module A parses."""
    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    data = dict(payload or {})
    targets = [t.strip().lower() for t in (target_forms or []) if t.strip()]
    depth_limit = max(1, min(int(max_depth), 6))

    base = parse_and_analyze(expression=expression, domain=domain, payload=data)
    graph = RepresentationGraph()
    explanations: list[str] = []
    evidence: list[EvidenceItem] = []
    known_limitations: list[str] = []
    suggested: list[SuggestedOperation] = []

    if base.domain in ("expression", "combinatorics"):
        root_expr = base.parsed_object
        root_node = _make_expr_node(
            form_name="original",
            domain=base.domain,
            expr=root_expr,
            expr_str=str(root_expr),
            provenance=["original"],
        )
        graph.add_node(root_node)

        queue: deque[tuple[RepresentationNode, sp.Expr, int]] = deque([(root_node, root_expr, 0)])
        while queue:
            curr_node, curr_expr, d = queue.popleft()
            if d >= depth_limit:
                continue
            children = _expand_sympy_node(
                curr_node,
                curr_expr,
                graph,
                allow_optimization=(d == 0),
            )
            for child_node, child_expr, form_name, rel in children:
                if rel == RELATION_EQUIVALENT and form_name not in (
                    "symmetric_elementary_basis",
                    "quadratic_form_diagonal",
                ):
                    queue.append((child_node, child_expr, d + 1))

    elif base.domain == "equation":
        lhs_expr, rhs_expr = base.parsed_object
        residual = sp.expand(lhs_expr - rhs_expr)
        root_fp = base.structural_fingerprint
        root_node = RepresentationNode(
            fingerprint=root_fp,
            form_name="original_equation",
            domain="equation",
            expression=expression or base.canonical_form,
            canonical_form=base.canonical_form,
            tractability_score=0.65,
            ast_node_count=_sympy_node_count(lhs_expr) + _sympy_node_count(rhs_expr),
            degree=1,
            sparsity=0.5,
            provenance=["original_equation"],
        )
        graph.add_node(root_node)

        norm_node = _make_expr_node(
            form_name="normalized_equation",
            domain="equation",
            expr=residual,
            expr_str=f"{residual} = 0",
            provenance=["original_equation", "normalized_equation"],
            bonus=0.05,
        )
        graph.add_node(norm_node)
        graph.add_edge(
            root_fp,
            norm_node.fingerprint,
            relation=RELATION_EQUIVALENT,
            transform_name="normalized_equation",
            description="Normalize equation to lhs - rhs = 0",
        )

        # Expand residual expression forms
        children = _expand_sympy_node(norm_node, residual, graph, allow_optimization=False)
        for child_node, child_expr, form_name, rel in children:
            if rel == RELATION_EQUIVALENT and depth_limit > 1:
                _expand_sympy_node(child_node, child_expr, graph, allow_optimization=False)

    elif base.domain in ("recurrence", "sequence"):
        root_node = RepresentationNode(
            fingerprint=base.structural_fingerprint,
            form_name=f"original_{base.domain}",
            domain=base.domain,
            expression=expression or base.canonical_form,
            canonical_form=base.canonical_form,
            tractability_score=0.6,
            ast_node_count=max(1, len(base.ast_tokens)),
            degree=1,
            sparsity=0.5,
            provenance=[f"original_{base.domain}"],
        )
        graph.add_node(root_node)

        # Check multiplicative recurrence log-transform
        if expression and isinstance(base.parsed_object, dict):
            lhs_r = base.parsed_object.get("lhs")
            rhs_r = base.parsed_object.get("rhs")
            if rhs_r is not None and not rhs_r.is_Add and (rhs_r.is_Mul or rhs_r.is_Pow):
                try:
                    log_rhs = sp.expand_log(sp.log(rhs_r), force=True)
                    log_form = f"log({lhs_r}) = {log_rhs}"
                    log_fp = compute_structural_fingerprint(log_form, "recurrence")
                    log_node = RepresentationNode(
                        fingerprint=log_fp,
                        form_name="variable_change_log_transform",
                        domain="recurrence",
                        expression=log_form,
                        canonical_form=log_form,
                        tractability_score=0.8,
                        ast_node_count=max(2, _sympy_node_count(log_rhs)),
                        degree=1,
                        sparsity=0.6,
                        provenance=[f"original_{base.domain}", "variable_change_log_transform"],
                        holding_conditions=["Positivity of recurrence terms (> 0) required"],
                    )
                    if graph.add_node(log_node):
                        graph.add_edge(
                            root_node.fingerprint,
                            log_fp,
                            relation=RELATION_IMPLIES,
                            transform_name="variable_change_log_transform",
                            description="Logarithmic substitution linearizes multiplicative recurrence",
                        )
                except Exception:
                    pass

        rec_spec = _parse_linear_recurrence_spec(base, expression, data)
        if rec_spec is not None:
            coeffs, inits = rec_spec
            k = len(coeffs)
            comp = sp.zeros(k, k)
            for j, c in enumerate(coeffs):
                comp[0, j] = c
            for i in range(1, k):
                comp[i, i - 1] = sp.Integer(1)
            comp_str = json.dumps([[str(comp[i, j]) for j in range(k)] for i in range(k)])
            score_m, ast_m, deg_m, spar_m = _score_matrix_tractability(comp)
            comp_fp = compute_structural_fingerprint(comp_str, "matrix")
            comp_node = RepresentationNode(
                fingerprint=comp_fp,
                form_name="recurrence_companion_matrix",
                domain="matrix",
                expression=comp_str,
                canonical_form=comp_str,
                tractability_score=score_m,
                ast_node_count=ast_m,
                degree=deg_m,
                sparsity=spar_m,
                provenance=[f"original_{base.domain}", "recurrence_companion_matrix"],
                metadata={"companion_matrix": [[str(comp[i, j]) for j in range(k)] for i in range(k)]},
            )
            if graph.add_node(comp_node):
                graph.add_edge(
                    root_node.fingerprint,
                    comp_fp,
                    relation=RELATION_EQUIVALENT,
                    transform_name="recurrence_companion_matrix",
                    description=f"Order-{k} linear recurrence companion matrix operator",
                )

            # Rational generating function G(x) = P(x) / Q(x)
            x = sp.Symbol("x")
            q_poly = sp.Integer(1) - sum(coeffs[j] * (x ** (j + 1)) for j in range(k))
            init_vals = inits if inits is not None else [sp.Symbol(f"a_{i}") for i in range(k)]
            p_terms: list[sp.Expr] = []
            for m in range(k):
                coeff_m = init_vals[m]
                for j in range(1, m + 1):
                    coeff_m = coeff_m - coeffs[j - 1] * init_vals[m - j]
                p_terms.append(sp.simplify(coeff_m) * (x**m))
            p_poly = sp.simplify(sp.Add(*p_terms))
            ogf_expr = sp.cancel(p_poly / q_poly)
            ogf_node = _make_expr_node(
                form_name="generating_function_rational",
                domain="expression",
                expr=ogf_expr,
                expr_str=str(ogf_expr),
                provenance=[f"original_{base.domain}", "generating_function_rational"],
                bonus=0.1,
                metadata={"numerator": str(p_poly), "denominator": str(q_poly)},
            )
            if graph.add_node(ogf_node):
                graph.add_edge(
                    root_node.fingerprint,
                    ogf_node.fingerprint,
                    relation=RELATION_EQUIVALENT,
                    transform_name="generating_function_rational",
                    description="Ordinary rational generating function G(x) = P(x) / Q(x)",
                )

    elif base.domain == "graph":
        nx_g: nx.Graph = base.parsed_object
        nodes_sorted = sorted(nx_g.nodes(), key=lambda n: str(n))
        n = len(nodes_sorted)
        root_node = RepresentationNode(
            fingerprint=base.structural_fingerprint,
            form_name="original_graph",
            domain="graph",
            expression=base.canonical_form,
            canonical_form=base.canonical_form,
            tractability_score=0.65,
            ast_node_count=max(1, n + nx_g.number_of_edges()),
            degree=max((d for _, d in nx_g.degree()), default=0),
            sparsity=round(
                1.0 - (nx_g.number_of_edges() / max(1, n * (n - 1) / 2)) if n > 1 else 1.0,
                4,
            ),
            provenance=["original_graph"],
        )
        graph.add_node(root_node)

        # Adjacency matrix (exact: edge weights are preserved, never truncated)
        node_index = {v: i for i, v in enumerate(nodes_sorted)}
        adj_mat = sp.zeros(n, n)
        for u, v in nx_g.edges():
            edge_data = nx_g.get_edge_data(u, v) or {}
            weight = _exact_scalar(edge_data.get("weight", 1))
            i_u, i_v = node_index[u], node_index[v]
            adj_mat[i_u, i_v] = weight
            if not nx_g.is_directed():
                adj_mat[i_v, i_u] = weight
        adj_list = [[str(adj_mat[i, j]) for j in range(n)] for i in range(n)]
        adj_str = json.dumps(adj_list)
        s_a, c_a, d_a, sp_a = _score_matrix_tractability(adj_mat)
        adj_fp = compute_structural_fingerprint(adj_str, "matrix")
        adj_node = RepresentationNode(
            fingerprint=adj_fp,
            form_name="graph_adjacency_matrix",
            domain="matrix",
            expression=adj_str,
            canonical_form=adj_str,
            tractability_score=s_a,
            ast_node_count=c_a,
            degree=d_a,
            sparsity=sp_a,
            provenance=["original_graph", "graph_adjacency_matrix"],
            metadata={"nodelist": [str(v) for v in nodes_sorted], "matrix": adj_list},
        )
        if graph.add_node(adj_node):
            graph.add_edge(
                root_node.fingerprint,
                adj_fp,
                relation=RELATION_EQUIVALENT,
                transform_name="graph_adjacency_matrix",
                description="Adjacency matrix representation A(G)",
            )

        # Graph Laplacian L = D - A with exact weighted degrees
        if n == 0:
            lap_mat = sp.zeros(0, 0)
        else:
            degrees = [sum(adj_mat[i, j] for j in range(n)) for i in range(n)]
            lap_mat = sp.diag(*degrees) - adj_mat
        lap_list = [[str(lap_mat[i, j]) for j in range(n)] for i in range(n)]
        lap_str = json.dumps(lap_list)
        s_l, c_l, d_l, sp_l = _score_matrix_tractability(lap_mat)
        lap_fp = compute_structural_fingerprint(lap_str, "matrix")
        lap_node = RepresentationNode(
            fingerprint=lap_fp,
            form_name="graph_laplacian",
            domain="matrix",
            expression=lap_str,
            canonical_form=lap_str,
            tractability_score=s_l,
            ast_node_count=c_l,
            degree=d_l,
            sparsity=sp_l,
            provenance=["original_graph", "graph_laplacian"],
            metadata={"nodelist": [str(v) for v in nodes_sorted], "matrix": lap_list},
        )
        if graph.add_node(lap_node):
            graph.add_edge(
                root_node.fingerprint,
                lap_fp,
                relation=RELATION_EQUIVALENT,
                transform_name="graph_laplacian",
                description="Graph Laplacian matrix L = D - A",
            )

        # Graph complement
        comp_g = nx.complement(nx_g)
        comp_edges = sorted(
            (str(u), str(v)) if comp_g.is_directed() or str(u) <= str(v) else (str(v), str(u))
            for u, v in comp_g.edges()
        )
        comp_canon = json.dumps(
            {"directed": comp_g.is_directed(), "nodes": [str(v) for v in nodes_sorted], "edges": comp_edges}
        )
        comp_fp = compute_structural_fingerprint(comp_canon, "graph")
        comp_node = RepresentationNode(
            fingerprint=comp_fp,
            form_name="graph_complement",
            domain="graph",
            expression=comp_canon,
            canonical_form=comp_canon,
            tractability_score=0.6,
            ast_node_count=max(1, n + comp_g.number_of_edges()),
            degree=max((d for _, d in comp_g.degree()), default=0),
            sparsity=round(
                1.0 - (comp_g.number_of_edges() / max(1, n * (n - 1) / 2)) if n > 1 else 1.0,
                4,
            ),
            provenance=["original_graph", "graph_complement"],
            holding_conditions=["G^c = complement(G)"],
            metadata={
                "edges": comp_edges,
                "relation_note": "Complementation changes the object (involution, not equivalence)",
            },
        )
        if graph.add_node(comp_node):
            # The complement is fully determined by G but is a different graph
            # (different connectivity, spectrum and degree sequence), so it is
            # a derived form, not an equivalent representation.
            graph.add_edge(
                root_node.fingerprint,
                comp_fp,
                relation=RELATION_IMPLIES,
                transform_name="graph_complement",
                description="Complement graph G^c = complement(G) (derived form, not equivalent)",
            )

    elif base.domain == "matrix":
        mat: sp.Matrix = base.parsed_object
        s_m, c_m, d_m, sp_m = _score_matrix_tractability(mat)
        root_node = RepresentationNode(
            fingerprint=base.structural_fingerprint,
            form_name="original_matrix",
            domain="matrix",
            expression=base.canonical_form,
            canonical_form=base.canonical_form,
            tractability_score=s_m,
            ast_node_count=c_m,
            degree=d_m,
            sparsity=sp_m,
            provenance=["original_matrix"],
        )
        graph.add_node(root_node)

        # RREF & characteristic polynomial for square matrices
        try:
            rref_mat, pivots = mat.rref()
            rref_str = json.dumps([[str(rref_mat[i, j]) for j in range(mat.cols)] for i in range(mat.rows)])
            rref_fp = compute_structural_fingerprint(rref_str, "matrix")
            rref_node = RepresentationNode(
                fingerprint=rref_fp,
                form_name="matrix_rref",
                domain="matrix",
                expression=rref_str,
                canonical_form=rref_str,
                tractability_score=min(1.0, s_m + 0.12),
                ast_node_count=c_m,
                degree=d_m,
                sparsity=sp_m,
                provenance=["original_matrix", "matrix_rref"],
                metadata={"pivots": list(pivots)},
            )
            if graph.add_node(rref_node):
                graph.add_edge(
                    root_node.fingerprint,
                    rref_fp,
                    relation=RELATION_IMPLIES,
                    transform_name="matrix_rref",
                    description="Reduced row echelon form preserving row space and kernel",
                )
        except Exception:
            pass

        if mat.rows == mat.cols and mat.rows <= 6:
            try:
                lam = sp.Symbol("lambda")
                cpoly = mat.charpoly(lam).as_expr()
                cp_node = _make_expr_node(
                    form_name="characteristic_polynomial",
                    domain="expression",
                    expr=cpoly,
                    provenance=["original_matrix", "characteristic_polynomial"],
                    bonus=0.08,
                )
                if graph.add_node(cp_node):
                    graph.add_edge(
                        root_node.fingerprint,
                        cp_node.fingerprint,
                        relation=RELATION_IMPLIES,
                        transform_name="characteristic_polynomial",
                        description="Characteristic polynomial det(lambda*I - A)",
                    )
            except Exception:
                pass

    else:
        # set_relation fallback node
        root_node = RepresentationNode(
            fingerprint=base.structural_fingerprint,
            form_name=f"original_{base.domain}",
            domain=base.domain,
            expression=base.canonical_form,
            canonical_form=base.canonical_form,
            tractability_score=0.5,
            ast_node_count=max(1, len(base.ast_tokens)),
            degree=1,
            sparsity=0.5,
            provenance=[f"original_{base.domain}"],
        )
        graph.add_node(root_node)

    # Filter & rank candidate nodes
    all_nodes = list(graph.nodes.values())
    if targets:
        filtered = [
            n
            for n in all_nodes
            if any(t in n.form_name.lower() or t in n.domain.lower() for t in targets)
        ]
        selected_nodes = filtered if filtered else all_nodes
    else:
        selected_nodes = all_nodes

    selected_nodes.sort(key=lambda n: (-n.tractability_score, n.ast_node_count, n.form_name))

    candidates: list[CandidateResult] = []
    for n in selected_nodes:
        cid = hashlib.sha256(f"{n.fingerprint}::{n.form_name}".encode("utf-8")).hexdigest()[:16]
        candidates.append(
            CandidateResult(
                id=cid,
                title=f"{n.form_name} representation",
                domain=n.domain,
                expression=n.expression,
                canonical_form=n.canonical_form,
                score=n.tractability_score,
                verification_status=VerificationStatus.CANDIDATE,
                holding_conditions=n.holding_conditions,
                formalizable_lean=None,
                metadata={
                    "form_name": n.form_name,
                    "structural_fingerprint": n.fingerprint,
                    "ast_node_count": n.ast_node_count,
                    "degree": n.degree,
                    "sparsity": n.sparsity,
                    "provenance": n.provenance,
                    **n.metadata,
                },
            )
        )

    graph_dict = graph.to_dict()
    evidence.append(
        EvidenceItem(
            kind="representation_graph",
            description=(
                f"Constructed RepresentationGraph with {len(graph_dict['nodes'])} unique node(s) "
                f"and {len(graph_dict['edges'])} typed relation edge(s) (cycle-avoidance active)."
            ),
            symbolic_check=True,
            data={"node_count": len(graph_dict["nodes"]), "edge_count": len(graph_dict["edges"])},
        )
    )
    explanations.append(
        f"Discovered {len(graph.nodes)} distinct representation(s) across max_depth={depth_limit}; "
        f"top tractable form is '{selected_nodes[0].form_name}' (score={selected_nodes[0].tractability_score})."
    )
    known_limitations.append(
        "Generated representations carry symbolic/structural provenance (CANDIDATE); "
        "equivalence in restricted domains (e.g. log transforms) carries explicit holding conditions."
    )
    suggested.append(
        SuggestedOperation(
            operator_name="discover_invariants",
            reason="Search for invariant quantities in discovered forms",
            suggested_parameters={"expression": selected_nodes[0].expression},
        )
    )

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0
    repro = build_reproducibility_metadata(
        input_data={
            "expression": expression,
            "domain": domain,
            "payload": data,
            "target_forms": targets,
            "max_depth": depth_limit,
        },
        algorithm="module_b_representation_discovery",
        algorithm_version="1.0.0",
        parameters={"max_depth": depth_limit, "target_forms": targets},
        output_data={"root_fingerprint": base.structural_fingerprint, "node_count": len(graph.nodes)},
        verification_status=VerificationStatus.CANDIDATE,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    return RepresentationSearchResult(
        root_fingerprint=base.structural_fingerprint,
        domain=base.domain,
        representation_graph=graph,
        candidates=candidates,
        evidence=evidence,
        mathematical_explanations=explanations,
        verification_status=VerificationStatus.CANDIDATE,
        known_limitations=known_limitations,
        suggested_next_operations=suggested,
        reproducibility=repro,
        wall_ms=wall_ms,
        cpu_ms=cpu_ms,
    )


def run_representation_search(
    inp: SearchRepresentationsInput | dict[str, Any],
) -> RepresentationSearchResult:
    """Entrypoint accepting ``SearchRepresentationsInput`` or dict."""
    try:
        parsed = (
            inp
            if isinstance(inp, SearchRepresentationsInput)
            else SearchRepresentationsInput.model_validate(inp)
        )
        return discover_representations(
            expression=parsed.expression,
            domain=parsed.domain,
            payload=parsed.payload,
            target_forms=parsed.target_forms,
            max_depth=parsed.max_depth,
        )
    except MathMindError:
        raise
    except Exception as exc:
        raise UnsupportedNotationError(f"Failed representation discovery: {exc}") from exc
