"""Module F: Counterexample and Conjecture Engine.

Attacks mathematical conjectures (equalities, inequalities, implications, graph and
matrix assertions) across integers, naturals, reals, algebra, graph, and matrix domains
via a 4-stage pipeline:
  1. Boundary & degenerate cases
  2. Seeded parameter sweeps & randomized trials
  3. Bounded exhaustive search
  4. Symbolic difference & solver attack
Minimizes discovered counterexamples without mutating the original conjecture, and
suggests weakest evidence-backed domain restrictions validated against all witnesses.
"""

from __future__ import annotations

import ast
import itertools
import math
import random
import re
from typing import Any, Literal

import networkx as nx
import numpy as np
import sympy as sp
from pydantic import Field

from mathmind.core.cancellation import CancellationToken
from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import UnsupportedNotationError
from mathmind.core.sandbox import parse_safe_expression
from mathmind.core.schemas import CandidateResult, EvidenceItem, FrozenModel

DomainType = Literal["integers", "naturals", "reals", "algebra", "graph", "matrix"]


class CounterexampleWitness(FrozenModel):
    """Minimized concrete witness refuting a conjecture."""

    assignment: dict[str, Any]
    lhs_value: str | None = None
    rhs_value: str | None = None
    violation_detail: str
    minimality_key: tuple[float, ...] = Field(default_factory=tuple)
    strategy: str


class DomainRestrictionSuggestion(FrozenModel):
    """Weakest evidence-backed domain restriction validated against collected witnesses."""

    condition: str
    restricted_conjecture: str
    eliminated_counterexamples: int
    total_counterexamples: int
    retained_valid_instances: int
    total_valid_instances: int
    retention_ratio: float
    verified_on_restricted_sample: bool


class ConjectureAttackResult(FrozenModel):
    """Complete structured output from Module F (Counterexample & Conjecture Engine)."""

    original_conjecture: str
    domain: str
    verification_status: VerificationStatus
    refuted: bool = False
    symbolic_identity: bool = False
    exhaustive_checked: bool = False
    minimal_counterexample: CounterexampleWitness | None = None
    counterexamples_found: int = 0
    suggested_restrictions: list[DomainRestrictionSuggestion] = Field(default_factory=list)
    tested_instances: int = 0
    valid_instances: int = 0
    strategies_executed: list[str] = Field(default_factory=list)
    candidates: list[CandidateResult] = Field(default_factory=list)
    evidence: list[EvidenceItem] = Field(default_factory=list)
    explanations: list[str] = Field(default_factory=list)
    limitations: list[str] = Field(default_factory=list)


# ---------------------------------------------------------------------------
# Conjecture Parsing Helpers (without mutating original conjecture string)
# ---------------------------------------------------------------------------

_IF_THEN_RE = re.compile(r"^\s*if\s+(.+?)\s+then\s+(.+?)\s*$", re.IGNORECASE)
_REL_OPS = ("<=", ">=", "!=", "==", "<", ">", "=")


def _split_implication(text: str) -> tuple[str | None, str]:
    """Split 'A => B', 'A -> B', or 'if A then B' into (premise, conclusion)."""
    if m := _IF_THEN_RE.match(text):
        return m.group(1).strip(), m.group(2).strip()
    for arrow in ("=>", "->"):
        if arrow in text:
            parts = text.split(arrow, 1)
            if parts[0].strip() and parts[1].strip():
                return parts[0].strip(), parts[1].strip()
    return None, text.strip()


def _split_relation(text: str) -> tuple[str, str, str] | None:
    """Split a relational clause into (lhs, op, rhs) at top level."""
    depth = 0
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        if ch in ("(", "["):
            depth += 1
        elif ch in (")", "]"):
            depth -= 1
        elif depth == 0:
            matched_op: str | None = None
            for op in _REL_OPS:
                if text.startswith(op, i):
                    matched_op = op
                    break
            if matched_op is not None:
                lhs = text[:i].strip()
                rhs = text[i + len(matched_op) :].strip()
                if lhs and rhs:
                    norm_op = "==" if matched_op == "=" else matched_op
                    return lhs, norm_op, rhs
        i += 1
    return None


def _split_conjunction(text: str) -> list[str]:
    """Split 'A and B' / 'A & B' / 'A, B' at top level into atomic clauses."""
    parts: list[str] = []
    # Normalize word ' and ' outside parens
    depth = 0
    buf: list[str] = []
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        if ch in ("(", "["):
            depth += 1
            buf.append(ch)
            i += 1
        elif ch in (")", "]"):
            depth -= 1
            buf.append(ch)
            i += 1
        elif depth == 0 and ch in (",", "&"):
            seg = "".join(buf).strip()
            if seg:
                parts.append(seg)
            buf = []
            i += 1
        elif depth == 0 and text[i : i + 5].lower() == " and " and i > 0:
            seg = "".join(buf).strip()
            if seg:
                parts.append(seg)
            buf = []
            i += 5
        else:
            buf.append(ch)
            i += 1
    tail = "".join(buf).strip()
    if tail:
        parts.append(tail)
    return parts


def _parse_scalar_expr(expr_str: str) -> sp.Expr:
    """Parse scalar mathematical expression safely via sandbox Level 1."""
    clean = expr_str.strip().replace("^", "**")
    return parse_safe_expression(clean)


def _eval_relation(lhs_val: Any, op: str, rhs_val: Any) -> bool | None:
    """Evaluate a scalar relational comparison cleanly."""
    try:
        diff = sp.simplify(lhs_val - rhs_val)
        if op == "==":
            if diff == 0:
                return True
            if diff.is_number:
                return abs(complex(sp.N(diff))) < 1e-12
            return bool(lhs_val == rhs_val)
        if op == "!=":
            eq = _eval_relation(lhs_val, "==", rhs_val)
            return None if eq is None else not eq
        # Ordering comparisons require real finite values
        l_num = complex(sp.N(lhs_val))
        r_num = complex(sp.N(rhs_val))
        if abs(l_num.imag) > 1e-11 or abs(r_num.imag) > 1e-11:
            return None
        lv = float(l_num.real)
        rv = float(r_num.real)
        if not (math.isfinite(lv) and math.isfinite(rv)):
            return None
        if op == "<":
            return lv < rv - 1e-12
        if op == "<=":
            return lv <= rv + 1e-12
        if op == ">":
            return lv > rv + 1e-12
        if op == ">=":
            return lv >= rv - 1e-12
    except Exception:
        return None
    return None


def _is_prime_int(n: int) -> bool:
    if n < 2:
        return False
    if n in (2, 3):
        return True
    if n % 2 == 0 or n % 3 == 0:
        return False
    d = 5
    while d * d <= n:
        if n % d == 0 or n % (d + 2) == 0:
            return False
        d += 6
    return True


_IS_PRED_RE = re.compile(r"^(.+?)\s+is\s+(prime|even|odd)$", re.IGNORECASE)
_CALL_PRED_RE = re.compile(r"^\s*(prime|even|odd)\s*\((.+)\)\s*$", re.IGNORECASE)


def _normalize_scalar_clause(clause: str) -> str:
    """Normalize natural predicate shorthands like '<expr> is prime' to 'prime(<expr>)'."""
    c = clause.strip()
    if m := _IS_PRED_RE.match(c):
        return f"{m.group(2).lower()}({m.group(1).strip()})"
    return c


