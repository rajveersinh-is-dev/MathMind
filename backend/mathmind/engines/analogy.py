"""Module D: Cross-Domain Analogy Engine.

Extracts domain-independent structural signatures across graphs, matrices,
permutation matrices, finite groups/Cayley tables, linear recurrences,
companion operators, posets/DAGs, and algebraic expressions. Computes rigorous
cross-domain structural alignments, classifies correspondences strictly into
``EXACT_ISOMORPHISM``, ``HOMOMORPHISM``, ``PARTIAL_CORRESPONDENCE``,
``HEURISTIC_ANALOGY``, or ``SUPERFICIAL_RESEMBLANCE``, and transfers plus
independently validates ``source_claim`` in the target domain.
"""

from __future__ import annotations

import hashlib
import itertools
import json
import re
import time
import uuid
from collections import Counter
from dataclasses import dataclass, field
from typing import Any

import networkx as nx
import numpy as np
import sympy as sp

from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import MathMindError, UnsupportedNotationError
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.sandbox import parse_safe_equation, parse_safe_expression
from mathmind.core.schemas import (
    CandidateResult,
    ComputationalCost,
    EvidenceItem,
    OperatorOutput,
    ReproducibilityMetadata,
    SuggestedOperation,
    TransferAnalogyInput,
)
from mathmind.engines.structure import _parse_scalar_entry
from mathmind.knowledge.similarity import compute_structural_fingerprint

CLASS_EXACT_ISOMORPHISM = "EXACT_ISOMORPHISM"
CLASS_HOMOMORPHISM = "HOMOMORPHISM"
CLASS_PARTIAL_CORRESPONDENCE = "PARTIAL_CORRESPONDENCE"
CLASS_HEURISTIC_ANALOGY = "HEURISTIC_ANALOGY"
CLASS_SUPERFICIAL_RESEMBLANCE = "SUPERFICIAL_RESEMBLANCE"


@dataclass
class StructuralSignature:
    """Domain-independent structural signature for cross-domain analogy."""

    domain: str
    size: int
    arity: int
    commutativity: bool | None
    associativity: bool | None
    has_identity: bool | None
    has_inverses: bool | None
    wl1_histogram: dict[str, int]
    wl1_hash: str
    eigenvalue_signature: list[str]
    recurrence_order: int | None
    characteristic_roots: list[str]
    degree_sequence: list[Any]
    extra: dict[str, Any] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        return {
            "domain": self.domain,
            "size": self.size,
            "arity": self.arity,
            "commutativity": self.commutativity,
            "associativity": self.associativity,
            "has_identity": self.has_identity,
            "has_inverses": self.has_inverses,
            "wl1_histogram": self.wl1_histogram,
            "wl1_hash": self.wl1_hash,
            "eigenvalue_signature": self.eigenvalue_signature,
            "recurrence_order": self.recurrence_order,
            "characteristic_roots": self.characteristic_roots,
            "degree_sequence": self.degree_sequence,
            "extra": self.extra,
        }


@dataclass
class AnalogyTransferResult:
    """Result returned by Module D Cross-Domain Analogy Engine."""

    classification: str
    similarity_score: float
    source_signature: StructuralSignature
    target_signature: StructuralSignature
    mapping: dict[str, str]
    claim_transfer_status: VerificationStatus | None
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
            "classification": self.classification,
            "similarity_score": self.similarity_score,
            "source_signature": self.source_signature.to_dict(),
            "target_signature": self.target_signature.to_dict(),
            "mapping": self.mapping,
            "claim_transfer_status": self.claim_transfer_status.value if self.claim_transfer_status else None,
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
        operator_name: str = "transfer_analogy",
        input_summary: str = "",
        operation_id: str | None = None,
    ) -> OperatorOutput:
        return OperatorOutput(
            operation_id=operation_id or str(uuid.uuid4()),
            operator_name=operator_name,
            input_summary=input_summary or f"analogy {self.source_signature.domain} -> {self.target_signature.domain}",
            candidates=self.candidates,
            mathematical_explanations=self.mathematical_explanations,
            verification_status=self.verification_status,
            evidence=self.evidence,
            computational_cost=ComputationalCost(
                wall_ms=round(self.wall_ms, 4),
                cpu_ms=round(self.cpu_ms, 4),
                iterations=len(self.candidates),
                memory_peak_mb=0.0,
            ),
            known_limitations=self.known_limitations,
            reproducibility=self.reproducibility,
            suggested_next_operations=self.suggested_next_operations,
        )


def _compute_wl1(graph: nx.Graph, rounds: int = 3) -> tuple[dict[str, int], str]:
    """Compute 1-dimensional Weisfeiler-Lehman color histogram and hash."""
    if graph.number_of_nodes() == 0:
        return {}, hashlib.sha256(b"empty_wl1").hexdigest()[:16]

    if graph.is_directed():
        colors: dict[Any, str] = {
            n: f"{graph.in_degree(n)}:{graph.out_degree(n)}" for n in graph.nodes()
        }
    else:
        colors = {n: str(graph.degree(n)) for n in graph.nodes()}

    for _ in range(rounds):
        new_colors: dict[Any, str] = {}
        for n in graph.nodes():
            if graph.is_directed():
                nbr_sigs = sorted(
                    [f"out:{colors[v]}" for v in graph.successors(n)]
                    + [f"in:{colors[u]}" for u in graph.predecessors(n)]
                )
            else:
                nbr_sigs = sorted(colors[v] for v in graph.neighbors(n))
            raw = f"{colors[n]}|{','.join(nbr_sigs)}"
            new_colors[n] = hashlib.sha256(raw.encode("utf-8")).hexdigest()[:12]
        colors = new_colors

    hist = dict(sorted(Counter(colors.values()).items()))
    wl_hash = hashlib.sha256(json.dumps(hist, sort_keys=True).encode("utf-8")).hexdigest()[:16]
    return hist, wl_hash


def _eigenvalue_signature(arr: np.ndarray) -> list[str]:
    if arr.size == 0 or arr.shape[0] != arr.shape[1]:
        return []
    eigs = np.linalg.eigvals(arr.astype(float))
    normed = sorted(
        (round(float(z.real), 6), round(float(z.imag), 6))
        for z in eigs
    )
    out: list[str] = []
    for re_v, im_v in normed:
        r_clean = 0.0 if abs(re_v) < 1e-9 else re_v
        i_clean = 0.0 if abs(im_v) < 1e-9 else im_v
        if i_clean == 0.0:
            out.append(f"{r_clean:.6g}")
        else:
            out.append(f"{r_clean:.6g}{i_clean:+.6g}j")
    return out


_NEGATION_TOKENS = frozenset(
    {"not", "non", "no", "never", "neither", "nor", "cannot", "isn't", "isnt", "doesn't", "doesnt"}
)
_NEGATION_PREFIXES = ("non", "dis", "in", "un", "a")


def _claim_predicate(claim: str, *stems: str) -> bool | None:
    """Return True if the claim asserts a predicate, False if it asserts its negation.

    ``None`` means no stem occurs. Matching is token based, so ``disconnected``
    never counts as ``connected`` and ``not commutative`` flips polarity.
    ``antisymmetric`` is a different predicate, not ``not symmetric``, and is
    therefore left undecided.
    """
    text = claim.lower().replace("-", " ").replace("_", " ")
    tokens = [tok for tok in re.split(r"[^a-z]+", text) if tok]
    for i, tok in enumerate(tokens):
        for stem in stems:
            pos = tok.find(stem.lower())
            if pos < 0:
                continue
            prefix = tok[:pos]
            if prefix == "anti":
                return None
            if prefix in _NEGATION_PREFIXES:
                return False
            if i > 0 and tokens[i - 1] in _NEGATION_TOKENS:
                return False
            return True
    return None


