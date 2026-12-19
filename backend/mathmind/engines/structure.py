"""Module A: Mathematical Structure Engine.

Parses mathematical inputs across 8 supported domains without LLM calls,
enforces notation safety via ``core.sandbox``, constructs AST trees,
subexpression dependency DAGs, canonical forms, SHA-256 structural
fingerprints, symmetry group generators, feature vectors, and performs
guarded symbolic equivalence comparisons.
"""

from __future__ import annotations

import ast
import hashlib
import itertools
import json
import math
import re
import time
import uuid
from dataclasses import dataclass, field
from typing import Any

import networkx as nx
import sympy as sp

from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import MathMindError, UnsupportedNotationError
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.sandbox import (
    parse_safe_equation,
    parse_safe_expression,
    split_equation,
)
from mathmind.core.schemas import (
    AnalyzeStructureInput,
    CandidateResult,
    ComputationalCost,
    EvidenceItem,
    OperatorOutput,
    ReproducibilityMetadata,
    SuggestedOperation,
)
from mathmind.knowledge.similarity import (
    compute_structural_fingerprint,
    extract_ast_tokens,
    extract_feature_vector,
)

SUPPORTED_DOMAINS: tuple[str, ...] = (
    "expression",
    "equation",
    "sequence",
    "recurrence",
    "matrix",
    "graph",
    "set_relation",
    "combinatorics",
)

_COMBINATORICS_MARKER_RE = re.compile(
    r"(!(?!=)|\b(?:factorial|binomial|comb|perm)\s*\(|\b[CP]\s*\([^()]+,[^()]+\))"
)
_RECURRENCE_CALL_RE = re.compile(
    r"\b([A-Za-z][A-Za-z0-9_]*)\s*\(\s*([A-Za-z]\w*)\s*((?:[+-]\s*\d+)?)\s*\)"
)
_EVAL_DOMAIN_NOTE = "complex principal branch (default symbol assumptions)"
_TEST_PRIMES: tuple[sp.Rational, ...] = (
    sp.Rational(2, 1),
    sp.Rational(3, 1),
    sp.Rational(5, 1),
    sp.Rational(7, 1),
    sp.Rational(11, 3),
    sp.Rational(-3, 2),
    sp.Rational(13, 5),
    sp.Rational(-5, 7),
)
# Named elementary functions are never recurrence kernels: ``y = sin(x)`` is an
# ordinary equation, not a recurrence in ``x``.
_ELEMENTARY_FUNCTION_NAMES: frozenset[str] = frozenset(
    {
        "sin",
        "cos",
        "tan",
        "cot",
        "sec",
        "csc",
        "asin",
        "acos",
        "atan",
        "sinh",
        "cosh",
        "tanh",
        "asinh",
        "acosh",
        "atanh",
        "exp",
        "log",
        "ln",
        "sqrt",
        "cbrt",
        "abs",
        "Abs",
        "factorial",
        "binomial",
        "comb",
        "perm",
        "floor",
        "ceiling",
        "ceil",
        "sign",
        "gcd",
        "lcm",
        "Mod",
        "mod",
        "Min",
        "Max",
        "min",
        "max",
        "fibonacci",
        "lucas",
        "harmonic",
        "gamma",
        "re",
        "im",
        "conjugate",
        "Rational",
        "Integer",
        "Float",
    }
)


@dataclass
class ASTNode:
    """Serializable mathematical AST node."""

    id: str
    op: str
    value: str
    children: list[ASTNode] = field(default_factory=list)

    def to_dict(self) -> dict[str, Any]:
        return {
            "id": self.id,
            "op": self.op,
            "value": self.value,
            "children": [child.to_dict() for child in self.children],
        }


@dataclass
class EngineResult:
    """Unified engine output structure convertible to ``OperatorOutput``."""

    domain: str
    canonical_form: str
    structural_fingerprint: str
    ast_tree: dict[str, Any]
    dependency_dag: dict[str, Any]
    operation_histogram: dict[str, int]
    variables: list[str]
    symmetry_group_generators: list[dict[str, str]]
    feature_vector: dict[str, float]
    ast_tokens: list[str]
    candidates: list[CandidateResult]
    evidence: list[EvidenceItem]
    mathematical_explanations: list[str]
    verification_status: VerificationStatus
    known_limitations: list[str]
    suggested_next_operations: list[SuggestedOperation]
    reproducibility: ReproducibilityMetadata
    metadata: dict[str, Any] = field(default_factory=dict)
    parsed_object: Any = None
    wall_ms: float = 0.0
    cpu_ms: float = 0.0

    def to_dict(self) -> dict[str, Any]:
        return {
            "domain": self.domain,
            "canonical_form": self.canonical_form,
            "structural_fingerprint": self.structural_fingerprint,
            "ast_tree": self.ast_tree,
            "dependency_dag": self.dependency_dag,
            "operation_histogram": self.operation_histogram,
            "variables": self.variables,
            "symmetry_group_generators": self.symmetry_group_generators,
            "feature_vector": self.feature_vector,
            "ast_tokens": self.ast_tokens,
            "candidates": [c.model_dump() for c in self.candidates],
            "evidence": [e.model_dump() for e in self.evidence],
            "mathematical_explanations": self.mathematical_explanations,
            "verification_status": self.verification_status.value,
            "known_limitations": self.known_limitations,
            "suggested_next_operations": [s.model_dump() for s in self.suggested_next_operations],
            "reproducibility": self.reproducibility.model_dump(),
            "metadata": self.metadata,
        }

    def to_operator_output(
        self,
        *,
        operator_name: str = "analyze_structure",
        input_summary: str = "",
        operation_id: str | None = None,
        iterations: int = 1,
    ) -> OperatorOutput:
        return OperatorOutput(
            operation_id=operation_id or str(uuid.uuid4()),
            operator_name=operator_name,
            input_summary=input_summary or f"{self.domain}: {self.canonical_form[:120]}",
            candidates=self.candidates,
            mathematical_explanations=self.mathematical_explanations,
            verification_status=self.verification_status,
            evidence=self.evidence,
            computational_cost=ComputationalCost(
                wall_ms=round(self.wall_ms, 4),
                cpu_ms=round(self.cpu_ms, 4),
                iterations=iterations,
                memory_peak_mb=0.0,
            ),
            known_limitations=self.known_limitations,
            reproducibility=self.reproducibility,
            suggested_next_operations=self.suggested_next_operations,
        )