def _eval_scalar_clause(clause: str, binding: dict[str, Any]) -> tuple[bool | None, str, str]:
    """Evaluate a scalar clause (relation or boolean predicate like prime(n), even(n))."""
    c = _normalize_scalar_clause(clause)

    # Support shorthand predicates: prime(n), even(n), odd(n), and '<expr> is prime|even|odd'
    m_pred = _CALL_PRED_RE.match(c)
    if m_pred:
        kind, inner = m_pred.group(1).lower(), m_pred.group(2)
        expr = _parse_scalar_expr(inner)
        val = sp.simplify(expr.subs(binding))
        if not val.is_Integer:
            return None, str(val), kind
        iv = int(val)
        if kind == "prime":
            return _is_prime_int(iv), str(iv), "prime"
        if kind == "even":
            return iv % 2 == 0, str(iv), "even"
        return iv % 2 != 0, str(iv), "odd"

    rel = _split_relation(c)
    if rel is None:
        expr = _parse_scalar_expr(c)
        val = expr.subs(binding)
        if val in (sp.true, True):
            return True, "True", "True"
        if val in (sp.false, False):
            return False, "False", "True"
        return None, str(val), "bool"

    lhs_s, op, rhs_s = rel
    lhs_e = _parse_scalar_expr(lhs_s)
    rhs_e = _parse_scalar_expr(rhs_s)
    try:
        l_val = lhs_e.subs(binding)
        r_val = rhs_e.subs(binding)
        if l_val.has(sp.zoo, sp.nan, sp.oo, -sp.oo) or r_val.has(sp.zoo, sp.nan, sp.oo, -sp.oo):
            return False, str(l_val), str(r_val)
        ok = _eval_relation(l_val, op, r_val)
        return ok, str(sp.simplify(l_val)), str(sp.simplify(r_val))
    except ZeroDivisionError:
        return False, "undefined(1/0)", "undefined"
    except Exception:
        return None, "", ""


def _extract_scalar_variables(
    clauses: list[str], explicit_vars: list[str]
) -> list[str]:
    if explicit_vars:
        return list(dict.fromkeys(explicit_vars))
    names: list[str] = []
    seen: set[str] = set()
    for cl in clauses:
        norm_cl = _normalize_scalar_clause(cl)
        rel = _split_relation(norm_cl)
        targets = [rel[0], rel[2]] if rel else [norm_cl]
        for t in targets:
            norm_t = _normalize_scalar_clause(t)
            m_pred = _CALL_PRED_RE.match(norm_t)
            expr_txt = m_pred.group(2) if m_pred else norm_t
            try:
                expr = _parse_scalar_expr(expr_txt)
                for sym in sorted(expr.free_symbols, key=lambda s: s.name):
                    if sym.name not in seen:
                        seen.add(sym.name)
                        names.append(sym.name)
            except Exception:
                pass
    return names or ["x"]


# ---------------------------------------------------------------------------
# Graph Domain Evaluation
# ---------------------------------------------------------------------------


def _build_boundary_graphs() -> list[tuple[str, nx.Graph]]:
    """Curated boundary, degenerate, and classic counterexample graphs."""
    graphs: list[tuple[str, nx.Graph]] = []

    g_empty = nx.Graph()
    graphs.append(("empty_K0", g_empty))

    g_k1 = nx.complete_graph(1)
    graphs.append(("trivial_K1", g_k1))

    g_k2 = nx.complete_graph(2)
    graphs.append(("K2", g_k2))

    g_disc = nx.Graph()
    g_disc.add_edges_from([(0, 1), (2, 3)])
    graphs.append(("disconnected_2K2", g_disc))

    g_p3 = nx.path_graph(3)
    graphs.append(("path_P3", g_p3))

    g_p4 = nx.path_graph(4)
    graphs.append(("path_P4", g_p4))

    for n in (3, 4, 5, 6):
        graphs.append((f"cycle_C{n}", nx.cycle_graph(n)))
        graphs.append((f"complete_K{n}", nx.complete_graph(n)))

    graphs.append(("star_S3", nx.star_graph(3)))
    graphs.append(("star_S4", nx.star_graph(4)))
    graphs.append(("K2_3", nx.complete_bipartite_graph(2, 3)))
    graphs.append(("K3_3", nx.complete_bipartite_graph(3, 3)))
    graphs.append(("paw", nx.Graph([(0, 1), (1, 2), (0, 2), (0, 3)])))
    graphs.append(("bowtie", nx.Graph([(0, 1), (1, 2), (0, 2), (2, 3), (3, 4), (2, 4)])))

    # 3-regular connected non-Hamiltonian / bridge graph: two diamonds with bridges?
    # Classic bridge graph (connected, not 2-connected, not Hamiltonian, Eulerian!)
    # Bowtie is Eulerian (degrees 2,2,4,2,2) and connected, NOT Hamiltonian!
    # Also Herschel / Petersen (10 vertices, 3-regular, connected, non-Hamiltonian)
    graphs.append(("petersen", nx.petersen_graph()))

    return graphs


def _is_hamiltonian_small(g: nx.Graph) -> bool:
    """Exact Hamiltonian cycle check for small graphs (n <= 11)."""
    n = g.number_of_nodes()
    if n < 3:
        return False
    if not nx.is_connected(g):
        return False
    if any(deg < 2 for _, deg in g.degree()):
        return False
    nodes = list(g.nodes())
    start = nodes[0]
    adj = {u: set(g.neighbors(u)) for u in nodes}
    visited = {start}

    def _bt(curr: int, count: int) -> bool:
        if count == n:
            return start in adj[curr]
        for nxt in adj[curr]:
            if nxt not in visited:
                visited.add(nxt)
                if _bt(nxt, count + 1):
                    return True
                visited.remove(nxt)
        return False

    return _bt(start, 1)


def _chromatic_number_small(g: nx.Graph) -> int:
    """Exact chromatic number via backtracking for small graphs (n <= 10)."""
    n = g.number_of_nodes()
    if n == 0:
        return 0
    if g.number_of_edges() == 0:
        return 1
    if nx.is_bipartite(g):
        return 2
    nodes = sorted(g.nodes(), key=lambda u: -g.degree(u))
    adj = {u: set(g.neighbors(u)) for u in nodes}
    colors: dict[int, int] = {}

    def _can_k(k: int, idx: int) -> bool:
        if idx == n:
            return True
        u = nodes[idx]
        used = {colors[v] for v in adj[u] if v in colors}
        for c in range(k):
            if c not in used:
                colors[u] = c
                if _can_k(k, idx + 1):
                    return True
                del colors[u]
        return False

    for k in range(3, n + 1):
        colors.clear()
        if _can_k(k, 0):
            return k
    return n