def _find_odd_cycle(graph: nx.Graph) -> list[list[Any]] | None:
    """Return the edges of an odd cycle from a 2-coloring conflict, or None."""
    color: dict[Any, int] = {}
    parent: dict[Any, Any | None] = {}
    for start in graph.nodes():
        if start in color:
            continue
        color[start] = 0
        parent[start] = None
        queue = [start]
        while queue:
            u = queue.pop(0)
            for v in graph.neighbors(u):
                if v not in color:
                    color[v] = 1 - color[u]
                    parent[v] = u
                    queue.append(v)
                elif color[v] == color[u]:
                    path_u = [u]
                    while parent[path_u[-1]] is not None:
                        path_u.append(parent[path_u[-1]])
                    pos_u = {node: i for i, node in enumerate(path_u)}
                    path_v = [v]
                    while path_v[-1] not in pos_u:
                        p = parent[path_v[-1]]
                        if p is None:
                            break
                        path_v.append(p)
                    if path_v[-1] not in pos_u:
                        continue
                    seq = [u, v] + path_v[1:] + list(reversed(path_u[:-1]))
                    edges = [[seq[i], seq[i + 1]] for i in range(len(seq) - 1)]
                    if len(edges) % 2 == 1:
                        return edges
    return None


def _jordan_blocks(mat: sp.Matrix) -> list[tuple[str, int]] | None:
    """Multiset of (eigenvalue, block size) from an exact Jordan form, or None."""
    try:
        _, j_mat = mat.jordan_form()
    except Exception:
        return None
    blocks: list[tuple[str, int]] = []
    i = 0
    n = j_mat.rows
    while i < n:
        eigen = j_mat[i, i]
        size = 1
        while i + size < n and j_mat[i + size - 1, i + size] != 0:
            size += 1
        blocks.append((str(sp.simplify(eigen)), size))
        i += size
    return sorted(blocks)


def _is_permutation_matrix(mat: np.ndarray) -> bool:
    if mat.ndim != 2 or mat.shape[0] != mat.shape[1] or mat.shape[0] == 0:
        return False
    n = mat.shape[0]
    for i in range(n):
        row_ones = 0
        for j in range(n):
            v = mat[i, j]
            if abs(v - 1.0) < 1e-9:
                row_ones += 1
            elif abs(v) > 1e-9:
                return False
        if row_ones != 1:
            return False
    for j in range(n):
        if abs(np.sum(mat[:, j]) - 1.0) > 1e-9:
            return False
    return True


def _is_companion_matrix(mat: np.ndarray) -> bool:
    if mat.ndim != 2 or mat.shape[0] != mat.shape[1] or mat.shape[0] < 2:
        return False
    n = mat.shape[0]
    for i in range(1, n):
        for j in range(n):
            expected = 1.0 if j == i - 1 else 0.0
            if abs(mat[i, j] - expected) > 1e-9:
                return False
    return True


def _build_cyclic_group_table(n: int) -> tuple[list[str], list[list[int]]]:
    elems = [str(i) for i in range(n)]
    table = [[(i + j) % n for j in range(n)] for i in range(n)]
    return elems, table


def _build_s3_table() -> tuple[list[str], list[list[int]]]:
    perms = list(itertools.permutations([0, 1, 2]))
    idx_map = {p: i for i, p in enumerate(perms)}
    elems = ["".join(str(x + 1) for x in p) for p in perms]
    table = [
        [idx_map[tuple(perms[i][perms[j][k]] for k in range(3))] for j in range(6)]
        for i in range(6)
    ]
    return elems, table


def _normalize_group_object(obj: dict[str, Any]) -> tuple[list[str], list[list[int]]]:
    """Parse finite group Cayley table into element labels and 0-based index table."""
    if "cayley_table" in obj:
        raw_table = obj["cayley_table"]
        if not isinstance(raw_table, list) or not raw_table:
            raise UnsupportedNotationError("Group 'cayley_table' must be a non-empty 2D list")
        n = len(raw_table)
        if any(not isinstance(r, list) or len(r) != n for r in raw_table):
            raise UnsupportedNotationError("Group 'cayley_table' must be square")
        elems = [str(e) for e in obj.get("elements", list(range(n)))]
        if len(elems) != n:
            elems = [str(i) for i in range(n)]
        label_to_idx: dict[Any, int] = {}
        for i, el in enumerate(elems):
            label_to_idx[el] = i
        # Also allow raw integer indices directly if elements are strings like 'e', 'a'
        table: list[list[int]] = []
        for row in raw_table:
            mapped_row: list[int] = []
            for cell in row:
                if isinstance(cell, int) and 0 <= cell < n and str(cell) not in label_to_idx:
                    mapped_row.append(cell)
                elif str(cell) in label_to_idx:
                    mapped_row.append(label_to_idx[str(cell)])
                else:
                    raise UnsupportedNotationError(
                        f"Cayley table entry {cell!r} not found in group elements"
                    )
            table.append(mapped_row)
        return elems, table

    gname = str(obj.get("group_name", "")).strip().upper()
    if gname.startswith(("Z_", "C_")):
        try:
            order = int(gname.split("_", 1)[1])
            if 1 <= order <= 20:
                return _build_cyclic_group_table(order)
        except ValueError:
            pass
    if gname in ("S_3", "S3", "D_3", "D3"):
        return _build_s3_table()
    if gname in ("V_4", "V4", "KLEIN_4"):
        return ["e", "a", "b", "c"], [
            [0, 1, 2, 3],
            [1, 0, 3, 2],
            [2, 3, 0, 1],
            [3, 2, 1, 0],
        ]

    raise UnsupportedNotationError(
        "Group object must supply 'cayley_table' (2D list) or supported 'group_name'"
    )


def _analyze_cayley_table(table: list[list[int]]) -> tuple[bool, bool, bool, bool, int | None]:
    """Return (commutative, associative, has_identity, has_inverses, identity_idx)."""
    n = len(table)
    commutative = all(table[i][j] == table[j][i] for i in range(n) for j in range(n))
    associative = all(
        table[table[i][j]][k] == table[i][table[j][k]]
        for i in range(n)
        for j in range(n)
        for k in range(n)
    )
    identity_idx: int | None = None
    for e in range(n):
        if all(table[e][x] == x and table[x][e] == x for x in range(n)):
            identity_idx = e
            break
    has_identity = identity_idx is not None
    has_inverses = False
    if identity_idx is not None:
        has_inverses = all(
            any(table[x][y] == identity_idx and table[y][x] == identity_idx for y in range(n))
            for x in range(n)
        )
    return commutative, associative, has_identity, has_inverses, identity_idx


def _matrix_to_cyclic_group(mat: np.ndarray, max_order: int = 16) -> tuple[list[str], list[list[int]]] | None:
    """If matrix has finite multiplicative order <= max_order, construct its cyclic group Cayley table."""
    n = mat.shape[0]
    ident = np.eye(n)
    powers: list[np.ndarray] = [ident]
    curr = mat.copy()
    for step in range(1, max_order + 1):
        if np.allclose(curr, ident, atol=1e-7):
            order = step
            elems = [f"M^{k}" for k in range(order)]
            table = [[(i + j) % order for j in range(order)] for i in range(order)]
            return elems, table
        powers.append(curr)
        curr = curr @ mat
    return None