def _split_top_level_args(arg_str: str) -> list[str]:
    parts: list[str] = []
    depth = 0
    start = 0
    for idx, ch in enumerate(arg_str):
        if ch in ("(", "["):
            depth += 1
        elif ch in (")", "]"):
            depth -= 1
        elif ch == "," and depth == 0:
            parts.append(arg_str[start:idx].strip())
            start = idx + 1
    tail = arg_str[start:].strip()
    if tail:
        parts.append(tail)
    return parts


def rewrite_combinatorics_notation(text: str) -> str:
    """Rewrite ``C(n, k)`` to ``binomial(n, k)`` and ``P(n, k)`` to factorial ratio."""
    pattern = re.compile(r"\b([CP])\s*\(")
    out = text
    search_from = 0
    while True:
        match = pattern.search(out, search_from)
        if not match:
            return out
        fn = match.group(1)
        open_idx = match.end() - 1
        depth = 0
        close_idx = -1
        for i in range(open_idx, len(out)):
            if out[i] == "(":
                depth += 1
            elif out[i] == ")":
                depth -= 1
                if depth == 0:
                    close_idx = i
                    break
        if close_idx == -1:
            raise UnsupportedNotationError(
                f"Unclosed parenthesis in combinatorics call {fn}(...)",
                token=fn,
                position=match.start(),
            )
        inner = out[open_idx + 1 : close_idx]
        args = _split_top_level_args(inner)
        if len(args) != 2:
            if fn == "C":
                raise UnsupportedNotationError(
                    "Combinatorial C(n, k) requires exactly 2 arguments",
                    token="C",
                    position=match.start(),
                )
            search_from = match.end()
            continue
        n_arg, k_arg = args
        if fn == "C":
            replacement = f"binomial({n_arg}, {k_arg})"
        else:
            replacement = f"(factorial({n_arg}) / factorial(({n_arg}) - ({k_arg})))"
        out = f"{out[: match.start()]}{replacement}{out[close_idx + 1 :]}"
        search_from = match.start() + len(replacement)


def _try_parse_literal_structure(expr_str: str) -> Any | None:
    stripped = expr_str.strip()
    if not (stripped.startswith("[") and stripped.endswith("]")):
        return None
    try:
        return ast.literal_eval(stripped)
    except (ValueError, SyntaxError):
        return None


def _recurrence_call_offsets(expression: str) -> dict[tuple[str, str], set[int]]:
    """Group indexed calls in ``expression`` by (function, index variable) with shifts."""
    grouped: dict[tuple[str, str], set[int]] = {}
    for fn, iv, off in _RECURRENCE_CALL_RE.findall(expression):
        if fn in _ELEMENTARY_FUNCTION_NAMES:
            continue
        offset = int(off.replace(" ", "")) if off else 0
        grouped.setdefault((fn, iv), set()).add(offset)
    return grouped


def _looks_like_recurrence(expression: str, data: dict[str, Any]) -> bool:
    """Return True only when the input carries genuine recurrence structure.

    A single ``f(x)``-shaped call (``y = sin(x)``, ``f(x) = x**2 + 1``) is an
    ordinary equation. A recurrence requires at least two distinct shifts of
    the same indexed function (``a(n)`` and ``a(n+1)``), an explicit
    ``initial_conditions`` hint, or explicit recurrence payload keys (handled
    by the caller).
    """
    grouped = _recurrence_call_offsets(expression)
    if not grouped:
        return False
    if any(len(offsets) >= 2 for offsets in grouped.values()):
        return True
    return bool(data.get("initial_conditions"))


def detect_domain(expression: str | None, payload: dict[str, Any] | None = None) -> str:
    """Deterministically detect the mathematical domain of an input."""
    data = payload or {}
    if "matrix" in data:
        return "matrix"
    if any(k in data for k in ("edges", "adjacency", "adjacency_matrix")):
        return "graph"
    if any(k in data for k in ("elements", "pairs", "relation")):
        return "set_relation"
    if any(k in data for k in ("coefficients", "recurrence")):
        return "recurrence"
    if "sequence" in data:
        return "sequence"

    if expression is not None and expression.strip():
        lit = _try_parse_literal_structure(expression)
        if isinstance(lit, list):
            if lit and all(isinstance(row, list) for row in lit):
                return "matrix"
            return "sequence"

        lhs_str, rhs_str = split_equation(expression)
        if rhs_str is not None:
            if _looks_like_recurrence(expression, data):
                return "recurrence"
            return "equation"
        if _COMBINATORICS_MARKER_RE.search(lhs_str):
            return "combinatorics"
        return "expression"

    raise UnsupportedNotationError(
        "No mathematical expression or structured payload provided"
    )


def _sympy_to_ast_node(expr: sp.Basic, counter: list[int]) -> ASTNode:
    node_id = f"n_{counter[0]}"
    counter[0] += 1
    op_name = type(expr).__name__
    if not expr.args:
        return ASTNode(id=node_id, op=op_name, value=str(expr), children=[])
    children = [_sympy_to_ast_node(arg, counter) for arg in expr.args]
    return ASTNode(id=node_id, op=op_name, value=str(expr), children=children)