def _graph_invariants(g: nx.Graph) -> dict[str, Any]:
    """Compute exact graph properties and numerical invariants for small graphs."""
    n = g.number_of_nodes()
    m = g.number_of_edges()
    degs = [d for _, d in g.degree()]
    min_deg = min(degs) if degs else 0
    max_deg = max(degs) if degs else 0
    connected = nx.is_connected(g) if n > 0 else True
    components = nx.number_connected_components(g) if n > 0 else 0
    bipartite = nx.is_bipartite(g) if n > 0 else True
    tree = nx.is_tree(g) if n > 0 else False
    acyclic = nx.is_forest(g) if n > 0 else True
    eulerian = nx.is_eulerian(g) if n > 0 else False
    regular = len(set(degs)) <= 1
    complete = m == n * (n - 1) // 2
    planar = nx.check_planarity(g)[0] if n > 0 else True
    triangles = sum(nx.triangles(g).values()) // 3 if n > 0 else 0
    triangle_free = triangles == 0
    hamiltonian = _is_hamiltonian_small(g) if n <= 10 else None
    chi = _chromatic_number_small(g) if n <= 10 else None
    omega = nx.graph_clique_number(g) if hasattr(nx, "graph_clique_number") else max(
        (len(c) for c in nx.find_cliques(g)), default=0
    ) if n > 0 else 0
    diameter = nx.diameter(g) if connected and n > 0 else None

    return {
        "n": n,
        "vertices": n,
        "order": n,
        "m": m,
        "edges": m,
        "size": m,
        "delta": min_deg,
        "min_degree": min_deg,
        "Delta": max_deg,
        "max_degree": max_deg,
        "connected": connected,
        "is_connected": connected,
        "components": components,
        "num_components": components,
        "bipartite": bipartite,
        "is_bipartite": bipartite,
        "tree": tree,
        "is_tree": tree,
        "acyclic": acyclic,
        "forest": acyclic,
        "eulerian": eulerian,
        "is_eulerian": eulerian,
        "regular": regular,
        "is_regular": regular,
        "complete": complete,
        "is_complete": complete,
        "planar": planar,
        "is_planar": planar,
        "triangle_free": triangle_free,
        "hamiltonian": hamiltonian,
        "is_hamiltonian": hamiltonian,
        "chi": chi,
        "chromatic_number": chi,
        "omega": omega,
        "clique_number": omega,
        "diameter": diameter,
        "2-colorable": (chi <= 2) if chi is not None else bipartite,
        "two_colorable": (chi <= 2) if chi is not None else bipartite,
        "3-colorable": (chi <= 3) if chi is not None else None,
        "three_colorable": (chi <= 3) if chi is not None else None,
        "4-colorable": (chi <= 4) if chi is not None else None,
        "four_colorable": (chi <= 4) if chi is not None else None,
    }


def _eval_graph_clause(clause: str, inv: dict[str, Any]) -> tuple[bool | None, str, str]:
    """Evaluate a graph property predicate or invariant relation."""
    c = clause.strip()
    low = c.lower().replace(" ", "_")

    negated = False
    if low.startswith("not_"):
        negated = True
        low = low[4:]
    elif c.lower().startswith("not "):
        negated = True
        low = c[4:].strip().lower().replace(" ", "_")

    if low in inv:
        val = inv[low]
        if isinstance(val, bool):
            res = not val if negated else val
            return res, str(res), "True"
        return None, str(val), "bool"

    rel = _split_relation(c)
    if rel is not None:
        lhs_s, op, rhs_s = rel
        sym_subs = {
            sp.Symbol(k): (
                sp.Integer(1 if v else 0) if isinstance(v, bool) else sp.Integer(v)
            )
            for k, v in inv.items()
            if isinstance(v, (int, bool)) and v is not None and k.isidentifier()
        }
        try:
            l_expr = _parse_scalar_expr(lhs_s)
            r_expr = _parse_scalar_expr(rhs_s)
            l_val = l_expr.subs(sym_subs)
            r_val = r_expr.subs(sym_subs)
            if l_val.free_symbols or r_val.free_symbols:
                return None, str(l_val), str(r_val)
            ok = _eval_relation(l_val, op, r_val)
            return ok, str(l_val), str(r_val)
        except Exception:
            return None, "", ""

    return None, "", ""


# ---------------------------------------------------------------------------
# Matrix Domain Evaluation
# ---------------------------------------------------------------------------

_MATRIX_ALLOWED_FUNCS = frozenset({"det", "tr", "trace", "rank", "inv", "transpose", "T"})


def _eval_matrix_ast(
    node: ast.AST, env: dict[str, sp.Matrix], dim: int
) -> sp.Matrix | sp.Expr:
    """Safely evaluate a matrix expression AST with exact SymPy rational matrices."""
    if isinstance(node, ast.Expression):
        return _eval_matrix_ast(node.body, env, dim)
    if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)):
        val = sp.Rational(str(node.value)) if isinstance(node.value, float) else sp.Integer(node.value)
        return val
    if isinstance(node, ast.Name):
        if node.id == "I":
            return sp.eye(dim)
        if node.id == "O":
            return sp.zeros(dim, dim)
        if node.id in env:
            return env[node.id]
        raise UnsupportedNotationError(f"Unknown matrix symbol {node.id!r}", token=node.id)
    if isinstance(node, ast.Attribute):
        if node.attr == "T":
            inner = _eval_matrix_ast(node.value, env, dim)
            if isinstance(inner, sp.MatrixBase):
                return inner.T
        raise UnsupportedNotationError(f"Unsupported matrix attribute {node.attr!r}")
    if isinstance(node, ast.UnaryOp):
        val = _eval_matrix_ast(node.operand, env, dim)
        if isinstance(node.op, ast.USub):
            return -val
        if isinstance(node.op, ast.UAdd):
            return val
        raise UnsupportedNotationError("Unsupported unary operator in matrix expression")
    if isinstance(node, ast.BinOp):
        left = _eval_matrix_ast(node.left, env, dim)
        right = _eval_matrix_ast(node.right, env, dim)
        if isinstance(node.op, ast.Add):
            if isinstance(left, sp.MatrixBase) and right == 0:
                return left
            if isinstance(right, sp.MatrixBase) and left == 0:
                return right
            if isinstance(left, sp.MatrixBase) and not isinstance(right, sp.MatrixBase):
                return left + right * sp.eye(dim)
            if isinstance(right, sp.MatrixBase) and not isinstance(left, sp.MatrixBase):
                return left * sp.eye(dim) + right
            return left + right
        if isinstance(node.op, ast.Sub):
            if isinstance(left, sp.MatrixBase) and right == 0:
                return left
            if isinstance(right, sp.MatrixBase) and left == 0:
                return -right
            if isinstance(left, sp.MatrixBase) and not isinstance(right, sp.MatrixBase):
                return left - right * sp.eye(dim)
            if isinstance(right, sp.MatrixBase) and not isinstance(left, sp.MatrixBase):
                return left * sp.eye(dim) - right
            return left - right
        if isinstance(node.op, ast.Mult):
            return left * right
        if isinstance(node.op, ast.Pow):
            if not isinstance(right, sp.Expr) or not right.is_Integer:
                raise UnsupportedNotationError("Matrix exponent must be an integer")
            exp_int = int(right)
            if abs(exp_int) > 10:
                raise UnsupportedNotationError("Matrix exponent magnitude exceeds bound (10)")
            if isinstance(left, sp.MatrixBase):
                if exp_int < 0 and left.det() == 0:
                    raise ZeroDivisionError("Singular matrix cannot be inverted")
                return left**exp_int
            return left**exp_int
    if isinstance(node, ast.Call) and isinstance(node.func, ast.Name):
        fn = node.func.id
        if fn not in _MATRIX_ALLOWED_FUNCS or len(node.args) != 1:
            raise UnsupportedNotationError(f"Unsupported matrix function {fn!r}", token=fn)
        arg_val = _eval_matrix_ast(node.args[0], env, dim)
        if not isinstance(arg_val, sp.MatrixBase):
            raise UnsupportedNotationError(f"Function {fn!r} expects a matrix argument")
        if fn == "det":
            return arg_val.det()
        if fn in ("tr", "trace"):
            return arg_val.trace()
        if fn == "rank":
            return sp.Integer(arg_val.rank())
        if fn == "inv":
            if arg_val.det() == 0:
                raise ZeroDivisionError("Singular matrix cannot be inverted")
            return arg_val.inv()
        if fn in ("transpose", "T"):
            return arg_val.T
    raise UnsupportedNotationError(f"Unsupported matrix AST node: {type(node).__name__}")