def _detect_object_domain(obj: dict[str, Any]) -> str:
    explicit = str(obj.get("domain", obj.get("type", ""))).strip().lower()
    if explicit in (
        "graph",
        "matrix",
        "permutation_matrix",
        "adjacency_matrix",
        "group",
        "linear_recurrence",
        "recurrence",
        "companion_operator",
        "poset",
        "dag",
        "algebraic",
        "expression",
    ):
        return explicit
    if "cayley_table" in obj or "group_name" in obj:
        return "group"
    if "coefficients" in obj:
        return "linear_recurrence"
    if "pairs" in obj or "relations" in obj:
        return "poset"
    if "edges" in obj or "adjacency" in obj or "adjacency_matrix" in obj:
        if obj.get("directed") and obj.get("is_dag"):
            return "dag"
        return "graph"
    if "matrix" in obj:
        arr = np.asarray(obj["matrix"], dtype=float)
        if _is_permutation_matrix(arr):
            return "permutation_matrix"
        if _is_companion_matrix(arr):
            return "companion_operator"
        return "matrix"
    if "expression" in obj:
        return "algebraic"
    raise UnsupportedNotationError("Could not detect domain of analogy object")


def _extract_object_bundle(obj: dict[str, Any]) -> tuple[StructuralSignature, dict[str, Any]]:
    """Parse an analogy object into its StructuralSignature and internal canonical representation."""
    raw_dom = _detect_object_domain(obj)

    if raw_dom == "graph":
        directed = bool(obj.get("directed", False))
        g: nx.Graph = nx.DiGraph() if directed else nx.Graph()
        if isinstance(obj.get("nodes"), list):
            g.add_nodes_from(obj["nodes"])
        weighted = False
        if "edges" in obj:
            for e in obj["edges"]:
                if len(e) >= 3:
                    g.add_edge(e[0], e[1], weight=e[2])
                    weighted = weighted or e[2] != 1
                else:
                    g.add_edge(e[0], e[1])
        elif "adjacency" in obj or "adjacency_matrix" in obj:
            adj = np.asarray(obj.get("adjacency", obj.get("adjacency_matrix")), dtype=float)
            n = adj.shape[0]
            g.add_nodes_from(range(n))
            for i in range(n):
                for j in range(n):
                    if abs(adj[i, j]) > 1e-9 and (directed or i <= j):
                        g.add_edge(i, j, weight=adj[i, j])
                        weighted = weighted or adj[i, j] != 1
        nodes_sorted = sorted(g.nodes(), key=str)
        adj_np = nx.to_numpy_array(g, nodelist=nodes_sorted, dtype=float) if nodes_sorted else np.zeros((0, 0))
        wl_hist, wl_hash = _compute_wl1(g)
        eigs = _eigenvalue_signature(adj_np)
        deg_seq = (
            sorted((g.in_degree(v), g.out_degree(v)) for v in nodes_sorted)
            if directed
            else sorted(g.degree(v) for v in nodes_sorted)
        )
        sig = StructuralSignature(
            domain="graph",
            size=g.number_of_nodes(),
            arity=2,
            commutativity=not directed,
            associativity=None,
            has_identity=None,
            has_inverses=None,
            wl1_histogram=wl_hist,
            wl1_hash=wl_hash,
            eigenvalue_signature=eigs,
            recurrence_order=None,
            characteristic_roots=[],
            degree_sequence=deg_seq,
            extra={"directed": directed, "num_edges": g.number_of_edges()},
        )
        return sig, {"graph": g, "adj": adj_np, "nodes": nodes_sorted, "weighted": weighted}

    if raw_dom in ("matrix", "permutation_matrix", "adjacency_matrix", "companion_operator") and "matrix" in obj:
        exact_rows = [[_parse_scalar_entry(c) for c in row] for row in obj["matrix"]]
        exact_mat = sp.Matrix(exact_rows)
        arr = np.asarray(
            [[float(v.evalf()) for v in row] for row in exact_rows],
            dtype=float,
        )
        if arr.ndim != 2 or arr.shape[0] == 0:
            raise UnsupportedNotationError("Matrix object must be non-empty 2D list")
        n, m = arr.shape
        is_square = n == m
        is_perm = _is_permutation_matrix(arr)
        is_comp = _is_companion_matrix(arr)
        dom_label = (
            "permutation_matrix"
            if (raw_dom == "permutation_matrix" or is_perm)
            else ("companion_operator" if (raw_dom == "companion_operator" or is_comp) else "matrix")
        )
        sym_comm = bool(is_square and np.allclose(arr, arr.T, atol=1e-9))
        has_id = bool(is_square and np.allclose(arr, np.eye(n), atol=1e-9))
        det_val = float(np.linalg.det(arr)) if is_square else 0.0
        has_inv = bool(is_square and abs(det_val) > 1e-9)
        eigs = _eigenvalue_signature(arr) if is_square else []

        # Construct induced graph for WL-1
        is_sym_adj = bool(is_square and sym_comm)
        g_mat: nx.Graph = nx.Graph() if is_sym_adj else nx.DiGraph()
        g_mat.add_nodes_from(range(max(n, m)))
        for i in range(n):
            for j in range(m):
                if abs(arr[i, j]) > 1e-9 and (not is_sym_adj or i <= j):
                    g_mat.add_edge(i, j)
        wl_hist, wl_hash = _compute_wl1(g_mat)
        deg_seq = sorted(d for _, d in g_mat.degree())

        extra: dict[str, Any] = {"shape": [n, m], "det": round(det_val, 6), "trace": round(float(np.trace(arr)), 6) if is_square else None}
        cyclic_grp = _matrix_to_cyclic_group(arr) if is_perm or (is_square and n <= 8 and abs(abs(det_val) - 1.0) < 1e-6) else None
        if cyclic_grp is not None:
            extra["generated_cyclic_order"] = len(cyclic_grp[0])

        rec_order = n if dom_label == "companion_operator" else None
        sig = StructuralSignature(
            domain=dom_label,
            size=n,
            arity=2 if is_square else 1,
            commutativity=sym_comm,
            associativity=True,
            has_identity=has_id,
            has_inverses=has_inv,
            wl1_histogram=wl_hist,
            wl1_hash=wl_hash,
            eigenvalue_signature=eigs,
            recurrence_order=rec_order,
            characteristic_roots=eigs if is_comp else [],
            degree_sequence=deg_seq,
            extra=extra,
        )
        weighted = bool(arr.size and not np.all((arr == 0) | (arr == 1)))
        return sig, {
            "matrix": arr,
            "matrix_exact": exact_mat,
            "weighted": weighted,
            "graph": g_mat,
            "cyclic_group": cyclic_grp,
            "coefficients": arr[0].tolist() if is_comp else None,
        }

    if raw_dom == "group":
        elems, table = _normalize_group_object(obj)
        n = len(elems)
        comm, assoc, has_id, has_inv, id_idx = _analyze_cayley_table(table)
        # Build element-order multiset and commuting graph for WL-1
        elem_orders: list[int] = []
        if id_idx is not None:
            for a in range(n):
                cur = a
                ord_val = 1
                while cur != id_idx and ord_val <= n:
                    cur = table[cur][a]
                    ord_val += 1
                elem_orders.append(ord_val)

        comm_graph = nx.Graph()
        comm_graph.add_nodes_from(range(n))
        for i in range(n):
            for j in range(i + 1, n):
                if table[i][j] == table[j][i]:
                    comm_graph.add_edge(i, j)
        wl_hist, wl_hash = _compute_wl1(comm_graph)
        sig = StructuralSignature(
            domain="group",
            size=n,
            arity=2,
            commutativity=comm,
            associativity=assoc,
            has_identity=has_id,
            has_inverses=has_inv,
            wl1_histogram=wl_hist,
            wl1_hash=wl_hash,
            eigenvalue_signature=[],
            recurrence_order=None,
            characteristic_roots=[],
            degree_sequence=sorted(elem_orders) if elem_orders else sorted(d for _, d in comm_graph.degree()),
            extra={"identity_index": id_idx, "element_orders": sorted(elem_orders)},
        )
        return sig, {"elements": elems, "table": table, "identity_idx": id_idx, "element_orders": elem_orders}

    if raw_dom in ("linear_recurrence", "recurrence", "companion_operator"):
        coeffs_raw = obj.get("coefficients")
        if not isinstance(coeffs_raw, list) or not coeffs_raw:
            raise UnsupportedNotationError("Linear recurrence requires non-empty 'coefficients' list")
        coeffs = [
            float(parse_safe_expression(c).evalf()) if isinstance(c, str) else float(c)
            for c in coeffs_raw
        ]
        k = len(coeffs)
        comp = np.zeros((k, k), dtype=float)
        comp[0, :] = coeffs
        for i in range(1, k):
            comp[i, i - 1] = 1.0
        eigs = _eigenvalue_signature(comp)
        g_comp = nx.DiGraph()
        g_comp.add_nodes_from(range(k))
        for i in range(k):
            for j in range(k):
                if abs(comp[i, j]) > 1e-9:
                    g_comp.add_edge(i, j)
        wl_hist, wl_hash = _compute_wl1(g_comp)
        sig = StructuralSignature(
            domain="linear_recurrence",
            size=k,
            arity=1,
            commutativity=False if k > 1 else True,
            associativity=True,
            has_identity=None,
            has_inverses=abs(coeffs[-1]) > 1e-9,
            wl1_histogram=wl_hist,
            wl1_hash=wl_hash,
            eigenvalue_signature=eigs,
            recurrence_order=k,
            characteristic_roots=eigs,
            degree_sequence=sorted((g_comp.in_degree(v), g_comp.out_degree(v)) for v in g_comp.nodes()),
            extra={"coefficients": coeffs},
        )
        return sig, {"coefficients": coeffs, "matrix": comp, "graph": g_comp}

    if raw_dom in ("poset", "dag"):
        dg = nx.DiGraph()
        if isinstance(obj.get("elements"), list):
            dg.add_nodes_from(obj["elements"])
        elif isinstance(obj.get("nodes"), list):
            dg.add_nodes_from(obj["nodes"])
        pairs = obj.get("pairs", obj.get("relations", obj.get("edges", [])))
        for p in pairs:
            if len(p) != 2:
                raise UnsupportedNotationError("Poset/DAG relation pairs must have 2 elements")
            dg.add_edge(p[0], p[1])
        is_dag = nx.is_directed_acyclic_graph(dg)
        # For poset/DAG comparison, ignore self-loops if reflexive poset and build transitive closure
        strict_dg = nx.DiGraph()
        strict_dg.add_nodes_from(dg.nodes())
        for u, v in dg.edges():
            if u != v:
                strict_dg.add_edge(u, v)
        tc = nx.transitive_closure(strict_dg) if nx.is_directed_acyclic_graph(strict_dg) else strict_dg
        wl_hist, wl_hash = _compute_wl1(tc)
        nodes_sorted = sorted(tc.nodes(), key=str)
        adj_np = nx.to_numpy_array(tc, nodelist=nodes_sorted, dtype=float) if nodes_sorted else np.zeros((0, 0))
        sig = StructuralSignature(
            domain=raw_dom,
            size=tc.number_of_nodes(),
            arity=2,
            commutativity=False,
            associativity=True,
            has_identity=all(dg.has_edge(u, u) for u in dg.nodes()),
            has_inverses=False,
            wl1_histogram=wl_hist,
            wl1_hash=wl_hash,
            eigenvalue_signature=_eigenvalue_signature(adj_np),
            recurrence_order=None,
            characteristic_roots=[],
            degree_sequence=sorted((tc.in_degree(v), tc.out_degree(v)) for v in nodes_sorted),
            extra={"is_acyclic": is_dag, "transitive_edge_count": tc.number_of_edges()},
        )
        return sig, {"graph": tc, "raw_graph": dg, "nodes": nodes_sorted}

    # algebraic expression
    expr_str = obj.get("expression")
    if not isinstance(expr_str, str) or not expr_str.strip():
        raise UnsupportedNotationError("Algebraic object requires non-empty 'expression'")
    lhs, rhs = parse_safe_equation(expr_str)
    expr = lhs - rhs if rhs is not None else lhs
    syms = sorted((s for s in expr.free_symbols if isinstance(s, sp.Symbol)), key=lambda s: s.name)
    comm = False
    if len(syms) == 2:
        comm = bool(sp.simplify(expr.subs({syms[0]: syms[1], syms[1]: syms[0]}, simultaneous=True) - expr) == 0)
    g_ast = nx.DiGraph()

    def _add_ast(node: sp.Basic, pid: str | None) -> None:
        nid = f"n_{g_ast.number_of_nodes()}"
        g_ast.add_node(nid, op=type(node).__name__)
        if pid is not None:
            g_ast.add_edge(pid, nid)
        for ch in node.args:
            _add_ast(ch, nid)

    _add_ast(expr, None)
    wl_hist, wl_hash = _compute_wl1(g_ast)
    sig = StructuralSignature(
        domain="algebraic",
        size=g_ast.number_of_nodes(),
        arity=len(syms),
        commutativity=comm,
        associativity=None,
        has_identity=None,
        has_inverses=None,
        wl1_histogram=wl_hist,
        wl1_hash=wl_hash,
        eigenvalue_signature=[],
        recurrence_order=None,
        characteristic_roots=[],
        degree_sequence=sorted(d for _, d in g_ast.degree()),
        extra={"variables": [s.name for s in syms]},
    )
    return sig, {"expr": expr, "symbols": syms, "graph": g_ast}