def _build_sympy_dependency_dag(expr: sp.Basic) -> dict[str, Any]:
    """Build a deduplicated subexpression DAG for a SymPy expression."""
    seen: dict[str, str] = {}
    nodes: list[dict[str, Any]] = []
    edges: list[dict[str, str]] = []
    edge_set: set[tuple[str, str]] = set()

    def _walk(sub: sp.Basic) -> tuple[str, int]:
        key = f"{type(sub).__name__}::{sp.srepr(sub)}"
        if key in seen:
            existing_id = seen[key]
            existing_depth = next(
                (n["depth"] for n in nodes if n["id"] == existing_id), 1
            )
            return existing_id, existing_depth

        if not sub.args:
            node_id = f"dag_{len(nodes)}"
            seen[key] = node_id
            nodes.append(
                {
                    "id": node_id,
                    "op": type(sub).__name__,
                    "expr": str(sub),
                    "depth": 1,
                }
            )
            return node_id, 1

        child_ids: list[str] = []
        max_child_depth = 0
        for arg in sub.args:
            cid, cdepth = _walk(arg)
            child_ids.append(cid)
            if cdepth > max_child_depth:
                max_child_depth = cdepth

        node_id = f"dag_{len(nodes)}"
        seen[key] = node_id
        nodes.append(
            {
                "id": node_id,
                "op": type(sub).__name__,
                "expr": str(sub),
                "depth": max_child_depth + 1,
            }
        )
        for cid in child_ids:
            if (node_id, cid) not in edge_set:
                edge_set.add((node_id, cid))
                edges.append({"from": node_id, "to": cid, "relation": "DEPENDS_ON"})
        return node_id, max_child_depth + 1

    _walk(expr)
    return {"nodes": nodes, "edges": edges}


def _collect_operation_histogram(expr: sp.Basic) -> dict[str, int]:
    hist: dict[str, int] = {}

    def _visit(node: sp.Basic) -> None:
        name = type(node).__name__
        if not isinstance(node, (sp.Symbol, sp.Integer, sp.Rational, sp.Float)):
            hist[name] = hist.get(name, 0) + 1
        for arg in node.args:
            _visit(arg)

    _visit(expr)
    return dict(sorted(hist.items()))


def _safe_canonical_sympy(expr: sp.Expr) -> sp.Expr:
    """Normalize a SymPy expression safely without triggering exponential blowup."""
    try:
        max_pow = 0
        for p in expr.atoms(sp.Pow):
            if p.exp.is_Integer:
                max_pow = max(max_pow, abs(int(p.exp)))
        if max_pow <= 25 and int(sp.count_ops(expr)) <= 120:
            expanded = sp.expand(expr)
            if int(sp.count_ops(expanded)) <= 512:
                return expanded
    except Exception:
        pass
    return expr


def _compute_variable_symmetries(expr: sp.Expr) -> list[dict[str, str]]:
    """Find generating variable permutations that leave ``expr`` invariant."""
    symbols = sorted(
        (s for s in expr.free_symbols if isinstance(s, sp.Symbol)),
        key=lambda s: s.name,
    )
    if len(symbols) < 2 or len(symbols) > 6:
        return []

    sample_pts = [
        {s: _TEST_PRIMES[i % len(_TEST_PRIMES)] + i for i, s in enumerate(symbols)}
    ]
    generators: list[dict[str, str]] = []

    def _is_invariant(mapping: dict[sp.Symbol, sp.Symbol]) -> bool:
        try:
            permuted = expr.subs(mapping, simultaneous=True)
            for pt in sample_pts:
                v_orig = complex(expr.evalf(subs=pt))
                v_perm = complex(permuted.evalf(subs=pt))
                if abs(v_orig - v_perm) > 1e-8 * max(1.0, abs(v_orig)):
                    return False
        except Exception:
            pass
        try:
            return sp.simplify(expr.subs(mapping, simultaneous=True) - expr) == 0
        except Exception:
            return False

    # Check adjacent and pairwise transpositions first (generators of symmetric group)
    for i in range(len(symbols)):
        for j in range(i + 1, len(symbols)):
            si, sj = symbols[i], symbols[j]
            mapping = {si: sj, sj: si}
            if _is_invariant(mapping):
                generators.append({si.name: sj.name, sj.name: si.name})

    # If no transposition fixed the expression and n <= 5, check cyclic shifts
    if not generators and len(symbols) <= 5:
        for shift in range(1, len(symbols)):
            mapping = {
                symbols[k]: symbols[(k + shift) % len(symbols)]
                for k in range(len(symbols))
            }
            if _is_invariant(mapping):
                generators.append({k.name: v.name for k, v in mapping.items()})
                break

    if len(symbols) <= 4 and not generators:
        for perm in itertools.permutations(symbols):
            if list(perm) == symbols:
                continue
            mapping = dict(zip(symbols, perm))
            if _is_invariant(mapping):
                generators.append({k.name: v.name for k, v in mapping.items()})
                break

    return generators