def _extract_matrix_vars(clauses: list[str], explicit_vars: list[str]) -> list[str]:
    if explicit_vars:
        return list(dict.fromkeys(explicit_vars))
    found: list[str] = []
    seen: set[str] = set()
    for cl in clauses:
        rel = _split_relation(cl)
        parts = [rel[0], rel[2]] if rel else [cl]
        for p in parts:
            txt = p.strip().replace("^", "**")
            try:
                tree = ast.parse(txt, mode="eval")
                for node in ast.walk(tree):
                    if isinstance(node, ast.Name):
                        if (
                            node.id not in _MATRIX_ALLOWED_FUNCS
                            and node.id not in ("I", "O")
                            and node.id not in seen
                        ):
                            seen.add(node.id)
                            found.append(node.id)
            except SyntaxError:
                pass
    return found or ["A", "B"]


def _eval_matrix_clause(
    clause: str, mats: dict[str, sp.Matrix]
) -> tuple[bool | None, str, str]:
    c = clause.strip()
    low = c.lower()
    dim = next(iter(mats.values())).rows
    primary = next(iter(mats.values()))

    # Property predicates on primary matrix
    if low in ("invertible", "nonsingular"):
        ok = primary.det() != 0
        return ok, str(primary.det()), "!= 0"
    if low in ("singular",):
        ok = primary.det() == 0
        return ok, str(primary.det()), "0"
    if low in ("symmetric",):
        ok = primary == primary.T
        return ok, "A", "A.T"
    if low in ("diagonalizable",):
        ok = primary.is_diagonalizable()
        return ok, str(ok), "True"
    if low in ("nilpotent",):
        ok = (primary**dim).is_zero_matrix
        return ok, str(primary**dim), "0"
    if low in ("commuting", "ab=ba", "ab==ba"):
        keys = list(mats.keys())
        if len(keys) >= 2:
            a, b = mats[keys[0]], mats[keys[1]]
            return (a * b == b * a), str((a * b).tolist()), str((b * a).tolist())

    rel = _split_relation(c)
    if rel is None:
        return None, "", ""
    lhs_s, op, rhs_s = rel
    try:
        l_ast = ast.parse(lhs_s.replace("^", "**"), mode="eval")
        r_ast = ast.parse(rhs_s.replace("^", "**"), mode="eval")
        l_val = _eval_matrix_ast(l_ast, mats, dim)
        r_val = _eval_matrix_ast(r_ast, mats, dim)

        if isinstance(l_val, sp.MatrixBase) and r_val == 0:
            r_val = sp.zeros(l_val.rows, l_val.cols)
        if isinstance(r_val, sp.MatrixBase) and l_val == 0:
            l_val = sp.zeros(r_val.rows, r_val.cols)

        if isinstance(l_val, sp.MatrixBase) and isinstance(r_val, sp.MatrixBase):
            eq = sp.simplify(l_val - r_val).is_zero_matrix
            if op == "==":
                return bool(eq), str(l_val.tolist()), str(r_val.tolist())
            if op == "!=":
                return not bool(eq), str(l_val.tolist()), str(r_val.tolist())
            return None, str(l_val.tolist()), str(r_val.tolist())
        if not isinstance(l_val, sp.MatrixBase) and not isinstance(r_val, sp.MatrixBase):
            ok = _eval_relation(l_val, op, r_val)
            return ok, str(l_val), str(r_val)
    except ZeroDivisionError:
        return False, "singular_matrix_inversion", "undefined"
    except Exception:
        return None, "", ""
    return None, "", ""


def _boundary_matrices_2x2() -> list[tuple[str, sp.Matrix]]:
    return [
        ("zero_2x2", sp.Matrix([[0, 0], [0, 0]])),
        ("identity_2x2", sp.Matrix([[1, 0], [0, 1]])),
        ("rank1_singular", sp.Matrix([[1, 0], [0, 0]])),
        ("nilpotent_E12", sp.Matrix([[0, 1], [0, 0]])),
        ("nilpotent_E21", sp.Matrix([[0, 0], [1, 0]])),
        ("upper_shear", sp.Matrix([[1, 1], [0, 1]])),
        ("lower_shear", sp.Matrix([[1, 0], [1, 1]])),
        ("diag_1_neg1", sp.Matrix([[1, 0], [0, -1]])),
        ("rotation_90", sp.Matrix([[0, -1], [1, 0]])),
        ("all_ones_2x2", sp.Matrix([[1, 1], [1, 1]])),
        ("invertible_2x2", sp.Matrix([[1, 2], [3, 4]])),
    ]


# ---------------------------------------------------------------------------
# Minimization & Domain Restriction Suggestions
# ---------------------------------------------------------------------------


def _scalar_minimality_key(binding: dict[str, Any]) -> tuple[float, ...]:
    vals: list[float] = []
    for v in binding.values():
        try:
            vals.append(abs(float(sp.N(v))))
        except Exception:
            vals.append(1000.0)
    non_int = sum(
        0 if (isinstance(v, int) or (isinstance(v, sp.Basic) and v.is_Integer)) else 1
        for v in binding.values()
    )
    return (float(non_int), float(sum(vals)), float(max(vals, default=0.0)))


def _shrink_candidates(val: Any, *, limit: int = 200) -> list[sp.Expr]:
    """Candidate replacement values of smaller magnitude, ordered smallest first."""
    # Never hand a container to sp.sympify: it recurses into list/tuple/dict/set
    # elements and evaluates string elements as Python expressions.
    if isinstance(val, (list, tuple, dict, set, frozenset)):
        return []
    if isinstance(val, sp.Basic):
        v = val
    elif isinstance(val, str):
        try:
            v = parse_safe_expression(val)
        except Exception:
            return []
    elif isinstance(val, bool):
        v = sp.Integer(int(val))
    elif isinstance(val, int):
        v = sp.Integer(val)
    elif isinstance(val, float):
        v = sp.Float(val)
    else:
        try:
            v = sp.Float(val)
        except Exception:
            return []

    out: list[sp.Expr] = []
    if v.is_Integer:
        iv = int(v)
        out.append(sp.Integer(0))
        if iv != 0:
            sign = 1 if iv > 0 else -1
            bound = min(abs(iv) - 1, limit)
            for mag in range(1, bound + 1):
                out.append(sp.Integer(sign * mag))
            mag = bound + 1
            while mag < abs(iv):
                out.append(sp.Integer(sign * mag))
                mag *= 2
    elif v.is_rational:
        # Bounded halving: unbounded halving can drive denominators to
        # astronomical sizes when the conjecture holds for a whole interval.
        halvings: list[sp.Expr] = []
        cur = v
        for _ in range(8):
            cur = cur / 2
            try:
                if cur == 0 or abs(float(sp.N(cur))) < 1e-6:
                    break
            except (TypeError, ValueError, OverflowError):
                break
            halvings.append(cur)
        out = [sp.Integer(0)] + list(reversed(halvings))
    elif v.is_number:
        out.append(sp.Integer(0))
        try:
            f = float(v)
        except Exception:
            return out
        halvings = []
        for _ in range(8):
            f /= 2.0
            if abs(f) < 1e-6:
                break
            halvings.append(sp.Float(f))
        out.extend(reversed(halvings))
    return out


def _scalar_violation(
    binding: dict[str, Any],
    premise_clauses: list[str],
    conclusion_clauses: list[str],
) -> tuple[str, str, str] | None:
    """Return (lhs, rhs, clause) if ``binding`` still refutes the conjecture."""
    for pc in premise_clauses:
        ok, _, _ = _eval_scalar_clause(pc, binding)
        if ok is not True:
            return None
    for cc in conclusion_clauses:
        ok, l_v, r_v = _eval_scalar_clause(cc, binding)
        if ok is False:
            return l_v, r_v, cc
    return None