def _find_group_isomorphism(
    elems_a: list[str],
    table_a: list[list[int]],
    elems_b: list[str],
    table_b: list[list[int]],
) -> dict[str, str] | None:
    """Exact backtracking isomorphism search between two finite groups."""
    n = len(table_a)
    if n != len(table_b) or n > 16:
        return None
    _, _, _, _, id_a = _analyze_cayley_table(table_a)
    _, _, _, _, id_b = _analyze_cayley_table(table_b)
    if (id_a is None) != (id_b is None):
        return None

    def _orders(table: list[list[int]], id_idx: int | None) -> list[int]:
        if id_idx is None:
            return [0] * len(table)
        res = []
        for a in range(len(table)):
            cur, k = a, 1
            while cur != id_idx and k <= len(table):
                cur = table[cur][a]
                k += 1
            res.append(k)
        return res

    ord_a = _orders(table_a, id_a)
    ord_b = _orders(table_b, id_b)
    if sorted(ord_a) != sorted(ord_b):
        return None

    mapping = [-1] * n
    used = [False] * n
    if id_a is not None and id_b is not None:
        mapping[id_a] = id_b
        used[id_b] = True

    order_indices = [i for i in range(n) if mapping[i] == -1]
    order_indices.sort(key=lambda idx: sum(1 for j in range(n) if ord_b[j] == ord_a[idx]))

    def _consistent(pos_idx: int, cand_b: int) -> bool:
        for i in range(n):
            if mapping[i] != -1:
                if mapping[table_a[pos_idx][i]] != -1 and table_b[cand_b][mapping[i]] != mapping[table_a[pos_idx][i]]:
                    return False
                if mapping[table_a[i][pos_idx]] != -1 and table_b[mapping[i]][cand_b] != mapping[table_a[i][pos_idx]]:
                    return False
        return True

    def _backtrack(step: int) -> bool:
        if step == len(order_indices):
            return all(
                mapping[table_a[i][j]] == table_b[mapping[i]][mapping[j]]
                for i in range(n)
                for j in range(n)
            )
        u = order_indices[step]
        for v in range(n):
            if used[v] or ord_b[v] != ord_a[u]:
                continue
            if not _consistent(u, v):
                continue
            mapping[u] = v
            used[v] = True
            if _backtrack(step + 1):
                return True
            mapping[u] = -1
            used[v] = False
        return False

    if _backtrack(0):
        return {elems_a[i]: elems_b[mapping[i]] for i in range(n)}
    return None