def check_symbolic_equivalence(
    lhs_expr: sp.Expr,
    rhs_expr: sp.Expr,
    *,
    lhs_label: str = "lhs",
    rhs_label: str = "rhs",
) -> tuple[VerificationStatus, EvidenceItem]:
    """Compare two SymPy expressions via exact trial points + exact simplification.

    Returns ``VerificationStatus.CANDIDATE`` (never ``VERIFIED``) when the
    difference simplifies to zero, ``VerificationStatus.REFUTED`` only with
    mathematical evidence (a non-zero constant difference or an evaluated trial
    point whose high-precision mismatch is far above the error bound), and
    ``VerificationStatus.INCONCLUSIVE`` otherwise.

    A non-zero ``simplify`` normal form is *not* a proof of non-equivalence:
    ``simplify`` is a rewriting heuristic, not a decision procedure. Trial
    points are substituted exactly and evaluated at 50 digits, and symbols
    carry SymPy's default (complex) assumptions, so verdicts are over the
    complex principal branch unless the caller restricts the domain.
    """
    diff = lhs_expr - rhs_expr
    symbols = sorted(
        (s for s in diff.free_symbols if isinstance(s, sp.Symbol)),
        key=lambda s: s.name,
    )

    def _refuted(
        description: str, witness: dict[str, str], trials: int
    ) -> tuple[VerificationStatus, EvidenceItem]:
        return (
            VerificationStatus.REFUTED,
            EvidenceItem(
                kind="counterexample",
                description=description,
                symbolic_check=False,
                numerical_trials=trials,
                counterexample=witness,
            ),
        )

    if not symbols:
        try:
            simplified_const = sp.simplify(diff)
            if simplified_const == 0:
                return (
                    VerificationStatus.CANDIDATE,
                    EvidenceItem(
                        kind="symbolic_equivalence",
                        description="Constant expressions are exactly equal (pending Lean 4 check for formal VERIFIED)",
                        symbolic_check=True,
                        numerical_trials=1,
                        data={"simplified_diff": "0", "domain": _EVAL_DOMAIN_NOTE},
                    ),
                )
            numeric_const = sp.N(simplified_const, 50)
            if numeric_const.is_number and abs(complex(numeric_const)) > 1e-30:
                return _refuted(
                    f"{lhs_label} and {rhs_label} evaluate to different constants",
                    {
                        "difference": str(simplified_const),
                        "numeric_diff": str(numeric_const),
                    },
                    1,
                )
        except Exception:
            pass

    trials_run = 0
    for offset in range(len(_TEST_PRIMES)):
        subs = {
            sym: _TEST_PRIMES[(offset + idx) % len(_TEST_PRIMES)]
            for idx, sym in enumerate(symbols)
        }
        try:
            lhs_val = sp.N(lhs_expr.subs(subs), 50)
            rhs_val = sp.N(rhs_expr.subs(subs), 50)
            diff_val = sp.N(diff.subs(subs), 50)
            undefined = (sp.nan, sp.zoo, sp.oo, -sp.oo)
            if not (lhs_val.is_number and rhs_val.is_number and diff_val.is_number):
                continue
            if lhs_val.has(*undefined) or rhs_val.has(*undefined) or diff_val.has(*undefined):
                continue
            trials_run += 1
            if diff_val.is_zero:
                continue
            scale = max(1.0, abs(complex(lhs_val)), abs(complex(rhs_val)))
            # A 50-digit evaluation leaves ~1e-48 relative error; 1e-25 is a
            # conservative threshold so a true identity can never be refuted.
            if abs(complex(diff_val)) > 1e-25 * scale:
                witness = {k.name: str(v) for k, v in subs.items()}
                witness["lhs_value"] = str(lhs_val)
                witness["rhs_value"] = str(rhs_val)
                return _refuted(
                    "Multi-point high-precision numerical check found a verified counterexample",
                    witness,
                    trials_run,
                )
        except Exception:
            continue

    try:
        simplified = sp.simplify(diff)
    except Exception as exc:
        return (
            VerificationStatus.INCONCLUSIVE,
            EvidenceItem(
                kind="symbolic_equivalence",
                description=f"Symbolic equivalence check inconclusive: {exc}",
                symbolic_check=None,
                numerical_trials=trials_run,
            ),
        )

    if simplified == 0:
        return (
            VerificationStatus.CANDIDATE,
            EvidenceItem(
                kind="symbolic_equivalence",
                description="Symbolic simplification confirmed simplify(lhs - rhs) == 0 (pending Lean 4 check for formal VERIFIED)",
                symbolic_check=True,
                numerical_trials=trials_run,
                data={"simplified_diff": "0", "domain": _EVAL_DOMAIN_NOTE},
            ),
        )
    if getattr(simplified, "equals", lambda x: False)(0):
        # equals(0) is itself a numerical heuristic: it may only strengthen an
        # undecided result to CANDIDATE, never justify REFUTED.
        return (
            VerificationStatus.CANDIDATE,
            EvidenceItem(
                kind="symbolic_equivalence",
                description="SymPy equals(0) heuristic indicates equivalence (pending Lean 4 check for formal VERIFIED)",
                symbolic_check=True,
                numerical_trials=trials_run,
                data={
                    "simplified_diff": str(simplified),
                    "method": "equals heuristic",
                    "domain": _EVAL_DOMAIN_NOTE,
                },
            ),
        )
    if simplified.is_number:
        numeric = sp.N(simplified, 50)
        if numeric.is_number and abs(complex(numeric)) > 1e-30:
            return _refuted(
                f"{lhs_label} and {rhs_label} differ by the non-zero constant {simplified}",
                {"difference": str(simplified), "numeric_diff": str(numeric)},
                trials_run,
            )
    return (
        VerificationStatus.INCONCLUSIVE,
        EvidenceItem(
            kind="symbolic_equivalence",
            description=(
                f"Equivalence undecided: simplify(lhs - rhs) = {simplified} is non-zero, but a "
                "non-zero normal form is not a proof of non-equivalence and no verified "
                "counterexample was found"
            ),
            symbolic_check=None,
            numerical_trials=trials_run,
            data={
                "simplified_diff": str(simplified),
                "domain": _EVAL_DOMAIN_NOTE,
            },
        ),
    )