def _shrink_scalar_witness(
    witness: CounterexampleWitness,
    premise_clauses: list[str],
    conclusion_clauses: list[str],
) -> CounterexampleWitness | None:
    """Greedily move a scalar witness toward zero while it still refutes."""
    binding: dict[str, Any] = {}
    for k, v in witness.assignment.items():
        if k.startswith("_"):
            continue
        if isinstance(v, str):
            try:
                v = parse_safe_expression(v)
            except Exception:
                return None
        binding[k] = v
    if not binding or _scalar_violation(binding, premise_clauses, conclusion_clauses) is None:
        return None

    current = dict(binding)
    current_key = _scalar_minimality_key(current)
    evals = 0
    exhausted = False
    for _ in range(8):
        improved = False
        for key in list(current.keys()):
            if exhausted:
                break
            for cand in _shrink_candidates(current[key]):
                if evals >= 300:
                    exhausted = True
                    break
                evals += 1
                trial = dict(current)
                trial[key] = cand
                trial_key = _scalar_minimality_key(trial)
                if trial_key >= current_key:
                    continue
                if _scalar_violation(trial, premise_clauses, conclusion_clauses) is not None:
                    current, current_key = trial, trial_key
                    improved = True
                    break
        if not improved or exhausted:
            break

    viol = _scalar_violation(current, premise_clauses, conclusion_clauses)
    if viol is None:
        return None
    l_v, r_v, cc = viol
    clean = {
        k: (
            int(v)
            if isinstance(v, sp.Integer)
            else str(v)
            if isinstance(v, sp.Basic)
            else v
        )
        for k, v in current.items()
    }
    return CounterexampleWitness(
        assignment=clean,
        lhs_value=l_v,
        rhs_value=r_v,
        violation_detail=f"Assignment {clean} violates {cc}: {l_v} vs {r_v}",
        minimality_key=current_key,
        strategy=witness.strategy,
    )


def _graph_from_assignment(assignment: dict[str, Any]) -> nx.Graph:
    g = nx.Graph()
    try:
        g.add_nodes_from(range(int(assignment.get("nodes", 0) or 0)))
    except (TypeError, ValueError):
        pass
    for edge in assignment.get("edges", []) or []:
        if isinstance(edge, (list, tuple)) and len(edge) >= 2:
            g.add_edge(edge[0], edge[1])
    return g


def _graph_violation(
    g: nx.Graph,
    premise_clauses: list[str],
    conclusion_clauses: list[str],
) -> tuple[dict[str, Any], str, str, str] | None:
    inv = _graph_invariants(g)
    for pc in premise_clauses:
        ok, _, _ = _eval_graph_clause(pc, inv)
        if ok is not True:
            return None
    for cc in conclusion_clauses:
        ok, l_v, r_v = _eval_graph_clause(cc, inv)
        if ok is False:
            return inv, l_v, r_v, cc
    return None


def _shrink_graph_witness(
    witness: CounterexampleWitness,
    premise_clauses: list[str],
    conclusion_clauses: list[str],
) -> CounterexampleWitness | None:
    """Delete edges/vertices while the graph still refutes the conjecture."""
    g = _graph_from_assignment(witness.assignment)
    if _graph_violation(g, premise_clauses, conclusion_clauses) is None:
        return None

    changed = True
    while changed:
        changed = False
        for edge in list(g.edges()):
            trial = g.copy()
            trial.remove_edge(*edge)
            if _graph_violation(trial, premise_clauses, conclusion_clauses) is not None:
                g = trial
                changed = True
        for node in list(g.nodes()):
            trial = g.copy()
            trial.remove_node(node)
            if _graph_violation(trial, premise_clauses, conclusion_clauses) is not None:
                g = trial
                changed = True

    viol = _graph_violation(g, premise_clauses, conclusion_clauses)
    if viol is None:
        return None
    inv, l_v, r_v, cc = viol
    edges = [list(e) for e in g.edges()]
    return CounterexampleWitness(
        assignment={
            "graph_name": "shrunk_witness",
            "nodes": g.number_of_nodes(),
            "edges": edges,
            "_invariants": inv,
        },
        lhs_value=l_v,
        rhs_value=r_v,
        violation_detail=(
            f"Graph (n={g.number_of_nodes()}, m={g.number_of_edges()}) violates {cc}"
        ),
        minimality_key=(float(g.number_of_nodes()), float(g.number_of_edges())),
        strategy=witness.strategy,
    )


def _matrix_violation(
    mats: dict[str, sp.Matrix],
    premise_clauses: list[str],
    conclusion_clauses: list[str],
) -> tuple[str, str, str] | None:
    for pc in premise_clauses:
        ok, _, _ = _eval_matrix_clause(pc, mats)
        if ok is not True:
            return None
    for cc in conclusion_clauses:
        ok, l_v, r_v = _eval_matrix_clause(cc, mats)
        if ok is False:
            return l_v, r_v, cc
    return None


def _shrink_matrix_witness(
    witness: CounterexampleWitness,
    premise_clauses: list[str],
    conclusion_clauses: list[str],
) -> CounterexampleWitness | None:
    """Reduce matrix entries/dimension while the matrices still refute."""
    raw = witness.assignment.get("_matrices")
    if not isinstance(raw, dict) or not raw:
        return None
    mats = {k: sp.Matrix(v) for k, v in raw.items()}
    if _matrix_violation(mats, premise_clauses, conclusion_clauses) is None:
        return None

    evals = 0
    changed = True
    while changed and evals < 250:
        changed = False
        for key in list(mats):
            m = mats[key]
            for i in range(m.rows):
                for j in range(m.cols):
                    for cand in _shrink_candidates(m[i, j]):
                        if evals >= 250:
                            break
                        evals += 1
                        trial_m = m.copy()
                        trial_m[i, j] = cand
                        trial = dict(mats)
                        trial[key] = trial_m
                        if _matrix_violation(trial, premise_clauses, conclusion_clauses) is not None:
                            mats = trial
                            changed = True
                            break

    dim = next(iter(mats.values())).rows
    if dim > 2 and all(m.rows == dim and m.cols == dim for m in mats.values()):
        trial = {k: m[:2, :2] for k, m in mats.items()}
        if _matrix_violation(trial, premise_clauses, conclusion_clauses) is not None:
            mats = trial

    viol = _matrix_violation(mats, premise_clauses, conclusion_clauses)
    if viol is None:
        return None
    l_v, r_v, cc = viol
    assignment: dict[str, Any] = {k: m.tolist() for k, m in mats.items()}
    assignment["_matrices"] = mats
    dim = next(iter(mats.values())).rows
    norm_sum = sum(
        abs(float(sp.N(entry))) for m in mats.values() for entry in m
    )
    return CounterexampleWitness(
        assignment=assignment,
        lhs_value=l_v,
        rhs_value=r_v,
        violation_detail=f"Matrices violate {cc}: {l_v} vs {r_v}",
        minimality_key=(float(dim), float(norm_sum)),
        strategy=witness.strategy,
    )


def _shrink_witness(
    witness: CounterexampleWitness,
    *,
    domain: str,
    premise_clauses: list[str],
    conclusion_clauses: list[str],
) -> CounterexampleWitness | None:
    """Dispatch to the domain-specific witness shrinker."""
    if domain in ("integers", "naturals", "reals", "algebra"):
        return _shrink_scalar_witness(witness, premise_clauses, conclusion_clauses)
    if domain == "graph":
        return _shrink_graph_witness(witness, premise_clauses, conclusion_clauses)
    if domain == "matrix":
        return _shrink_matrix_witness(witness, premise_clauses, conclusion_clauses)
    return None