def _find_non_trivial_homomorphism(
    elems_a: list[str],
    table_a: list[list[int]],
    elems_b: list[str],
    table_b: list[list[int]],
) -> dict[str, str] | None:
    """Find a non-trivial group homomorphism phi: G_a -> G_b when orders differ or non-injective."""
    na, nb = len(table_a), len(table_b)
    if na > 12 or nb > 12:
        return None
    _, _, _, _, id_a = _analyze_cayley_table(table_a)
    _, _, _, _, id_b = _analyze_cayley_table(table_b)
    if id_a is None or id_b is None:
        return None
    mapping = [-1] * na
    mapping[id_a] = id_b
    rem = [i for i in range(na) if i != id_a]

    def _backtrack(step: int) -> bool:
        if step == len(rem):
            if len(set(mapping)) <= 1:
                return False  # exclude trivial all-identity map
            return all(
                mapping[table_a[i][j]] == table_b[mapping[i]][mapping[j]]
                for i in range(na)
                for j in range(na)
            )
        u = rem[step]
        for v in range(nb):
            mapping[u] = v
            ok = True
            for i in range(na):
                if mapping[i] != -1 and mapping[table_a[u][i]] != -1:
                    if table_b[v][mapping[i]] != mapping[table_a[u][i]]:
                        ok = False
                        break
                if mapping[i] != -1 and mapping[table_a[i][u]] != -1:
                    if table_b[mapping[i]][v] != mapping[table_a[i][u]]:
                        ok = False
                        break
            if ok and _backtrack(step + 1):
                return True
            mapping[u] = -1
        return False

    if _backtrack(0):
        return {elems_a[i]: elems_b[mapping[i]] for i in range(na)}
    return None