def _parse_scalar_entry(val: Any) -> sp.Expr:
    if isinstance(val, bool):
        raise UnsupportedNotationError("Boolean values are not valid matrix/sequence scalars")
    if isinstance(val, sp.Basic):
        return val
    if isinstance(val, int):
        return sp.Integer(val)
    if isinstance(val, float):
        if not math.isfinite(val):
            raise UnsupportedNotationError("Non-finite numeric entries are not supported")
        return sp.nsimplify(val, rational=False) if val.is_integer() else sp.Float(val)
    if isinstance(val, str):
        return parse_safe_expression(val)
    raise UnsupportedNotationError(f"Unsupported scalar entry type: {type(val).__name__}")


def _parse_matrix(expression: str | None, payload: dict[str, Any]) -> sp.Matrix:
    raw = payload.get("matrix")
    if raw is None and expression is not None:
        raw = _try_parse_literal_structure(expression)
    if not isinstance(raw, list) or not raw:
        raise UnsupportedNotationError("Matrix payload must be a non-empty 2D list")
    row_len: int | None = None
    rows: list[list[sp.Expr]] = []
    for row in raw:
        if not isinstance(row, list) or not row:
            raise UnsupportedNotationError("Each matrix row must be a non-empty list")
        if row_len is None:
            row_len = len(row)
        elif len(row) != row_len:
            raise UnsupportedNotationError("Matrix rows must all have equal length")
        rows.append([_parse_scalar_entry(cell) for cell in row])
    return sp.Matrix(rows)


def _parse_graph(payload: dict[str, Any]) -> tuple[nx.Graph, bool]:
    directed = bool(payload.get("directed", False))
    graph: nx.Graph = nx.DiGraph() if directed else nx.Graph()

    if "nodes" in payload and isinstance(payload["nodes"], list):
        graph.add_nodes_from(payload["nodes"])

    if "edges" in payload:
        edges = payload["edges"]
        if not isinstance(edges, list):
            raise UnsupportedNotationError("Graph 'edges' must be a list")
        for edge in edges:
            if isinstance(edge, (list, tuple)) and len(edge) == 2:
                graph.add_edge(edge[0], edge[1])
            elif isinstance(edge, (list, tuple)) and len(edge) == 3:
                graph.add_edge(edge[0], edge[1], weight=edge[2])
            else:
                raise UnsupportedNotationError(
                    "Each graph edge must be a 2-tuple (u, v) or 3-tuple (u, v, w)"
                )
        return graph, directed

    adj = payload.get("adjacency", payload.get("adjacency_matrix"))
    if adj is not None:
        if not isinstance(adj, list) or not adj or not all(isinstance(r, list) for r in adj):
            raise UnsupportedNotationError("Graph adjacency matrix must be a non-empty 2D list")
        n = len(adj)
        if any(len(r) != n for r in adj):
            raise UnsupportedNotationError("Graph adjacency matrix must be square")
        graph.add_nodes_from(range(n))
        for i in range(n):
            for j in range(n):
                if adj[i][j]:
                    if directed or i <= j:
                        graph.add_edge(i, j, weight=adj[i][j])
        return graph, directed

    raise UnsupportedNotationError("Graph input must provide 'edges' or 'adjacency'")


def _parse_sequence(expression: str | None, payload: dict[str, Any]) -> list[sp.Expr]:
    seq = payload.get("sequence")
    if seq is None and expression is not None:
        seq = _try_parse_literal_structure(expression)
    if not isinstance(seq, list) or not seq:
        raise UnsupportedNotationError("Sequence input must be a non-empty list")
    return [_parse_scalar_entry(item) for item in seq]


def _parse_set_relation(payload: dict[str, Any]) -> tuple[list[Any], list[tuple[Any, Any]]]:
    elements = payload.get("elements")
    pairs_raw = payload.get("pairs", payload.get("relation"))
    if not isinstance(elements, list) or not isinstance(pairs_raw, list):
        raise UnsupportedNotationError(
            "Set/relation domain requires 'elements' (list) and 'pairs' (list of 2-element pairs)"
        )
    elem_set = set(elements)
    pairs: list[tuple[Any, Any]] = []
    for pair in pairs_raw:
        if not isinstance(pair, (list, tuple)) or len(pair) != 2:
            raise UnsupportedNotationError("Each relation pair must have exactly 2 elements")
        u, v = pair[0], pair[1]
        if u not in elem_set or v not in elem_set:
            raise UnsupportedNotationError(
                f"Relation pair {(u, v)!r} references element outside carrier set"
            )
        pairs.append((u, v))
    return list(elements), pairs