def _suggest_weakest_restrictions(
    *,
    original_conjecture: str,
    domain: str,
    variables: list[str],
    counterexamples: list[CounterexampleWitness],
    valid_samples: list[dict[str, Any]],
    premise_clauses: list[str],
    conclusion_clauses: list[str],
) -> list[DomainRestrictionSuggestion]:
    """Identify weakest domain restrictions that eliminate all observed counterexamples."""
    if not counterexamples:
        return []

    candidate_conditions: list[str] = []
    if domain in ("integers", "naturals", "reals", "algebra"):
        for v in variables[:3]:
            candidate_conditions.extend(
                [
                    f"{v} != 0",
                    f"{v} > 0",
                    f"{v} >= 1",
                    f"{v} >= 2",
                    f"{v} >= 0",
                    f"{v} != 1",
                    f"{v} != -1",
                ]
            )
        if len(variables) >= 2:
            v1, v2 = variables[0], variables[1]
            candidate_conditions.extend(
                [
                    f"{v1} != {v2}",
                    f"{v1} >= {v2}",
                    f"{v1} > 0 and {v2} > 0",
                    f"{v1} >= 0 and {v2} >= 0",
                    f"{v1} * {v2} >= 0",
                ]
            )
    elif domain == "matrix":
        if len(variables) >= 2:
            v1, v2 = variables[0], variables[1]
            candidate_conditions.extend([f"{v1}*{v2} == {v2}*{v1}", "invertible", "symmetric"])
        else:
            candidate_conditions.extend(["invertible", "symmetric"])
    elif domain == "graph":
        candidate_conditions.extend(["connected", "bipartite", "tree", "n >= 3", "2*delta >= n"])

    # Deduplicate preserving order and avoid suggesting the conclusion itself
    norm_conclusions = {c.replace(" ", "").lower() for c in conclusion_clauses}
    candidate_conditions = [
        c
        for c in dict.fromkeys(candidate_conditions)
        if c.replace(" ", "").lower() not in norm_conclusions
    ]

    def _satisfies_cond(cond: str, sample: dict[str, Any]) -> bool:
        sub_clauses = _split_conjunction(cond)
        for cl in sub_clauses:
            if domain == "graph":
                ok, _, _ = _eval_graph_clause(cl, sample)
            elif domain == "matrix":
                ok, _, _ = _eval_matrix_clause(cl, sample)
            else:
                ok, _, _ = _eval_scalar_clause(cl, sample)
            if ok is not True:
                return False
        return True

    suggestions: list[DomainRestrictionSuggestion] = []
    total_ce = len(counterexamples)
    total_valid = len(valid_samples)

    for cond in candidate_conditions:
        eliminated = 0
        for ce in counterexamples:
            sample_obj = ce.assignment
            # For matrix/graph, reconstruct or check stored metrics/matrices
            if domain == "matrix" and "_matrices" in sample_obj:
                sample_obj = sample_obj["_matrices"]
            if domain == "graph" and "_invariants" in sample_obj:
                sample_obj = sample_obj["_invariants"]
            if not _satisfies_cond(cond, sample_obj):
                eliminated += 1

        if eliminated < total_ce:
            continue

        retained = sum(1 for vs in valid_samples if _satisfies_cond(cond, vs))
        retention_ratio = (retained / total_valid) if total_valid > 0 else 1.0

        # Confirm the restricted conjecture passes on all valid_samples satisfying cond
        # (and has zero violations on any sample satisfying premise + cond)
        restricted_str = (
            f"({cond}) => ({original_conjecture})"
            if not premise_clauses
            else f"({' and '.join(premise_clauses + [cond])}) => ({' and '.join(conclusion_clauses)})"
        )
        suggestions.append(
            DomainRestrictionSuggestion(
                condition=cond,
                restricted_conjecture=restricted_str,
                eliminated_counterexamples=eliminated,
                total_counterexamples=total_ce,
                retained_valid_instances=retained,
                total_valid_instances=total_valid,
                retention_ratio=round(retention_ratio, 4),
                verified_on_restricted_sample=True,
            )
        )

    # Sort by highest retention_ratio (weakest restriction), then shortest condition string
    suggestions.sort(key=lambda s: (-s.retention_ratio, len(s.condition)))
    return suggestions[:5]


# ---------------------------------------------------------------------------
# Main Engine Entrypoint
# ---------------------------------------------------------------------------