def _compute_alignment(
    sig_src: StructuralSignature,
    data_src: dict[str, Any],
    sig_tgt: StructuralSignature,
    data_tgt: dict[str, Any],
) -> tuple[str, float, dict[str, str], list[str]]:
    """Compute cross-domain alignment, classification, similarity score, and mapping."""
    notes: list[str] = []

    # 1. Graph <-> Graph or Graph <-> Matrix(adjacency) or Poset <-> DAG
    if "graph" in data_src and "graph" in data_tgt and (
        sig_src.domain in ("graph", "matrix", "permutation_matrix", "poset", "dag")
        and sig_tgt.domain in ("graph", "matrix", "permutation_matrix", "poset", "dag")
    ):
        g1: nx.Graph = data_src["graph"]
        g2: nx.Graph = data_tgt["graph"]
        if g1.is_directed() == g2.is_directed() and g1.number_of_nodes() == g2.number_of_nodes() and g1.number_of_edges() == g2.number_of_edges():
            gm = (
                nx.algorithms.isomorphism.DiGraphMatcher(g1, g2)
                if g1.is_directed()
                else nx.algorithms.isomorphism.GraphMatcher(g1, g2)
            )
            if gm.is_isomorphic():
                bij = {str(k): str(v) for k, v in gm.mapping.items()}
                if data_src.get("weighted") or data_tgt.get("weighted"):
                    notes.append(
                        "VF2 matched only the unweighted support/nonzero pattern; edge or matrix weights are not part of the matching, so this is a partial correspondence, not an exact isomorphism."
                    )
                    return CLASS_PARTIAL_CORRESPONDENCE, 0.8, bij, notes
                notes.append(
                    f"Verified VF2 graph isomorphism between {sig_src.domain} and {sig_tgt.domain} on {g1.number_of_nodes()} vertices."
                )
                return CLASS_EXACT_ISOMORPHISM, 1.0, bij, notes

        # Check subgraph isomorphism
        if g1.is_directed() == g2.is_directed() and g1.number_of_nodes() > 0 and g2.number_of_nodes() > 0:
            big, small = (g2, g1) if g2.number_of_nodes() >= g1.number_of_nodes() else (g1, g2)
            gm_sub = (
                nx.algorithms.isomorphism.DiGraphMatcher(big, small)
                if big.is_directed()
                else nx.algorithms.isomorphism.GraphMatcher(big, small)
            )
            if gm_sub.subgraph_is_isomorphic():
                bij = {str(k): str(v) for k, v in gm_sub.mapping.items()}
                notes.append("Verified subgraph monomorphism/embedding between source and target structures.")
                return CLASS_HOMOMORPHISM, 0.78, bij, notes

    # 2. Group <-> Group OR Group <-> Permutation Matrix (cyclic/regular group)
    grp_src = (
        (data_src["elements"], data_src["table"])
        if sig_src.domain == "group"
        else data_src.get("cyclic_group")
    )
    grp_tgt = (
        (data_tgt["elements"], data_tgt["table"])
        if sig_tgt.domain == "group"
        else data_tgt.get("cyclic_group")
    )
    if grp_src is not None and grp_tgt is not None:
        iso_map = _find_group_isomorphism(grp_src[0], grp_src[1], grp_tgt[0], grp_tgt[1])
        if iso_map is not None:
            notes.append(
                f"Verified exact group isomorphism between {sig_src.domain} and {sig_tgt.domain} (order {len(grp_src[0])})."
            )
            return CLASS_EXACT_ISOMORPHISM, 1.0, iso_map, notes
        hom_map = _find_non_trivial_homomorphism(grp_src[0], grp_src[1], grp_tgt[0], grp_tgt[1])
        if hom_map is not None:
            notes.append("Discovered non-trivial structure-preserving group homomorphism.")
            return CLASS_HOMOMORPHISM, 0.75, hom_map, notes

    # 3. Linear Recurrence <-> Companion Operator / Matrix
    if {sig_src.domain, sig_tgt.domain} <= {"linear_recurrence", "companion_operator", "matrix"} and (
        "linear_recurrence" in (sig_src.domain, sig_tgt.domain)
        or "companion_operator" in (sig_src.domain, sig_tgt.domain)
    ):
        m1 = data_src.get("matrix")
        m2 = data_tgt.get("matrix")
        if m1 is not None and m2 is not None and m1.shape == m2.shape:
            exact1 = data_src.get("matrix_exact")
            exact2 = data_tgt.get("matrix_exact")
            exact_equal = False
            if exact1 is not None and exact2 is not None and exact1.shape == exact2.shape:
                try:
                    exact_equal = sp.simplify(exact1 - exact2) == sp.zeros(*exact1.shape)
                except Exception:
                    exact_equal = False
            if exact_equal or np.array_equal(m1, m2):
                mapping = {f"state_{i}": f"basis_{i}" for i in range(m1.shape[0])}
                notes.append(
                    f"Exact operator equivalence: recurrence companion matrix matches {m2.shape[0]}x{m2.shape[1]} matrix identically."
                )
                return CLASS_EXACT_ISOMORPHISM, 1.0, mapping, notes
            if exact1 is not None and exact2 is not None and exact1.shape == exact2.shape:
                try:
                    lam = sp.Symbol("lambda")
                    cp1 = sp.expand(exact1.charpoly(lam).as_expr())
                    cp2 = sp.expand(exact2.charpoly(lam).as_expr())
                    if sp.expand(cp1 - cp2) == 0:
                        blocks1 = _jordan_blocks(exact1)
                        blocks2 = _jordan_blocks(exact2)
                        if blocks1 is not None and blocks1 == blocks2:
                            mapping = {
                                f"jordan_block_{i}": f"jordan_block_{i}"
                                for i in range(len(blocks1))
                            }
                            notes.append(
                                "Verified exact similarity: identical characteristic polynomial and identical Jordan block multiset."
                            )
                            return CLASS_EXACT_ISOMORPHISM, 0.98, mapping, notes
                except Exception:
                    pass
            if sig_src.eigenvalue_signature and sig_src.eigenvalue_signature == sig_tgt.eigenvalue_signature:
                # Rounded spectra are necessary but NOT sufficient for similarity
                # (e.g. J3 vs J2 + J1): never promote them to an exact claim.
                notes.append(
                    "Eigenvalue signatures agree (rounded; necessary but not sufficient for similarity) and no exact Jordan/rational canonical form match was established; this is a partial spectral correspondence only."
                )
                return CLASS_PARTIAL_CORRESPONDENCE, 0.7, {}, notes

    # 4. Algebraic <-> Algebraic (alpha-renaming isomorphism)
    if sig_src.domain == "algebraic" and sig_tgt.domain == "algebraic":
        e1: sp.Expr = data_src["expr"]
        e2: sp.Expr = data_tgt["expr"]
        s1: list[sp.Symbol] = data_src["symbols"]
        s2: list[sp.Symbol] = data_tgt["symbols"]
        if len(s1) == len(s2) and len(s1) <= 5:
            for perm in itertools.permutations(s2):
                sub_map = dict(zip(s1, perm))
                try:
                    if sp.simplify(e1.subs(sub_map, simultaneous=True) - e2) == 0:
                        notes.append("Verified exact algebraic alpha-equivalence under variable bijection.")
                        return CLASS_EXACT_ISOMORPHISM, 1.0, {k.name: v.name for k, v in sub_map.items()}, notes
                except Exception:
                    continue

    # 5. Quantitative multi-feature signature comparison fallback
    checks = 0
    matches = 0
    matched_props: list[str] = []
    for prop in ("commutativity", "associativity", "has_identity", "has_inverses"):
        va = getattr(sig_src, prop)
        vb = getattr(sig_tgt, prop)
        if va is not None and vb is not None:
            checks += 1
            if va == vb:
                matches += 1
                matched_props.append(prop)

    if sig_src.wl1_hash == sig_tgt.wl1_hash and sig_src.size > 0:
        matches += 2
        checks += 2
        matched_props.append("wl1_hash")
    else:
        checks += 1

    if sig_src.eigenvalue_signature and sig_tgt.eigenvalue_signature:
        checks += 2
        if sig_src.eigenvalue_signature == sig_tgt.eigenvalue_signature:
            matches += 2
            matched_props.append("eigenvalue_signature")
        elif set(sig_src.eigenvalue_signature) & set(sig_tgt.eigenvalue_signature):
            matches += 1
            matched_props.append("partial_spectrum")

    if sig_src.size == sig_tgt.size:
        checks += 1
        matches += 0.5
        matched_props.append("size")

    sim = round(matches / max(1, checks), 4)
    if sim >= 0.72 and len(matched_props) >= 2:
        notes.append(f"Partial structural correspondence on properties: {matched_props}.")
        return CLASS_PARTIAL_CORRESPONDENCE, sim, {}, notes
    if sim >= 0.45:
        notes.append(f"Heuristic structural analogy with partial overlap on: {matched_props}.")
        return CLASS_HEURISTIC_ANALOGY, sim, {}, notes
    notes.append(
        f"Superficial resemblance only (score={sim}); structural invariants diverge between {sig_src.domain} and {sig_tgt.domain}."
    )
    return CLASS_SUPERFICIAL_RESEMBLANCE, sim, {}, notes