def parse_and_analyze(
    *,
    expression: str | None = None,
    domain: str = "auto",
    payload: dict[str, Any] | None = None,
    compare_with: str | None = None,
) -> EngineResult:
    """Parse and analyze any supported mathematical object (Module A core)."""
    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    data = dict(payload or {})
    if domain not in ("auto",) + SUPPORTED_DOMAINS:
        raise UnsupportedNotationError(
            f"Unsupported domain {domain!r}; expected one of {SUPPORTED_DOMAINS}",
            token=domain,
        )

    resolved_domain = detect_domain(expression, data) if domain == "auto" else domain
    known_limitations: list[str] = []
    evidence: list[EvidenceItem] = []
    explanations: list[str] = []
    suggested: list[SuggestedOperation] = []
    metadata: dict[str, Any] = {"resolved_domain": resolved_domain}
    status = VerificationStatus.CANDIDATE

    ast_tree: dict[str, Any]
    dag: dict[str, Any]
    op_hist: dict[str, int]
    variables: list[str]
    symmetries: list[dict[str, str]]
    canonical_form: str
    parsed_object: Any
    expr_for_compare: sp.Expr | None = None

    if resolved_domain in ("expression", "combinatorics"):
        if not expression:
            raise UnsupportedNotationError(f"Domain {resolved_domain!r} requires 'expression'")
        prepared = rewrite_combinatorics_notation(expression)
        sym_expr = parse_safe_expression(prepared)
        canon_expr = _safe_canonical_sympy(sym_expr)
        canonical_form = str(canon_expr)
        parsed_object = sym_expr
        expr_for_compare = sym_expr
        ast_tree = _sympy_to_ast_node(sym_expr, [0]).to_dict()
        dag = _build_sympy_dependency_dag(sym_expr)
        op_hist = _collect_operation_histogram(sym_expr)
        variables = sorted(s.name for s in sym_expr.free_symbols if isinstance(s, sp.Symbol))
        symmetries = _compute_variable_symmetries(sym_expr)
        metadata["sympy_srepr"] = sp.srepr(canon_expr)
        metadata["operation_count"] = int(sp.count_ops(sym_expr))
        explanations.append(
            f"Parsed {resolved_domain} into canonical SymPy form '{canonical_form}' with {len(variables)} free variable(s)."
        )
        if symmetries:
            explanations.append(f"Detected {len(symmetries)} variable symmetry generator(s).")
        suggested.append(
            SuggestedOperation(
                operator_name="search_representations",
                reason="Explore algebraic/variable-change representations of this expression",
                suggested_parameters={"expression": expression, "domain": resolved_domain},
            )
        )

    elif resolved_domain == "equation":
        if not expression:
            raise UnsupportedNotationError("Domain 'equation' requires 'expression'")
        prepared = rewrite_combinatorics_notation(expression)
        lhs_expr, rhs_expr = parse_safe_equation(prepared)
        if rhs_expr is None:
            raise UnsupportedNotationError("Equation domain requires '=' between LHS and RHS")
        diff_expr = _safe_canonical_sympy(lhs_expr - rhs_expr)
        canonical_form = f"{diff_expr} = 0"
        parsed_object = (lhs_expr, rhs_expr)
        expr_for_compare = lhs_expr - rhs_expr
        eq_node = sp.Eq(lhs_expr, rhs_expr, evaluate=False)
        ast_tree = _sympy_to_ast_node(eq_node, [0]).to_dict()
        dag = _build_sympy_dependency_dag(eq_node)
        op_hist = _collect_operation_histogram(eq_node)
        variables = sorted(
            s.name for s in (lhs_expr - rhs_expr).free_symbols if isinstance(s, sp.Symbol)
        )
        symmetries = _compute_variable_symmetries(lhs_expr - rhs_expr)
        metadata["lhs"] = str(lhs_expr)
        metadata["rhs"] = str(rhs_expr)
        metadata["normalized_difference"] = str(diff_expr)
        explanations.append(
            f"Parsed equation and normalized to residual '{canonical_form}'."
        )
        suggested.append(
            SuggestedOperation(
                operator_name="attack_conjecture",
                reason="Test whether equation holds identically or admits counterexamples",
                suggested_parameters={"conjecture": expression},
            )
        )

    elif resolved_domain == "sequence":
        seq_exprs = _parse_sequence(expression, data)
        parsed_object = seq_exprs
        canonical_form = "[" + ", ".join(str(x) for x in seq_exprs) + "]"
        root = ASTNode(
            id="n_0",
            op="Sequence",
            value=canonical_form,
            children=[
                ASTNode(id=f"n_{i + 1}", op="Term", value=str(term))
                for i, term in enumerate(seq_exprs)
            ],
        )
        ast_tree = root.to_dict()
        dag_nodes = [{"id": "dag_root", "op": "Sequence", "expr": canonical_form, "depth": 2}]
        dag_edges = []
        for i, term in enumerate(seq_exprs):
            tid = f"dag_{i}"
            dag_nodes.append({"id": tid, "op": type(term).__name__, "expr": str(term), "depth": 1})
            dag_edges.append({"from": "dag_root", "to": tid, "relation": "DEPENDS_ON"})
        dag = {"nodes": dag_nodes, "edges": dag_edges}
        op_hist = {"Sequence": 1, "Term": len(seq_exprs)}
        variables = sorted(
            {s.name for term in seq_exprs for s in term.free_symbols if isinstance(s, sp.Symbol)}
        )
        symmetries = []
        metadata["length"] = len(seq_exprs)
        explanations.append(f"Parsed sequence of length {len(seq_exprs)}: {canonical_form}.")
        suggested.append(
            SuggestedOperation(
                operator_name="find_recursive_structure",
                reason="Detect linear recurrence, finite-difference polynomial, or generating function",
                suggested_parameters={"sequence": [str(x) for x in seq_exprs]},
            )
        )

    elif resolved_domain == "recurrence":
        coeffs = data.get("coefficients")
        init_conds = data.get("initial_conditions", {})
        if expression:
            lhs_expr, rhs_expr = parse_safe_equation(expression)
            parsed_object = {"lhs": lhs_expr, "rhs": rhs_expr, "initial_conditions": init_conds}
            eq_obj: sp.Basic = sp.Eq(lhs_expr, rhs_expr, evaluate=False) if rhs_expr is not None else lhs_expr
            canonical_form = (
                f"{lhs_expr} = {rhs_expr}" if rhs_expr is not None else str(lhs_expr)
            )
            ast_tree = _sympy_to_ast_node(eq_obj, [0]).to_dict()
            dag = _build_sympy_dependency_dag(eq_obj)
            op_hist = _collect_operation_histogram(eq_obj)
            variables = sorted(s.name for s in eq_obj.free_symbols if isinstance(s, sp.Symbol))
            calls = [
                (fn, iv)
                for fn, iv, _ in _RECURRENCE_CALL_RE.findall(expression)
                if fn not in _ELEMENTARY_FUNCTION_NAMES
            ]
            metadata["recurrence_calls"] = [{"func": fn, "index_var": iv} for fn, iv in calls]
            metadata["initial_conditions"] = init_conds
        elif isinstance(coeffs, list) and coeffs:
            coeff_exprs = [_parse_scalar_entry(c) for c in coeffs]
            parsed_object = {"coefficients": coeff_exprs, "initial_conditions": init_conds}
            order = len(coeff_exprs)
            rhs_terms = [
                f"({c})*a(n+{order - 1 - i})" for i, c in enumerate(coeff_exprs)
            ]
            canonical_form = f"a(n+{order}) = " + " + ".join(rhs_terms)
            ast_tree = ASTNode(
                id="n_0",
                op="Recurrence",
                value=canonical_form,
                children=[
                    ASTNode(id=f"n_{i + 1}", op="Coefficient", value=str(c))
                    for i, c in enumerate(coeff_exprs)
                ],
            ).to_dict()
            dag = {
                "nodes": [{"id": "dag_0", "op": "Recurrence", "expr": canonical_form, "depth": 1}],
                "edges": [],
            }
            op_hist = {"Recurrence": 1, "Coefficient": order}
            variables = ["n"]
            metadata["order"] = order
            metadata["coefficients"] = [str(c) for c in coeff_exprs]
            metadata["initial_conditions"] = init_conds
        else:
            raise UnsupportedNotationError(
                "Recurrence domain requires an equation expression or 'coefficients' list"
            )
        symmetries = []
        explanations.append(f"Parsed recurrence relation '{canonical_form}'.")
        suggested.append(
            SuggestedOperation(
                operator_name="search_representations",
                reason="Derive companion matrix or rational generating function",
                suggested_parameters={"expression": expression, "domain": "recurrence", "payload": data},
            )
        )

    elif resolved_domain == "matrix":
        mat = _parse_matrix(expression, data)
        parsed_object = mat
        rows, cols = mat.rows, mat.cols
        canonical_form = json.dumps([[str(mat[i, j]) for j in range(cols)] for i in range(rows)])
        ast_tree = ASTNode(
            id="n_0",
            op="Matrix",
            value=f"{rows}x{cols}",
            children=[
                ASTNode(
                    id=f"n_r{i}",
                    op="Row",
                    value=str([str(mat[i, j]) for j in range(cols)]),
                )
                for i in range(rows)
            ],
        ).to_dict()
        dag = {
            "nodes": [{"id": "dag_0", "op": "Matrix", "expr": canonical_form, "depth": 1}],
            "edges": [],
        }
        op_hist = {"Matrix": 1, "Entry": rows * cols}
        variables = sorted(s.name for s in mat.free_symbols if isinstance(s, sp.Symbol))
        symmetries = []
        metadata["shape"] = [rows, cols]
        metadata["is_square"] = rows == cols
        if rows == cols:
            metadata["is_symmetric"] = bool(mat.equals(mat.T))
            try:
                metadata["trace"] = str(sp.simplify(mat.trace()))
                if rows <= 5:
                    metadata["determinant"] = str(sp.simplify(mat.det()))
            except Exception:
                pass
        explanations.append(f"Parsed {rows}x{cols} symbolic matrix.")
        suggested.append(
            SuggestedOperation(
                operator_name="discover_invariants",
                reason="Extract trace, determinant, characteristic polynomial, and spectral invariants",
                suggested_parameters={
                    "system_type": "matrix",
                    "matrix": [[str(mat[i, j]) for j in range(cols)] for i in range(rows)],
                },
            )
        )

    elif resolved_domain == "graph":
        graph, directed = _parse_graph(data)
        parsed_object = graph
        sorted_nodes = sorted(graph.nodes(), key=lambda x: str(x))
        sorted_edges = sorted(
            (
                (str(u), str(v))
                if directed or str(u) <= str(v)
                else (str(v), str(u))
            )
            for u, v in graph.edges()
        )
        canonical_form = json.dumps(
            {"directed": directed, "nodes": [str(n) for n in sorted_nodes], "edges": sorted_edges}
        )
        ast_tree = ASTNode(
            id="n_0",
            op="DiGraph" if directed else "Graph",
            value=f"|V|={graph.number_of_nodes()}, |E|={graph.number_of_edges()}",
            children=[
                ASTNode(id=f"n_e{i}", op="Edge", value=f"{u}->{v}" if directed else f"{u}-{v}")
                for i, (u, v) in enumerate(sorted_edges)
            ],
        ).to_dict()
        dag = {
            "nodes": [{"id": "dag_0", "op": "Graph", "expr": canonical_form, "depth": 1}],
            "edges": [],
        }
        op_hist = {"Graph": 1, "Node": graph.number_of_nodes(), "Edge": graph.number_of_edges()}
        variables = []
        symmetries = []
        metadata["directed"] = directed
        metadata["num_nodes"] = graph.number_of_nodes()
        metadata["num_edges"] = graph.number_of_edges()
        metadata["degree_sequence"] = sorted(d for _, d in graph.degree())
        explanations.append(
            f"Parsed {'directed' if directed else 'undirected'} graph with {graph.number_of_nodes()} vertices and {graph.number_of_edges()} edges."
        )
        suggested.append(
            SuggestedOperation(
                operator_name="discover_invariants",
                reason="Compute topological, parity, bipartiteness, and Laplacian spectral invariants",
                suggested_parameters={
                    "system_type": "graph",
                    "edges": [[u, v] for u, v in graph.edges()],
                },
            )
        )

    else:  # set_relation
        elements, pairs = _parse_set_relation(data)
        parsed_object = {"elements": elements, "pairs": pairs}
        norm_elems = sorted(elements, key=str)
        norm_pairs = sorted((str(u), str(v)) for u, v in pairs)
        canonical_form = json.dumps({"elements": [str(e) for e in norm_elems], "pairs": norm_pairs})
        ast_tree = ASTNode(
            id="n_0",
            op="SetRelation",
            value=f"|S|={len(elements)}, |R|={len(pairs)}",
            children=[
                ASTNode(id=f"n_p{i}", op="Pair", value=f"({u}, {v})")
                for i, (u, v) in enumerate(norm_pairs)
            ],
        ).to_dict()
        dag = {
            "nodes": [{"id": "dag_0", "op": "SetRelation", "expr": canonical_form, "depth": 1}],
            "edges": [],
        }
        op_hist = {"SetRelation": 1, "Element": len(elements), "Pair": len(pairs)}
        variables = []
        symmetries = []
        pair_set = set(pairs)
        reflexive = all((x, x) in pair_set for x in elements)
        symmetric = all((v, u) in pair_set for u, v in pairs)
        antisymmetric = all((v, u) not in pair_set or u == v for u, v in pairs)
        transitive = all(
            (u, w) in pair_set
            for u, v in pairs
            for v2, w in pairs
            if v == v2
        )
        metadata.update(
            {
                "cardinality": len(elements),
                "pair_count": len(pairs),
                "reflexive": reflexive,
                "symmetric": symmetric,
                "antisymmetric": antisymmetric,
                "transitive": transitive,
            }
        )
        explanations.append(
            f"Parsed finite relation on {len(elements)} elements ({len(pairs)} pairs): "
            f"reflexive={reflexive}, symmetric={symmetric}, antisymmetric={antisymmetric}, transitive={transitive}."
        )

    # Optional equivalence comparison (`compare_with`)
    if compare_with is not None:
        if expr_for_compare is None:
            known_limitations.append(
                "compare_with is only supported for symbolic expression, equation, and combinatorics domains."
            )
        else:
            cmp_prepared = rewrite_combinatorics_notation(compare_with)
            cmp_lhs, cmp_rhs = parse_safe_equation(cmp_prepared)
            cmp_target = (cmp_lhs - cmp_rhs) if cmp_rhs is not None else cmp_lhs
            cmp_status, cmp_evidence = check_symbolic_equivalence(
                expr_for_compare,
                cmp_target,
                lhs_label=expression or canonical_form,
                rhs_label=compare_with,
            )
            status = cmp_status
            evidence.append(cmp_evidence)
            explanations.append(cmp_evidence.description)
    else:
        evidence.append(
            EvidenceItem(
                kind="structural_parse",
                description=f"Deterministic structural parse completed for domain '{resolved_domain}'",
                symbolic_check=True if expr_for_compare is not None else None,
                data={"fingerprint_prefix": compute_structural_fingerprint(canonical_form, resolved_domain)[:16]},
            )
        )

    fingerprint = compute_structural_fingerprint(canonical_form, resolved_domain)
    ast_tokens = extract_ast_tokens(canonical_form)
    feature_vec = extract_feature_vector(canonical_form, resolved_domain)
    for k, v in op_hist.items():
        feature_vec[f"ast_op:{k}"] = float(v)

    if len(variables) > 6:
        known_limitations.append(
            "Symmetry group generator search is bounded to <= 6 variables for tractability."
        )
    if status == VerificationStatus.CANDIDATE:
        known_limitations.append(
            "Symbolic analysis produces CANDIDATE results only; formal proof requires Lean 4 verification."
        )

    cand_id = hashlib.sha256(f"{fingerprint}::cand".encode("utf-8")).hexdigest()[:16]
    candidates = [
        CandidateResult(
            id=cand_id,
            title=f"Canonical {resolved_domain} structure",
            domain=resolved_domain,
            expression=expression or canonical_form,
            canonical_form=canonical_form,
            score=1.0 if status != VerificationStatus.REFUTED else 0.0,
            verification_status=status,
            holding_conditions=[],
            formalizable_lean=None,
            metadata={
                "structural_fingerprint": fingerprint,
                "variables": variables,
                "symmetry_group_generators": symmetries,
                **metadata,
            },
        )
    ]

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0
    repro = build_reproducibility_metadata(
        input_data={"expression": expression, "domain": domain, "payload": data, "compare_with": compare_with},
        algorithm="module_a_structural_parser",
        algorithm_version="1.0.0",
        parameters={"resolved_domain": resolved_domain},
        output_data={"canonical_form": canonical_form, "structural_fingerprint": fingerprint},
        verification_status=status,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    return EngineResult(
        domain=resolved_domain,
        canonical_form=canonical_form,
        structural_fingerprint=fingerprint,
        ast_tree=ast_tree,
        dependency_dag=dag,
        operation_histogram=op_hist,
        variables=variables,
        symmetry_group_generators=symmetries,
        feature_vector=feature_vec,
        ast_tokens=ast_tokens,
        candidates=candidates,
        evidence=evidence,
        mathematical_explanations=explanations,
        verification_status=status,
        known_limitations=known_limitations,
        suggested_next_operations=suggested,
        reproducibility=repro,
        metadata=metadata,
        parsed_object=parsed_object,
        wall_ms=wall_ms,
        cpu_ms=cpu_ms,
    )


def run_structure_analysis(inp: AnalyzeStructureInput | dict[str, Any]) -> EngineResult:
    """Entrypoint accepting ``AnalyzeStructureInput`` or dict and returning ``EngineResult``."""
    try:
        parsed_inp = (
            inp if isinstance(inp, AnalyzeStructureInput) else AnalyzeStructureInput.model_validate(inp)
        )
        return parse_and_analyze(
            expression=parsed_inp.expression,
            domain=parsed_inp.domain,
            payload=parsed_inp.payload,
            compare_with=parsed_inp.compare_with,
        )
    except MathMindError:
        raise
    except Exception as exc:
        raise UnsupportedNotationError(f"Failed to analyze mathematical structure: {exc}") from exc