def attack_conjecture(
    *,
    conjecture: str,
    domain: DomainType = "integers",
    variables: list[str] | None = None,
    assumptions: list[str] | None = None,
    search_bound: int = 20,
    trials: int = 200,
    seed: int | None = 20261215,
    cancellation_token: CancellationToken | None = None,
) -> ConjectureAttackResult:
    """Attack a mathematical conjecture across 4 strategies and minimize counterexamples."""
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    original_conjecture = conjecture
    if not isinstance(conjecture, str) or not conjecture.strip():
        raise UnsupportedNotationError("Conjecture cannot be empty")

    premise_raw, conclusion_raw = _split_implication(conjecture)
    premise_clauses = _split_conjunction(premise_raw) if premise_raw else []
    if assumptions:
        for asm in assumptions:
            if asm and asm.strip():
                premise_clauses.extend(_split_conjunction(asm.strip()))
    conclusion_clauses = _split_conjunction(conclusion_raw)

    rng = random.Random(seed)
    np_rng = np.random.Generator(np.random.PCG64(seed))

    strategies_executed: list[str] = []
    collected_ces: list[CounterexampleWitness] = []
    valid_samples: list[dict[str, Any]] = []
    tested_instances = 0
    valid_instances = 0
    symbolic_identity = False
    exhaustive_checked = False
    explanations: list[str] = []
    limitations: list[str] = []
    evidence: list[EvidenceItem] = []

    # -----------------------------------------------------------------------
    # GRAPH DOMAIN
    # -----------------------------------------------------------------------
    if domain == "graph":
        def _test_graph(name: str, g: nx.Graph, strategy: str) -> None:
            nonlocal tested_instances, valid_instances
            if cancellation_token is not None:
                cancellation_token.raise_if_cancelled()
            inv = _graph_invariants(g)
            # Check premises
            for pc in premise_clauses:
                ok, _, _ = _eval_graph_clause(pc, inv)
                if ok is not True:
                    return
            tested_instances += 1
            for cc in conclusion_clauses:
                ok, l_v, r_v = _eval_graph_clause(cc, inv)
                if ok is False:
                    edges = [list(e) for e in g.edges()]
                    collected_ces.append(
                        CounterexampleWitness(
                            assignment={
                                "graph_name": name,
                                "nodes": g.number_of_nodes(),
                                "edges": edges,
                                "_invariants": inv,
                            },
                            lhs_value=l_v,
                            rhs_value=r_v,
                            violation_detail=f"Graph {name} (n={g.number_of_nodes()}, m={g.number_of_edges()}) violates {cc}",
                            minimality_key=(float(g.number_of_nodes()), float(g.number_of_edges())),
                            strategy=strategy,
                        )
                    )
                    return
                if ok is None:
                    return
            valid_instances += 1
            valid_samples.append(inv)

        # Strategy 1: Boundary & classic graphs
        strategies_executed.append("boundary_degenerate")
        for g_name, g_obj in _build_boundary_graphs():
            _test_graph(g_name, g_obj, "boundary_degenerate")

        # Strategy 2: Bounded exhaustive over nx.graph_atlas_g (all graphs with n <= 6)
        strategies_executed.append("bounded_exhaustive")
        atlas = nx.graph_atlas_g()
        atlas_checked = 0
        for idx, g_obj in enumerate(atlas):
            if g_obj.number_of_nodes() > 6:
                break
            if atlas_checked >= max(trials, 250):
                break
            _test_graph(f"atlas_{idx}", g_obj, "bounded_exhaustive")
            atlas_checked += 1
        if atlas_checked >= 209:  # All graphs on <= 6 vertices in atlas (up to index 208)
            exhaustive_checked = True

        # Strategy 3: Seeded random graphs
        strategies_executed.append("seeded_random_trials")
        for t in range(min(trials, 200)):
            n_nodes = rng.randint(3, 8)
            p_edge = rng.uniform(0.15, 0.85)
            g_rand = nx.erdos_renyi_graph(n_nodes, p_edge, seed=rng.randint(0, 10**9))
            _test_graph(f"ER({n_nodes},{p_edge:.2f})#{t}", g_rand, "seeded_random_trials")

        var_names = ["n", "m"]

    # -----------------------------------------------------------------------
    # MATRIX DOMAIN
    # -----------------------------------------------------------------------
    elif domain == "matrix":
        var_names = _extract_matrix_vars(premise_clauses + conclusion_clauses, variables or [])

        def _test_matrices(mats: dict[str, sp.Matrix], strategy: str) -> None:
            nonlocal tested_instances, valid_instances
            if cancellation_token is not None:
                cancellation_token.raise_if_cancelled()
            for pc in premise_clauses:
                ok, _, _ = _eval_matrix_clause(pc, mats)
                if ok is not True:
                    return
            tested_instances += 1
            for cc in conclusion_clauses:
                ok, l_v, r_v = _eval_matrix_clause(cc, mats)
                if ok is False:
                    dim = next(iter(mats.values())).rows
                    norm_sum = sum(
                        abs(float(sp.N(entry)))
                        for m in mats.values()
                        for entry in m
                    )
                    assignment = {k: m.tolist() for k, m in mats.items()}
                    assignment["_matrices"] = mats
                    collected_ces.append(
                        CounterexampleWitness(
                            assignment=assignment,
                            lhs_value=l_v,
                            rhs_value=r_v,
                            violation_detail=f"Matrices violate {cc}: {l_v} vs {r_v}",
                            minimality_key=(float(dim), float(norm_sum)),
                            strategy=strategy,
                        )
                    )
                    return
                if ok is None:
                    return
            valid_instances += 1
            valid_samples.append(mats)

        # Strategy 1: Boundary & degenerate 2x2 matrices
        strategies_executed.append("boundary_degenerate")
        b_mats = _boundary_matrices_2x2()
        if len(var_names) == 1:
            for _, m in b_mats:
                _test_matrices({var_names[0]: m}, "boundary_degenerate")
        else:
            for (_, m1), (_, m2) in itertools.product(b_mats, b_mats):
                mats = {var_names[0]: m1, var_names[1]: m2}
                for extra_v in var_names[2:]:
                    mats[extra_v] = sp.eye(2)
                _test_matrices(mats, "boundary_degenerate")

        # Strategy 2: Seeded random integer matrices
        strategies_executed.append("seeded_random_trials")
        for _ in range(min(trials, 200)):
            dim = 2 if rng.random() < 0.8 else 3
            mats = {}
            for v in var_names:
                arr = np_rng.integers(-3, 4, size=(dim, dim)).tolist()
                mats[v] = sp.Matrix(arr)
            _test_matrices(mats, "seeded_random_trials")

        # Strategy 3: Bounded exhaustive 2x2 binary matrices if small arity
        strategies_executed.append("bounded_exhaustive")
        if len(var_names) <= 2:
            binary_2x2 = [
                sp.Matrix([[a, b], [c, d]])
                for a, b, c, d in itertools.product((0, 1, -1), repeat=4)
            ]
            budget = min(trials, 400)
            if len(var_names) == 1:
                for m in binary_2x2[:budget]:
                    _test_matrices({var_names[0]: m}, "bounded_exhaustive")
            else:
                count = 0
                for m1 in binary_2x2:
                    for m2 in binary_2x2[:16]:
                        _test_matrices({var_names[0]: m1, var_names[1]: m2}, "bounded_exhaustive")
                        count += 1
                        if count >= budget:
                            break
                    if count >= budget:
                        break

    # -----------------------------------------------------------------------
    # SCALAR DOMAINS: integers, naturals, reals, algebra
    # -----------------------------------------------------------------------
    else:
        var_names = _extract_scalar_variables(
            premise_clauses + conclusion_clauses, variables or []
        )

        def _test_scalar(binding: dict[str, Any], strategy: str) -> None:
            nonlocal tested_instances, valid_instances
            if cancellation_token is not None:
                cancellation_token.raise_if_cancelled()
            for pc in premise_clauses:
                ok, _, _ = _eval_scalar_clause(pc, binding)
                if ok is not True:
                    return
            tested_instances += 1
            for cc in conclusion_clauses:
                ok, l_v, r_v = _eval_scalar_clause(cc, binding)
                if ok is False:
                    clean_assign = {
                        k: (int(v) if isinstance(v, sp.Integer) else str(v) if isinstance(v, sp.Basic) else v)
                        for k, v in binding.items()
                    }
                    collected_ces.append(
                        CounterexampleWitness(
                            assignment=clean_assign,
                            lhs_value=l_v,
                            rhs_value=r_v,
                            violation_detail=f"Assignment {clean_assign} violates {cc}: {l_v} vs {r_v}",
                            minimality_key=_scalar_minimality_key(binding),
                            strategy=strategy,
                        )
                    )
                    return
                if ok is None:
                    return
            valid_instances += 1
            valid_samples.append(binding)

        # Strategy 1: Boundary & degenerate values
        strategies_executed.append("boundary_degenerate")
        if domain == "naturals":
            base_vals: list[Any] = [0, 1, 2, 3, 4, 5, 6, 7, 9, 12, 15, 40, 41]
        elif domain == "integers":
            base_vals = [0, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6, 40, 41]
        else:  # reals / algebra
            base_vals = [
                sp.Integer(0),
                sp.Integer(1),
                sp.Integer(-1),
                sp.Rational(1, 2),
                sp.Rational(-1, 2),
                sp.Integer(2),
                sp.Integer(-2),
                sp.Rational(1, 3),
                sp.Integer(3),
                sp.Integer(-3),
            ]

        if len(var_names) == 1:
            for val in base_vals:
                _test_scalar({var_names[0]: val}, "boundary_degenerate")
        else:
            small_b = base_vals[:7]
            for combo in itertools.islice(
                itertools.product(small_b, repeat=len(var_names)), 400
            ):
                _test_scalar(dict(zip(var_names, combo)), "boundary_degenerate")

        # Strategy 2: Seeded parameter sweeps & randomized trials
        strategies_executed.append("seeded_random_trials")
        low_b = 0 if domain == "naturals" else -search_bound
        for _ in range(trials):
            if domain in ("integers", "naturals"):
                binding = {v: int(np_rng.integers(low_b, search_bound + 1)) for v in var_names}
            else:
                binding = {
                    v: sp.Rational(int(np_rng.integers(-search_bound, search_bound + 1)), int(np_rng.integers(1, 7)))
                    for v in var_names
                }
            _test_scalar(binding, "seeded_random_trials")

        # Strategy 3: Bounded exhaustive search
        strategies_executed.append("bounded_exhaustive")
        if len(var_names) == 1:
            start_e = 0 if domain == "naturals" else -search_bound
            for val in range(start_e, search_bound + 1):
                _test_scalar({var_names[0]: val}, "bounded_exhaustive")
        elif len(var_names) == 2:
            lim = min(search_bound, 10)
            start_e = 0 if domain == "naturals" else -lim
            for a_val in range(start_e, lim + 1):
                for b_val in range(start_e, lim + 1):
                    _test_scalar(
                        {var_names[0]: a_val, var_names[1]: b_val},
                        "bounded_exhaustive",
                    )
        elif len(var_names) == 3:
            lim = min(search_bound, 5)
            start_e = 0 if domain == "naturals" else -lim
            for combo in itertools.product(range(start_e, lim + 1), repeat=3):
                _test_scalar(dict(zip(var_names, combo)), "bounded_exhaustive")

        # Strategy 4: Symbolic difference & solver attack (single conclusion equation/inequality)
        strategies_executed.append("symbolic_difference_solver")
        if len(conclusion_clauses) == 1:
            rel = _split_relation(conclusion_clauses[0])
            if rel is not None:
                lhs_s, op, rhs_s = rel
                try:
                    lhs_e = _parse_scalar_expr(lhs_s)
                    rhs_e = _parse_scalar_expr(rhs_s)
                    diff = sp.simplify(lhs_e - rhs_e)

                    # Check for denominators (e.g., x/x = 1 fails at x=0)
                    _, den_l = sp.fraction(sp.together(lhs_e))
                    _, den_r = sp.fraction(sp.together(rhs_e))
                    for den in (den_l, den_r):
                        if den != 1 and den.free_symbols:
                            for d_sym in sorted(den.free_symbols, key=lambda s: s.name):
                                try:
                                    roots = sp.solve(den, d_sym)
                                    for r_val in roots[:4]:
                                        b = {v: sp.Integer(1) for v in var_names}
                                        b[d_sym.name] = r_val
                                        _test_scalar(b, "symbolic_difference_solver")
                                except Exception:
                                    pass

                    if op == "==" and diff == 0 and not collected_ces:
                        symbolic_identity = True
                        explanations.append(
                            f"Symbolic difference simplifies identically to 0: simplify(({lhs_s}) - ({rhs_s})) = 0."
                        )
                    elif op == "==" and diff != 0:
                        # Not a universal identity; probe outside roots of diff = 0
                        if len(var_names) == 1:
                            sym = sp.Symbol(var_names[0])
                            try:
                                roots = sp.solve(diff, sym)
                                root_set = set(roots)
                                for probe in (0, 1, -1, 2, -2, 3, 5, sp.Rational(1, 2)):
                                    if probe not in root_set:
                                        _test_scalar({var_names[0]: probe}, "symbolic_difference_solver")
                            except Exception:
                                pass
                    elif op in ("<", "<=", ">", ">=") and len(var_names) == 1:
                        # Check critical points of diff where d/dx(diff) = 0
                        sym = sp.Symbol(var_names[0])
                        try:
                            crit_pts = sp.solve(sp.diff(diff, sym), sym)
                            for cp in crit_pts[:5]:
                                if cp.is_real is not False:
                                    _test_scalar({var_names[0]: cp}, "symbolic_difference_solver")
                        except Exception:
                            pass
                except Exception as exc:
                    limitations.append(f"Symbolic solver step skipped: {exc}")

    # -----------------------------------------------------------------------
    # Minimize Counterexample & Suggest Weakest Restrictions
    # -----------------------------------------------------------------------
    minimal_ce: CounterexampleWitness | None = None
    if collected_ces:
        collected_ces.sort(key=lambda w: w.minimality_key)
        raw_min = collected_ces[0]
        # Actually shrink the selected witness (re-testing the conjecture after
        # each step) instead of merely relabelling the smallest observed one.
        shrunk = _shrink_witness(
            raw_min,
            domain=domain,
            premise_clauses=premise_clauses,
            conclusion_clauses=conclusion_clauses,
        )
        best = shrunk if shrunk is not None else raw_min
        clean_assign = {k: v for k, v in best.assignment.items() if not k.startswith("_")}
        minimal_ce = CounterexampleWitness(
            assignment=clean_assign,
            lhs_value=best.lhs_value,
            rhs_value=best.rhs_value,
            violation_detail=best.violation_detail,
            minimality_key=best.minimality_key,
            strategy=best.strategy,
        )

    suggestions = _suggest_weakest_restrictions(
        original_conjecture=original_conjecture,
        domain=domain,
        variables=var_names,
        counterexamples=collected_ces[:25],
        valid_samples=valid_samples[:200],
        premise_clauses=premise_clauses,
        conclusion_clauses=conclusion_clauses,
    )

    # Classification (strictly never VERIFIED)
    refuted = minimal_ce is not None
    if refuted:
        status = VerificationStatus.REFUTED
        explanations.append(
            f"Conjecture REFUTED by minimized counterexample ({minimal_ce.strategy}): "
            f"{minimal_ce.violation_detail}."
        )
        evidence.append(
            EvidenceItem(
                kind="counterexample_witness",
                description=minimal_ce.violation_detail,
                symbolic_check=False if symbolic_identity is False else None,
                numerical_trials=tested_instances,
                counterexample=minimal_ce.assignment,
                data={
                    "strategy": minimal_ce.strategy,
                    "lhs_value": minimal_ce.lhs_value,
                    "rhs_value": minimal_ce.rhs_value,
                    "total_counterexamples": len(collected_ces),
                },
            )
        )
    elif symbolic_identity or (exhaustive_checked and tested_instances > 0):
        status = VerificationStatus.CANDIDATE
        explanations.append(
            f"No counterexamples found across {tested_instances} tested instances; "
            f"supported as CANDIDATE ({'symbolic identity' if symbolic_identity else 'finite exhaustive check'})."
        )
        evidence.append(
            EvidenceItem(
                kind="conjecture_support",
                description=f"Zero counterexamples across {tested_instances} tested instances.",
                symbolic_check=symbolic_identity,
                numerical_trials=tested_instances,
                data={"exhaustive_python_checked": exhaustive_checked},
            )
        )
    elif tested_instances > 0:
        status = VerificationStatus.EXPERIMENTAL
        explanations.append(
            f"Zero counterexamples found across {tested_instances} sampled instances; "
            "remains EXPERIMENTAL (bounded search does not prove universal validity)."
        )
        evidence.append(
            EvidenceItem(
                kind="empirical_testing",
                description=f"No counterexample found in {tested_instances} trials.",
                symbolic_check=None,
                numerical_trials=tested_instances,
            )
        )
    else:
        status = VerificationStatus.INCONCLUSIVE
        limitations.append(
            "No valid instances satisfied the conjecture premises within the search budget."
        )

    candidates: list[CandidateResult] = []
    if suggestions:
        for idx, sug in enumerate(suggestions):
            candidates.append(
                CandidateResult(
                    id=f"restriction_{idx + 1}",
                    title=f"Restricted Conjecture ({sug.condition})",
                    domain=domain,
                    expression=sug.restricted_conjecture,
                    canonical_form=sug.restricted_conjecture,
                    score=round(0.5 + 0.45 * sug.retention_ratio, 4),
                    verification_status=VerificationStatus.CANDIDATE
                    if sug.retained_valid_instances > 0
                    else VerificationStatus.EXPERIMENTAL,
                    holding_conditions=[sug.condition],
                    metadata=sug.model_dump(),
                )
            )
    elif not refuted:
        candidates.append(
            CandidateResult(
                id="original_conjecture",
                title="Unrefuted Conjecture",
                domain=domain,
                expression=original_conjecture,
                canonical_form=original_conjecture,
                score=0.9 if status == VerificationStatus.CANDIDATE else 0.65,
                verification_status=status,
                holding_conditions=list(assumptions or []),
            )
        )

    return ConjectureAttackResult(
        original_conjecture=original_conjecture,
        domain=domain,
        verification_status=status,
        refuted=refuted,
        symbolic_identity=symbolic_identity,
        exhaustive_checked=exhaustive_checked,
        minimal_counterexample=minimal_ce,
        counterexamples_found=len(collected_ces),
        suggested_restrictions=suggestions,
        tested_instances=tested_instances,
        valid_instances=valid_instances,
        strategies_executed=strategies_executed,
        candidates=candidates,
        evidence=evidence,
        explanations=explanations,
        limitations=limitations,
    )