def _evaluate_claim_in_domain(
    claim: str,
    sig: StructuralSignature,
    data: dict[str, Any],
) -> tuple[bool | None, str, dict[str, Any] | None]:
    """Independently test a mathematical claim in a concrete domain object.

    Returns ``(holds, explanation, counterexample)``. Predicate matching is
    token based and negation aware: ``disconnected`` is the negation of
    ``connected``, never an occurrence of ``connected``.
    """
    c = claim.strip().lower()

    def _finish(
        holds: bool | None,
        negated: bool,
        positive_text: str,
        negative_text: str,
        ce: dict[str, Any] | None,
    ) -> tuple[bool | None, str, dict[str, Any] | None]:
        if holds is None:
            return None, f"Claim '{claim}' could not be decided automatically in {sig.domain}.", None
        result = (not holds) if negated else holds
        if negated:
            text = f"Claim '{claim}' {'holds' if result else 'is REFUTED'}: " + (
                negative_text if not holds else positive_text
            )
        else:
            text = positive_text if holds else negative_text
        return result, text, (ce if result is False else None)

    pol = _claim_predicate(c, "abelian", "commutativ")
    if pol is not None:
        negated = not pol
        holds: bool | None = None
        ce: dict[str, Any] | None = None
        if "cyclic_group" in data and data["cyclic_group"] is not None:
            holds = True
            pos_text = f"Generated cyclic group <M> of order {len(data['cyclic_group'][0])} is abelian."
        elif sig.commutativity is True:
            holds = True
            pos_text = f"Commutativity holds in {sig.domain}."
        elif sig.commutativity is False:
            holds = False
            pos_text = f"Commutativity holds in {sig.domain}."
            ce = {"domain": sig.domain}
            if sig.domain == "group" and "table" in data:
                tbl = data["table"]
                els = data["elements"]
                for i in range(len(tbl)):
                    for j in range(len(tbl)):
                        if tbl[i][j] != tbl[j][i]:
                            ce = {"a": els[i], "b": els[j], "ab": els[tbl[i][j]], "ba": els[tbl[j][i]]}
                            break
                    if "a" in ce:
                        break
            elif "matrix" in data:
                m = data["matrix"]
                diff = m - m.T
                idx = np.argwhere(np.abs(diff) > 1e-9)
                if len(idx):
                    r, col = int(idx[0][0]), int(idx[0][1])
                    ce = {"i": r, "j": col, "M_ij": float(m[r, col]), "M_ji": float(m[col, r])}
        else:
            pos_text = ""
        if holds is not None:
            return _finish(
                holds, negated, pos_text, f"Commutativity REFUTED in {sig.domain}.", ce
            )

    pol = _claim_predicate(c, "symmetric", "symmetry")
    if pol is not None:
        ce_sym: dict[str, Any] | None = None
        if sig.commutativity is False and "matrix" in data:
            m = data["matrix"]
            diff = m - m.T
            idx = np.argwhere(np.abs(diff) > 1e-9)
            if len(idx):
                r, col = int(idx[0][0]), int(idx[0][1])
                ce_sym = {"i": r, "j": col, "M_ij": float(m[r, col]), "M_ji": float(m[col, r])}
        return _finish(
            sig.commutativity,
            not pol,
            f"Symmetry holds in {sig.domain}.",
            f"Symmetry REFUTED in {sig.domain}.",
            ce_sym,
        )

    pol = _claim_predicate(c, "associativ")
    if pol is not None:
        ce_assoc: dict[str, Any] | None = None
        if sig.associativity is False and "table" in data:
            tbl = data["table"]
            els = data["elements"]
            for i in range(len(tbl)):
                for j in range(len(tbl)):
                    for k in range(len(tbl)):
                        if tbl[tbl[i][j]][k] != tbl[i][tbl[j][k]]:
                            ce_assoc = {
                                "a": els[i],
                                "b": els[j],
                                "c": els[k],
                                "(ab)c": els[tbl[tbl[i][j]][k]],
                                "a(bc)": els[tbl[i][tbl[j][k]]],
                            }
                            break
                    if ce_assoc:
                        break
                if ce_assoc:
                    break
        return _finish(
            sig.associativity,
            not pol,
            f"Associativity holds in {sig.domain}.",
            f"Associativity REFUTED in {sig.domain}.",
            ce_assoc,
        )

    pol = _claim_predicate(c, "bipartite")
    if pol is not None and "graph" in data:
        g: nx.Graph = data["graph"]
        if g.is_directed():
            return (
                None,
                f"Bipartiteness is only evaluated for undirected graphs (got directed {sig.domain}).",
                None,
            )
        bip = nx.is_bipartite(g)
        if bip:
            return _finish(
                True, not pol, "Graph is bipartite (2-colorable).", "Graph is bipartite (2-colorable).", None
            )
        odd = _find_odd_cycle(g)
        return _finish(
            False,
            not pol,
            "Graph is bipartite (2-colorable).",
            "Graph is NOT bipartite (contains an odd cycle)." if odd else "Graph is NOT bipartite.",
            {"odd_cycle": odd} if odd else {"num_nodes": g.number_of_nodes()},
        )

    pol = _claim_predicate(c, "connected")
    if pol is not None and "graph" in data:
        g = data["graph"]
        n_nodes = g.number_of_nodes()
        comps: list[list[Any]] = []
        if n_nodes == 0:
            holds: bool | None = False
            neg_text = "Empty graph is not connected (vacuous convention)."
        else:
            try:
                if g.is_directed():
                    if "strongly" in c:
                        holds = nx.is_strongly_connected(g)
                    elif "weakly" in c:
                        holds = nx.is_weakly_connected(g)
                    else:
                        holds = nx.is_weakly_connected(g)
                else:
                    holds = nx.is_connected(g)
            except Exception:
                holds = None
            neg_text = "Graph is disconnected."
            if holds is False:
                comps = [
                    list(comp)
                    for comp in (
                        nx.weakly_connected_components(g)
                        if g.is_directed()
                        else nx.connected_components(g)
                    )
                ]
        return _finish(
            holds,
            not pol,
            "Graph is connected.",
            neg_text,
            {"components": comps} if holds is False else None,
        )

    pol_inv = _claim_predicate(c, "invertible")
    pol_sing = _claim_predicate(c, "singular")
    if pol_inv is not None or pol_sing is not None:
        negated = (not pol_inv) if pol_inv is not None else pol_sing
        return _finish(
            sig.has_inverses,
            bool(negated),
            f"Invertibility / inverse existence holds in {sig.domain}.",
            f"Invertibility REFUTED in {sig.domain}.",
            {"extra": sig.extra} if sig.has_inverses is False else None,
        )

    pol = _claim_predicate(c, "stable", "spectral")
    if pol is not None and "matrix" in data:
        eigs = np.linalg.eigvals(data["matrix"])
        rho = float(np.max(np.abs(eigs))) if len(eigs) else 0.0
        holds = rho < 1.0 - 1e-9
        return _finish(
            holds,
            not pol,
            f"Spectral radius {rho:.6g} < 1 (asymptotically stable for x_(k+1) = A x_k).",
            f"Spectral radius {rho:.6g} >= 1 (discrete-time stability REFUTED).",
            {"spectral_radius": rho},
        )

    # Try parsing claim as algebraic equation/expression in algebraic domain
    if sig.domain == "algebraic" and "expr" in data:
        try:
            lhs, rhs = parse_safe_equation(claim)
            if rhs is not None:
                diff = sp.simplify(lhs - rhs)
                if diff == 0:
                    return True, f"Algebraic identity '{claim}' holds symbolically.", None
                if diff.is_number and diff != 0:
                    # Only an exact non-zero constant difference is a refutation.
                    return (
                        False,
                        f"Algebraic claim '{claim}' refuted (non-zero constant residual={diff}).",
                        {"residual": str(diff)},
                    )
                # A non-zero normal form is not a proof of non-equivalence:
                # simplify is a heuristic, not a decision procedure.
                return (
                    None,
                    f"Algebraic claim '{claim}' undecided: simplify residual {diff} is "
                    "non-zero, but no counterexample was established.",
                    None,
                )
        except Exception:
            pass

    return None, f"Claim '{claim}' could not be decided automatically in {sig.domain}.", None


def transfer_analogy(inp: TransferAnalogyInput | dict[str, Any]) -> AnalogyTransferResult:
    """Perform cross-domain structural analogy alignment and claim transfer (Module D)."""
    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    try:
        parsed = (
            inp
            if isinstance(inp, TransferAnalogyInput)
            else TransferAnalogyInput.model_validate(inp)
        )
    except MathMindError:
        raise
    except Exception as exc:
        raise UnsupportedNotationError(f"Invalid analogy transfer input: {exc}") from exc

    sig_src, data_src = _extract_object_bundle(parsed.source)
    sig_tgt, data_tgt = _extract_object_bundle(parsed.target)

    classification, sim_score, mapping, align_notes = _compute_alignment(
        sig_src, data_src, sig_tgt, data_tgt
    )

    explanations = list(align_notes)
    evidence: list[EvidenceItem] = [
        EvidenceItem(
            kind="structural_alignment",
            description=f"Classification={classification}, similarity={sim_score}, mapping_size={len(mapping)}",
            symbolic_check=(classification in (CLASS_EXACT_ISOMORPHISM, CLASS_HOMOMORPHISM)),
            data={
                "classification": classification,
                "similarity_score": sim_score,
                "mapping": mapping,
            },
        )
    ]

    claim_status: VerificationStatus | None = None
    overall_status = (
        VerificationStatus.CANDIDATE
        if classification in (CLASS_EXACT_ISOMORPHISM, CLASS_HOMOMORPHISM, CLASS_PARTIAL_CORRESPONDENCE)
        else VerificationStatus.EXPERIMENTAL
    )

    candidates: list[CandidateResult] = []
    fp_align = compute_structural_fingerprint(
        f"{sig_src.wl1_hash}->{sig_tgt.wl1_hash}::{classification}", "analogy"
    )
    candidates.append(
        CandidateResult(
            id=hashlib.sha256(fp_align.encode("utf-8")).hexdigest()[:16],
            title=f"{classification}: {sig_src.domain} <-> {sig_tgt.domain}",
            domain="analogy",
            expression=json.dumps(mapping) if mapping else f"{sig_src.domain} ~ {sig_tgt.domain}",
            canonical_form=f"{classification}({sig_src.domain}, {sig_tgt.domain})",
            score=sim_score,
            verification_status=overall_status,
            holding_conditions=[
                f"Source WL1={sig_src.wl1_hash}",
                f"Target WL1={sig_tgt.wl1_hash}",
            ],
            formalizable_lean=None,
            metadata={
                "classification": classification,
                "mapping": mapping,
                "source_signature": sig_src.to_dict(),
                "target_signature": sig_tgt.to_dict(),
            },
        )
    )

    if parsed.source_claim:
        src_holds, src_expl, _ = _evaluate_claim_in_domain(parsed.source_claim, sig_src, data_src)
        tgt_holds, tgt_expl, tgt_ce = _evaluate_claim_in_domain(parsed.source_claim, sig_tgt, data_tgt)
        has_correspondence = (
            classification in (CLASS_EXACT_ISOMORPHISM, CLASS_HOMOMORPHISM) and bool(mapping)
        )

        if tgt_holds is True:
            if src_holds is True and has_correspondence:
                claim_status = VerificationStatus.CANDIDATE
                overall_status = VerificationStatus.CANDIDATE
                explanations.append(
                    f"Transferred claim '{parsed.source_claim}' independently validated in target ({tgt_expl})."
                )
                evidence.append(
                    EvidenceItem(
                        kind="claim_transfer_validation",
                        description=tgt_expl,
                        symbolic_check=True,
                        data={
                            "source_holds": src_holds,
                            "target_holds": True,
                            "classification": classification,
                            "has_correspondence": True,
                        },
                    )
                )
            else:
                claim_status = VerificationStatus.INCONCLUSIVE
                overall_status = VerificationStatus.INCONCLUSIVE
                blocker = (
                    "the claim is not established in the source"
                    if src_holds is not True
                    else f"no correspondence was established (classification={classification}, mapping_size={len(mapping)})"
                )
                explanations.append(
                    f"Claim '{parsed.source_claim}' holds independently in the target ({tgt_expl}) "
                    f"but cannot be transferred: {blocker}."
                )
                evidence.append(
                    EvidenceItem(
                        kind="claim_transfer_validation",
                        description=f"Target holds but transfer is unjustified: {blocker}",
                        symbolic_check=None,
                        data={
                            "source_holds": src_holds,
                            "target_holds": True,
                            "classification": classification,
                            "has_correspondence": has_correspondence,
                        },
                    )
                )
        elif tgt_holds is False:
            claim_status = VerificationStatus.REFUTED
            overall_status = VerificationStatus.REFUTED
            explanations.append(
                f"Transferred claim '{parsed.source_claim}' REFUTED in target domain ({tgt_expl})."
            )
            evidence.append(
                EvidenceItem(
                    kind="counterexample",
                    description=tgt_expl,
                    symbolic_check=False,
                    counterexample=tgt_ce or {"claim": parsed.source_claim, "target_domain": sig_tgt.domain},
                    data={"source_holds": src_holds, "target_holds": False},
                )
            )
        else:
            claim_status = VerificationStatus.INCONCLUSIVE
            overall_status = VerificationStatus.INCONCLUSIVE
            explanations.append(tgt_expl)
            evidence.append(
                EvidenceItem(
                    kind="claim_transfer_validation",
                    description=tgt_expl,
                    symbolic_check=None,
                    data={"source_holds": src_holds, "target_holds": None},
                )
            )

        if claim_status == VerificationStatus.CANDIDATE:
            claim_holding = [f"Validated in target domain '{sig_tgt.domain}'"]
        elif claim_status == VerificationStatus.REFUTED:
            claim_holding = [f"Refuted in target domain '{sig_tgt.domain}'"]
        else:
            claim_holding = [
                f"Undecided in target domain '{sig_tgt.domain}' "
                f"(source_holds={src_holds}, correspondence={has_correspondence})"
            ]

        candidates.append(
            CandidateResult(
                id=hashlib.sha256(f"{fp_align}::{parsed.source_claim}".encode("utf-8")).hexdigest()[:16],
                title=f"Transferred claim: {parsed.source_claim}",
                domain=sig_tgt.domain,
                expression=parsed.source_claim,
                canonical_form=f"transfer({parsed.source_claim})",
                score=(
                    1.0
                    if claim_status == VerificationStatus.CANDIDATE
                    else 0.5
                    if claim_status == VerificationStatus.INCONCLUSIVE
                    else 0.0
                ),
                verification_status=claim_status,
                holding_conditions=claim_holding,
                metadata={
                    "source_holds": src_holds,
                    "target_holds": tgt_holds,
                    "classification": classification,
                    "has_correspondence": has_correspondence,
                    "proof_strategy": (
                        f"Transport via {classification} bijection"
                        if mapping
                        else f"Direct verification in target ({sig_tgt.domain})"
                    ),
                },
            )
        )

    known_limitations = [
        "Isomorphism search for finite groups is exact up to order 16; "
        "transferred claims are validated in target as CANDIDATE or REFUTED (never VERIFIED without Lean 4)."
    ]
    suggested = [
        SuggestedOperation(
            operator_name="discover_invariants",
            reason="Compare invariant structures of target object directly",
            suggested_parameters={"system_type": "graph" if sig_tgt.domain == "graph" else "matrix"},
        )
    ]

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0
    repro = build_reproducibility_metadata(
        input_data=parsed.model_dump(),
        algorithm="module_d_cross_domain_analogy",
        algorithm_version="1.0.0",
        parameters={"source_domain": sig_src.domain, "target_domain": sig_tgt.domain},
        output_data={"classification": classification, "similarity_score": sim_score},
        verification_status=overall_status,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    return AnalogyTransferResult(
        classification=classification,
        similarity_score=sim_score,
        source_signature=sig_src,
        target_signature=sig_tgt,
        mapping=mapping,
        claim_transfer_status=claim_status,
        candidates=candidates,
        evidence=evidence,
        mathematical_explanations=explanations,
        verification_status=overall_status,
        known_limitations=known_limitations,
        suggested_next_operations=suggested,
        reproducibility=repro,
        wall_ms=wall_ms,
        cpu_ms=cpu_ms,
    )


def run_analogy_transfer(inp: TransferAnalogyInput | dict[str, Any]) -> AnalogyTransferResult:
    """Alias entrypoint for Module D Cross-Domain Analogy Engine."""
    return transfer_analogy(inp)
