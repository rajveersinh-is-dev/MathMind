"""Module C: Invariant Discovery Engine.

Discovers exact and empirical invariants across discrete transition/recurrence
systems (linear nullspace, exact degree-2/3 polynomial monomial nullspace
with a trajectory Vandermonde fallback, modular
congruences), matrices, graphs, and algebraic expressions. Validates candidates
symbolically and numerically, runs bounded counterexample probes, infers
holding conditions, and emits Lean-4-ready statement skeletons tagged strictly
as ``CANDIDATE`` or ``EXPERIMENTAL`` (never ``VERIFIED``).
"""

from __future__ import annotations

import hashlib
import itertools
import math
import random
import re
import time
import uuid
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
    DiscoverInvariantsInput,
    EvidenceItem,
    OperatorOutput,
    ReproducibilityMetadata,
    SuggestedOperation,
)
from mathmind.engines.structure import _compute_variable_symmetries, _parse_scalar_entry
from mathmind.knowledge.similarity import compute_structural_fingerprint

_REC_CALL_RE = re.compile(r"([A-Za-z][A-Za-z0-9_]*)\s*\(\s*([A-Za-z]\w*)\s*([+-]\s*\d+)?\s*\)")


@dataclass
class InvariantDiscoveryResult:
    """Result returned by Module C Invariant Discovery Engine."""

    system_type: str
    candidates: list[CandidateResult]
    evidence: list[EvidenceItem]
    mathematical_explanations: list[str]
    verification_status: VerificationStatus
    known_limitations: list[str]
    suggested_next_operations: list[SuggestedOperation]
    reproducibility: ReproducibilityMetadata
    metadata: dict[str, Any] = field(default_factory=dict)
    wall_ms: float = 0.0
    cpu_ms: float = 0.0

    def to_dict(self) -> dict[str, Any]:
        return {
            "system_type": self.system_type,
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
        operator_name: str = "discover_invariants",
        input_summary: str = "",
        operation_id: str | None = None,
    ) -> OperatorOutput:
        return OperatorOutput(
            operation_id=operation_id or str(uuid.uuid4()),
            operator_name=operator_name,
            input_summary=input_summary or f"{self.system_type} invariant discovery",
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


def _clear_rational_denominators(vec: list[sp.Expr]) -> list[sp.Expr]:
    """Scale a rational vector by LCM of denominators to get clean integer coefficients."""
    rats: list[sp.Rational] = []
    for v in vec:
        try:
            r = sp.Rational(sp.nsimplify(v, rational=True))
            rats.append(r)
        except Exception:
            return vec
    lcm_den = 1
    for r in rats:
        lcm_den = math.lcm(lcm_den, int(r.q))
    scaled = [r * lcm_den for r in rats]
    ints = [int(s) for s in scaled if s.is_Integer]
    if len(ints) == len(scaled) and any(ints):
        g = 0
        for val in ints:
            g = math.gcd(g, abs(val))
        if g > 1:
            scaled = [sp.Integer(val // g) for val in ints]
        # Make leading non-zero coefficient positive
        for val in scaled:
            if val != 0:
                if val < 0:
                    scaled = [-s for s in scaled]
                break
    return list(scaled)


def _recurrence_expr_to_transitions(
    expression: str,
    initial_state: dict[str, Any],
) -> tuple[dict[str, str], dict[str, Any]]:
    """Convert a linear/nonlinear scalar recurrence equation into state-space transitions."""
    lhs, rhs = parse_safe_equation(expression)
    if rhs is None:
        raise UnsupportedNotationError(
            "Recurrence expression must be an equation such as 'a(n+2) = a(n+1) + a(n)'"
        )
    matches = _REC_CALL_RE.findall(expression)
    if not matches:
        raise UnsupportedNotationError(
            "Recurrence expression must contain indexed terms such as a(n+1) and a(n)"
        )
    func_name = matches[0][0]
    idx_name = matches[0][1]
    offsets = sorted(
        {
            int(off.replace(" ", "")) if off else 0
            for fn, iv, off in matches
            if fn == func_name and iv == idx_name
        }
    )
    if len(offsets) < 2:
        raise UnsupportedNotationError("Recurrence must relate at least two time steps")
    min_off, max_off = offsets[0], offsets[-1]
    order = max_off - min_off
    idx_sym = sp.Symbol(idx_name)

    from sympy.core.function import AppliedUndef

    residual = sp.expand(lhs - rhs)
    state_vars = [f"{func_name}_{k}" for k in range(order)]
    atom_subs: dict[sp.Basic, sp.Symbol] = {}
    lead_sym = sp.Symbol(f"__rec_lead_{func_name}")
    found_lead = False
    for atom in residual.atoms(AppliedUndef):
        if str(atom.func) == func_name and len(atom.args) == 1:
            off_val = sp.simplify(atom.args[0] - idx_sym)
            if off_val.is_Integer:
                off_int = int(off_val)
                if off_int == max_off:
                    atom_subs[atom] = lead_sym
                    found_lead = True
                elif min_off <= off_int < max_off:
                    k = off_int - min_off
                    atom_subs[atom] = sp.Symbol(state_vars[k])

    if not found_lead:
        raise UnsupportedNotationError("Could not locate highest shift term in recurrence")

    poly_res = sp.expand(residual.subs(atom_subs))
    solutions = sp.solve(poly_res, lead_sym)
    if not solutions:
        raise UnsupportedNotationError("Could not solve recurrence for highest shift term")
    if len(solutions) > 1:
        branches = "; ".join(f"{lead_sym} = {sol}" for sol in solutions[:4])
        raise UnsupportedNotationError(
            "Recurrence is multi-branch (non-deterministic), so it cannot be represented "
            f"as a single transition map without changing the system: {branches}"
        )
    next_expr = solutions[0]
    branch_check = sp.simplify(poly_res.subs(lead_sym, next_expr))
    if branch_check != 0 and not getattr(branch_check, "equals", lambda x: False)(0):
        raise UnsupportedNotationError(
            "Solved highest-shift branch does not satisfy the recurrence"
        )

    transitions: dict[str, str] = {}
    for k in range(order - 1):
        transitions[state_vars[k]] = state_vars[k + 1]
    transitions[state_vars[order - 1]] = str(next_expr)

    # The state window starts at min_off, so a(min_off + k) feeds state k.
    mapped_init: dict[str, Any] = {}
    missing: list[str] = []
    for k in range(order):
        state_var = state_vars[k]
        idx = min_off + k
        for key in (state_var, f"{func_name}({idx})", str(idx)):
            if key in initial_state:
                mapped_init[state_var] = initial_state[key]
                break
        else:
            missing.append(f"{func_name}({idx})")
    if missing:
        if not mapped_init and not initial_state:
            # Nothing was supplied: keep the initial state symbolic instead of
            # fabricating a numeric default that shifts the trajectory.
            for k in range(order):
                mapped_init[state_vars[k]] = sp.Symbol(state_vars[k])
        elif not mapped_init:
            raise UnsupportedNotationError(
                "Initial conditions do not match the recurrence state window: expected "
                f"{func_name}({min_off}) ... {func_name}({max_off - 1}), got "
                f"{sorted(str(k) for k in initial_state)}"
            )
        else:
            raise UnsupportedNotationError(
                "Initial conditions incomplete for the recurrence state window: missing "
                + ", ".join(missing)
            )
    return transitions, mapped_init


def _monomial_basis(vars_syms: list[sp.Symbol], max_degree: int) -> list[sp.Expr]:
    """Generate all non-constant monomials up to ``max_degree`` with bounded size."""
    basis: list[sp.Expr] = []
    for deg in range(1, max_degree + 1):
        for comb in itertools.combinations_with_replacement(vars_syms, deg):
            mon = sp.Integer(1)
            for s in comb:
                mon *= s
            basis.append(mon)
            if len(basis) >= 64:
                return basis
    return basis


def _exact_polynomial_null_vectors(
    vars_syms: list[sp.Symbol],
    transition_map: dict[sp.Symbol, sp.Expr],
    basis: list[sp.Expr],
) -> tuple[list[list[sp.Expr]], int] | None:
    """Exact polynomial-invariant coefficient vectors over ``basis``.

    Mirror of the Rust ``exact_polynomial_invariant_vectors``: for
    ``Q(x) = sum_i c_i m_i(x)``, the monomial coefficients of
    ``Q(Tx) - Q(x)`` are linear forms in ``c``; solving over the
    rationals yields invariants holding for every state, unlike the
    trajectory (Vandermonde) ansatz. Returns ``None`` (caller falls
    back) for non-polynomial transitions, term/entry budget overflow.
    The returned count is the number of scalar equations solved.
    """
    try:
        transition_polys: list[sp.Poly] = []
        for s in vars_syms:
            transition_polys.append(sp.Poly(transition_map[s], *vars_syms))
        diffs: list[sp.Poly] = []
        for monomial in basis:
            basis_poly = sp.Poly(monomial, *vars_syms)
            if len(basis_poly.terms()) != 1:
                return None
            composed = sp.Poly(1, *vars_syms)
            for position, exponent in enumerate(basis_poly.monoms()[0]):
                for _ in range(int(exponent)):
                    composed = composed * transition_polys[position]
                    if len(composed.terms()) > 4096:
                        return None
            diffs.append(composed - basis_poly)

        monomial_index: dict[tuple[int, ...], int] = {}
        for diff in diffs:
            for monom, _coeff in diff.terms():
                monomial_index.setdefault(tuple(int(e) for e in monom), len(monomial_index))
        equation_count = len(monomial_index)
        if equation_count * max(1, len(basis)) > 200_000:
            return None
        if equation_count == 0:
            vectors = [
                [sp.Integer(1) if j == i else sp.Integer(0) for j in range(len(basis))]
                for i in range(len(basis))
            ]
            return vectors, 0
        matrix_rows: list[list[sp.Expr]] = [
            [sp.Integer(0)] * len(basis) for _ in range(equation_count)
        ]
        for column, diff in enumerate(diffs):
            for monom, coeff in diff.terms():
                row = monomial_index[tuple(int(e) for e in monom)]
                matrix_rows[row][column] = coeff
        vectors = [list(v) for v in sp.Matrix(matrix_rows).nullspace()]
        return vectors, equation_count
    except Exception:
        return None


def _infer_holding_conditions(
    transition_map: dict[sp.Symbol, sp.Expr],
    vars_syms: list[sp.Symbol],
    inv_expr: sp.Expr,
) -> list[str]:
    conditions: list[str] = ["step >= 0"]
    for expr in list(transition_map.values()) + [inv_expr]:
        try:
            _, denom = sp.fraction(sp.together(expr))
            if denom != 1 and any(denom.has(s) for s in vars_syms):
                conditions.append(f"{denom} != 0")
        except Exception:
            pass
    # Deduplicate preserving order
    seen: set[str] = set()
    out: list[str] = []
    for cond in conditions:
        if cond not in seen:
            seen.add(cond)
            out.append(cond)
    return out


def _lean_invariant_skeleton(
    name: str,
    vars_syms: list[sp.Symbol],
    inv_expr: sp.Expr,
    transition_map: dict[sp.Symbol, sp.Expr],
    *,
    modulus: int | None = None,
) -> str:
    params = " ".join(f"({s.name} : Int)" for s in vars_syms)
    next_inv = inv_expr.subs(transition_map, simultaneous=True)
    if modulus is not None:
        return (
            f"theorem {name} {params} : "
            f"({next_inv}) % {modulus} = ({inv_expr}) % {modulus}"
        )
    return f"theorem {name} {params} : ({next_inv}) = ({inv_expr})"


def _simulate_trajectory(
    vars_syms: list[sp.Symbol],
    transition_map: dict[sp.Symbol, sp.Expr],
    start_state: dict[sp.Symbol, sp.Expr],
    steps: int = 12,
) -> list[dict[sp.Symbol, sp.Expr]]:
    traj: list[dict[sp.Symbol, sp.Expr]] = [dict(start_state)]
    curr = dict(start_state)
    for _ in range(steps):
        nxt: dict[sp.Symbol, sp.Expr] = {}
        try:
            for s in vars_syms:
                val = transition_map[s].subs(curr, simultaneous=True)
                if val.has(sp.zoo, sp.oo, -sp.oo, sp.nan):
                    return traj
                if isinstance(val, (sp.Float,)) and abs(float(val)) > 1e12:
                    return traj
                nxt[s] = sp.simplify(val) if not val.is_Integer else val
            traj.append(nxt)
            curr = nxt
        except Exception:
            break
    return traj


def _gf_p_nullspace(matrix_rows: list[list[int]], p: int) -> list[list[int]]:
    """Compute nullspace basis over GF(p) for prime modulus p."""
    if not matrix_rows or not matrix_rows[0]:
        return []
    m = len(matrix_rows)
    n = len(matrix_rows[0])
    A = [[val % p for val in row] for row in matrix_rows]
    pivots: list[int] = []
    r = 0
    for c in range(n):
        if r >= m:
            break
        piv = -1
        for i in range(r, m):
            if A[i][c] % p != 0:
                piv = i
                break
        if piv == -1:
            continue
        A[r], A[piv] = A[piv], A[r]
        inv = pow(A[r][c], -1, p)
        A[r] = [(val * inv) % p for val in A[r]]
        for i in range(m):
            if i != r and A[i][c] != 0:
                factor = A[i][c]
                A[i] = [(A[i][j] - factor * A[r][j]) % p for j in range(n)]
        pivots.append(c)
        r += 1

    pivot_set = set(pivots)
    free_cols = [c for c in range(n) if c not in pivot_set]
    basis: list[list[int]] = []
    for fc in free_cols:
        vec = [0] * n
        vec[fc] = 1
        for row_idx, pc in enumerate(pivots):
            vec[pc] = (-A[row_idx][fc]) % p
        basis.append(vec)
    return basis


def _discover_transition_invariants(
    inp: DiscoverInvariantsInput,
) -> tuple[list[CandidateResult], list[EvidenceItem], list[str], VerificationStatus, dict[str, Any]]:
    transitions_raw = dict(inp.transitions)
    init_raw = dict(inp.initial_state)

    if inp.system_type == "recurrence" and not transitions_raw and inp.expression:
        transitions_raw, init_raw = _recurrence_expr_to_transitions(inp.expression, init_raw)

    if not transitions_raw:
        raise UnsupportedNotationError(
            "Transition/recurrence invariant discovery requires 'transitions' mapping or recurrence 'expression'"
        )

    var_names = list(transitions_raw.keys())
    vars_syms = [sp.Symbol(name) for name in var_names]
    transition_map: dict[sp.Symbol, sp.Expr] = {}
    for name in var_names:
        rhs_expr = parse_safe_expression(transitions_raw[name])
        transition_map[sp.Symbol(name)] = rhs_expr

    # Build primary initial state + deterministic diverse probe initial states
    primary_state: dict[sp.Symbol, sp.Expr] = {}
    for idx, s in enumerate(vars_syms):
        if s.name in init_raw:
            raw_v = init_raw[s.name]
            primary_state[s] = _parse_scalar_entry(raw_v)
        else:
            primary_state[s] = sp.Integer(idx + 1)

    rng = random.Random(20261215)
    probe_states: list[dict[sp.Symbol, sp.Expr]] = [primary_state]
    for trial in range(3):
        probe_states.append(
            {s: sp.Integer(rng.randint(-5, 7) or (trial + 2)) for s in vars_syms}
        )

    trajectories = [_simulate_trajectory(vars_syms, transition_map, st, steps=12) for st in probe_states]
    primary_traj = trajectories[0]

    candidates: list[CandidateResult] = []
    evidence: list[EvidenceItem] = []
    explanations: list[str] = []
    seen_canonical: set[str] = set()

    def _add_candidate(
        title: str,
        inv_expr: sp.Expr,
        inv_str: str,
        status: VerificationStatus,
        score: float,
        holding: list[str],
        lean_stmt: str,
        meta: dict[str, Any],
    ) -> None:
        canon = str(sp.expand(inv_expr)) if status != VerificationStatus.EXPERIMENTAL else inv_str
        if canon in seen_canonical:
            return
        seen_canonical.add(canon)
        fp = compute_structural_fingerprint(inv_str, inp.system_type)
        cid = hashlib.sha256(f"{fp}::{title}".encode("utf-8")).hexdigest()[:16]
        candidates.append(
            CandidateResult(
                id=cid,
                title=title,
                domain=inp.system_type,
                expression=inv_str,
                canonical_form=canon,
                score=score,
                verification_status=status,
                holding_conditions=holding,
                formalizable_lean=lean_stmt,
                metadata={"structural_fingerprint": fp, **meta},
            )
        )

    # 1. Exact Linear Nullspace: c^T (x_{t+1} - x_t) = 0
    deltas = [transition_map[s] - s for s in vars_syms]
    all_polynomial = all(d.is_polynomial(*vars_syms) for d in deltas)
    linear_null_vecs: list[list[sp.Expr]] = []

    if all_polynomial:
        # Exact monomial-coefficient matrix M such that M * c = 0
        monom_index: dict[tuple[int, ...], int] = {}
        polys = [sp.Poly(sp.expand(d), *vars_syms) for d in deltas]
        for p in polys:
            for mon in p.monoms():
                if mon not in monom_index:
                    monom_index[mon] = len(monom_index)
        if monom_index:
            M = sp.zeros(len(monom_index), len(vars_syms))
            for col_j, p in enumerate(polys):
                for mon, coeff in p.terms():
                    M[monom_index[mon], col_j] = coeff
            linear_null_vecs = [list(v) for v in M.nullspace()]
        else:
            # Identity transition f(x) = x -> every coordinate is invariant
            linear_null_vecs = [
                [sp.Integer(1 if i == j else 0) for j in range(len(vars_syms))]
                for i in range(len(vars_syms))
            ]
    else:
        # Trajectory-difference matrix nullspace + symbolic verification
        diff_rows: list[list[sp.Expr]] = []
        for traj in trajectories:
            for t in range(len(traj) - 1):
                diff_rows.append([traj[t + 1][s] - traj[t][s] for s in vars_syms])
        if diff_rows:
            try:
                D = sp.Matrix(diff_rows)
                linear_null_vecs = [list(v) for v in D.nullspace()]
            except Exception:
                linear_null_vecs = []

    for idx, vec in enumerate(linear_null_vecs):
        cleaned = _clear_rational_denominators(vec)
        inv_expr = sp.simplify(sum(c * s for c, s in zip(cleaned, vars_syms)))
        if inv_expr == 0:
            continue
        inv_next = inv_expr.subs(transition_map, simultaneous=True)
        sym_diff = sp.simplify(inv_next - inv_expr)
        is_sym = bool(sym_diff == 0 or getattr(sym_diff, "equals", lambda x: False)(0))
        num_vals = [sp.simplify(inv_expr.subs(st, simultaneous=True)) for st in primary_traj]
        num_ok = len(set(str(v) for v in num_vals)) <= 1
        status = VerificationStatus.CANDIDATE if is_sym else VerificationStatus.EXPERIMENTAL
        holding = _infer_holding_conditions(transition_map, vars_syms, inv_expr)
        _add_candidate(
            title=f"Linear invariant #{idx + 1}",
            inv_expr=inv_expr,
            inv_str=f"{inv_expr} = const",
            status=status,
            score=0.95 if is_sym else 0.65,
            holding=holding,
            lean_stmt=_lean_invariant_skeleton(f"inv_linear_{idx}", vars_syms, inv_expr, transition_map),
            meta={
                "kind": "linear_nullspace",
                "coefficients": [str(c) for c in cleaned],
                "initial_value": str(num_vals[0]) if num_vals else None,
            },
        )
        evidence.append(
            EvidenceItem(
                kind="linear_nullspace",
                description=f"Linear nullspace invariant '{inv_expr}': symbolic_check={is_sym}, trajectory_constant={num_ok}",
                symbolic_check=is_sym,
                numerical_trials=sum(max(0, len(t) - 1) for t in trajectories),
                data={"invariant": str(inv_expr), "initial_value": str(num_vals[0]) if num_vals else None},
            )
        )

    # 2. Degree-2/3 Polynomial Ansatz. Polynomial transitions use the exact
    # monomial-coefficient nullspace (invariants hold for every state);
    # anything else falls back to the trajectory Vandermonde ansatz, whose
    # survivors are only probe-checked.
    max_deg = min(int(inp.max_degree), 3)
    if max_deg >= 2 and len(vars_syms) <= 5:
        basis = _monomial_basis(vars_syms, max_deg)
        exact_result = _exact_polynomial_null_vectors(vars_syms, transition_map, basis)
        poly_null_vecs: list[list[sp.Expr]] = []
        ansatz_trials = 0
        if exact_result is not None:
            poly_null_vecs, ansatz_trials = exact_result
            ansatz_kind = "exact_monomial_nullspace"
        else:
            ansatz_kind = "vandermonde_polynomial_nullspace"
            # Build Vandermonde difference matrix across all trajectories
            v_rows: list[list[float]] = []
            v_sym_rows: list[list[sp.Expr]] = []
            exact_possible = True
            for traj in trajectories:
                for t in range(len(traj) - 1):
                    row_sym = []
                    row_flt = []
                    for mon in basis:
                        try:
                            val_curr = mon.subs(traj[t], simultaneous=True)
                            val_next = mon.subs(traj[t + 1], simultaneous=True)
                            diff_m = val_next - val_curr
                            row_sym.append(diff_m)
                            row_flt.append(float(diff_m.evalf()))
                        except Exception:
                            exact_possible = False
                            break
                    if len(row_flt) == len(basis):
                        v_rows.append(row_flt)
                        if exact_possible and len(v_sym_rows) < len(basis) + 8:
                            v_sym_rows.append(row_sym)
            ansatz_trials = len(v_rows)
            if exact_possible and v_sym_rows:
                try:
                    V_mat = sp.Matrix(v_sym_rows)
                    poly_null_vecs = [list(v) for v in V_mat.nullspace()]
                except Exception:
                    poly_null_vecs = []
            elif v_rows:
                try:
                    arr = np.asarray(v_rows, dtype=float)
                    _, svals, vh = np.linalg.svd(arr, full_matrices=True)
                    tol = 1e-8 * max(arr.shape) * (svals[0] if len(svals) else 1.0)
                    rank = int(np.sum(svals > tol))
                    for row in vh[rank:]:
                        poly_null_vecs.append(
                            [sp.nsimplify(float(x), tolerance=1e-7) for x in row]
                        )
                except Exception:
                    poly_null_vecs = []

        # Keep genuinely nonlinear polynomial invariants (degree >= 2)
        deg2_count = 0
        for vec in poly_null_vecs:
            cleaned = _clear_rational_denominators(vec)
            inv_expr = sp.simplify(sum(c * m for c, m in zip(cleaned, basis)))
            if inv_expr == 0:
                continue
            try:
                if sp.Poly(inv_expr, *vars_syms).total_degree() < 2:
                    continue
            except Exception:
                pass
            inv_next = inv_expr.subs(transition_map, simultaneous=True)
            sym_diff = sp.simplify(inv_next - inv_expr)
            is_sym = bool(sym_diff == 0 or getattr(sym_diff, "equals", lambda x: False)(0))
            if not is_sym:
                # Counterexample probe: verify if trajectory-only or refuted
                counterexample = None
                for st in probe_states[1:]:
                    v0 = inv_expr.subs(st, simultaneous=True)
                    v1 = inv_next.subs(st, simultaneous=True)
                    if sp.simplify(v1 - v0) != 0:
                        counterexample = {
                            **{s.name: str(st[s]) for s in vars_syms},
                            "I_curr": str(v0),
                            "I_next": str(v1),
                        }
                        break
                if counterexample is not None:
                    evidence.append(
                        EvidenceItem(
                            kind="counterexample",
                            description=f"Polynomial ansatz '{inv_expr}' held on primary trajectory but failed counterexample probe",
                            symbolic_check=False,
                            counterexample=counterexample,
                        )
                    )
                    continue

            deg2_count += 1
            status = VerificationStatus.CANDIDATE if is_sym else VerificationStatus.EXPERIMENTAL
            holding = _infer_holding_conditions(transition_map, vars_syms, inv_expr)
            _add_candidate(
                title=f"Polynomial invariant (degree <= {max_deg}) #{deg2_count}",
                inv_expr=inv_expr,
                inv_str=f"{inv_expr} = const",
                status=status,
                score=0.92 if is_sym else 0.6,
                holding=holding,
                lean_stmt=_lean_invariant_skeleton(f"inv_poly_{deg2_count}", vars_syms, inv_expr, transition_map),
                meta={
                    "kind": ansatz_kind,
                    "max_degree": max_deg,
                    "basis_size": len(basis),
                    "ansatz_equations_or_rows": ansatz_trials,
                    "nullity": len(poly_null_vecs),
                },
            )
            evidence.append(
                EvidenceItem(
                    kind=ansatz_kind,
                    description=f"Polynomial ansatz ({ansatz_kind}) degree<={max_deg} invariant '{inv_expr}': symbolic_check={is_sym}",
                    symbolic_check=is_sym,
                    numerical_trials=ansatz_trials,
                )
            )

    # 3. Modular Congruences (expr mod m)
    moduli = [inp.modulus] if inp.modulus is not None else [2, 3, 5]
    int_diff_rows: list[list[int]] = []
    for traj in trajectories:
        for t in range(len(traj) - 1):
            row: list[int] = []
            ok = True
            for s in vars_syms:
                dv = sp.simplify(traj[t + 1][s] - traj[t][s])
                if dv.is_Integer:
                    row.append(int(dv))
                else:
                    ok = False
                    break
            if ok and len(row) == len(vars_syms):
                int_diff_rows.append(row)

    if int_diff_rows:
        for m in moduli:
            basis_vecs: list[list[int]] = []
            if sp.isprime(m):
                basis_vecs = _gf_p_nullspace(int_diff_rows, m)
            else:
                # Composite modulus: search small bounded coefficients in [0, min(m-1, 4)]
                bound = min(m - 1, 4)
                for coeffs in itertools.product(range(bound + 1), repeat=min(len(vars_syms), 4)):
                    if not any(coeffs):
                        continue
                    padded = list(coeffs) + [0] * max(0, len(vars_syms) - len(coeffs))
                    if all(sum(c * r[i] for i, c in enumerate(padded)) % m == 0 for r in int_diff_rows):
                        basis_vecs.append(padded)
                        if len(basis_vecs) >= 3:
                            break

            for b_idx, bvec in enumerate(basis_vecs[:3]):
                inv_expr = sum(sp.Integer(c) * s for c, s in zip(bvec, vars_syms))
                if inv_expr == 0:
                    continue
                inv_next = inv_expr.subs(transition_map, simultaneous=True)
                diff_expr = sp.expand(inv_next - inv_expr)
                sym_mod_ok = False
                if diff_expr.is_polynomial(*vars_syms):
                    try:
                        p_diff = sp.Poly(diff_expr, *vars_syms)
                        sym_mod_ok = all(
                            coeff.is_Integer and int(coeff) % m == 0
                            for coeff in p_diff.coeffs()
                        )
                    except Exception:
                        sym_mod_ok = False
                elif diff_expr.is_Integer:
                    sym_mod_ok = int(diff_expr) % m == 0

                status = VerificationStatus.CANDIDATE if sym_mod_ok else VerificationStatus.EXPERIMENTAL
                _add_candidate(
                    title=f"Modular congruence invariant (mod {m}) #{b_idx + 1}",
                    inv_expr=sp.Mod(inv_expr, m),
                    inv_str=f"({inv_expr}) mod {m} = const",
                    status=status,
                    score=0.88 if sym_mod_ok else 0.58,
                    holding=[f"{s.name} in Z" for s in vars_syms],
                    lean_stmt=_lean_invariant_skeleton(
                        f"inv_mod_{m}_{b_idx}", vars_syms, inv_expr, transition_map, modulus=m
                    ),
                    meta={"kind": "modular_congruence", "modulus": m, "coefficients": bvec},
                )
                evidence.append(
                    EvidenceItem(
                        kind="modular_congruence",
                        description=f"Modular invariant ({inv_expr}) mod {m}: symbolic_divisibility={sym_mod_ok}",
                        symbolic_check=sym_mod_ok,
                        numerical_trials=len(int_diff_rows),
                    )
                )

    if candidates:
        explanations.append(
            f"Discovered {len(candidates)} invariant candidate(s) for {inp.system_type} system over {len(vars_syms)} state variable(s)."
        )
        overall_status = (
            VerificationStatus.CANDIDATE
            if any(c.verification_status == VerificationStatus.CANDIDATE for c in candidates)
            else VerificationStatus.EXPERIMENTAL
        )
    else:
        explanations.append(
            f"No polynomial (degree <= {max_deg}) or modular invariants were found in the system."
        )
        overall_status = VerificationStatus.INCONCLUSIVE

    return (
        candidates,
        evidence,
        explanations,
        overall_status,
        {
            "state_variables": var_names,
            "trajectory_steps_sampled": sum(max(0, len(t) - 1) for t in trajectories),
        },
    )


def _discover_matrix_invariants(
    inp: DiscoverInvariantsInput,
) -> tuple[list[CandidateResult], list[EvidenceItem], list[str], VerificationStatus, dict[str, Any]]:
    if not inp.matrix or not isinstance(inp.matrix, list):
        raise UnsupportedNotationError("Matrix invariant discovery requires non-empty 2D 'matrix'")
    rows = [[_parse_scalar_entry(c) for c in r] for r in inp.matrix]
    mat = sp.Matrix(rows)
    n, m = mat.rows, mat.cols
    candidates: list[CandidateResult] = []
    evidence: list[EvidenceItem] = []
    explanations: list[str] = []

    def _emit_mat(title: str, expr_str: str, score: float, meta: dict[str, Any], lean_stmt: str | None = None) -> None:
        fp = compute_structural_fingerprint(expr_str, "matrix")
        cid = hashlib.sha256(f"{fp}::{title}".encode("utf-8")).hexdigest()[:16]
        candidates.append(
            CandidateResult(
                id=cid,
                title=title,
                domain="matrix",
                expression=expr_str,
                canonical_form=expr_str,
                score=score,
                verification_status=VerificationStatus.CANDIDATE,
                holding_conditions=["Invariant under similarity transforms P^-1 A P"] if "similarity" in meta.get("group", "") else [],
                formalizable_lean=lean_stmt,
                metadata={"structural_fingerprint": fp, **meta},
            )
        )

    frob_sq = sp.simplify(sum(mat[i, j] ** 2 for i in range(n) for j in range(m)))
    _emit_mat(
        "Frobenius norm squared",
        f"||A||_F^2 = {frob_sq}",
        0.9,
        {"group": "orthogonal", "value": str(frob_sq)},
    )
    rank_val = int(mat.rank())
    _emit_mat(
        "Matrix rank",
        f"rank(A) = {rank_val}",
        0.92,
        {"group": "equivalence_GL", "value": rank_val},
    )

    if n == m:
        tr = sp.simplify(mat.trace())
        _emit_mat(
            "Matrix trace",
            f"tr(A) = {tr}",
            0.96,
            {"group": "similarity", "value": str(tr)},
            lean_stmt="theorem mat_trace_similarity_inv (A P : Matrix) : trace (P⁻¹ * A * P) = trace A",
        )
        if n <= 6:
            det_val = sp.simplify(mat.det())
            _emit_mat(
                "Matrix determinant",
                f"det(A) = {det_val}",
                0.96,
                {"group": "similarity", "value": str(det_val)},
                lean_stmt="theorem mat_det_similarity_inv (A P : Matrix) : det (P⁻¹ * A * P) = det A",
            )
            lam = sp.Symbol("lambda")
            cpoly = mat.charpoly(lam)
            coeffs = [str(c) for c in cpoly.all_coeffs()]
            _emit_mat(
                "Characteristic polynomial",
                f"charpoly(A) = {cpoly.as_expr()}",
                0.95,
                {"group": "similarity", "coefficients": coeffs},
            )
        if not mat.free_symbols:
            try:
                arr = np.array([[float(mat[i, j].evalf()) for j in range(m)] for i in range(n)], dtype=float)
                eigs = np.linalg.eigvals(arr)
                eig_strs = [f"{ev.real:.6g}" if abs(ev.imag) < 1e-9 else f"{ev.real:.6g}{ev.imag:+.6g}j" for ev in sorted(eigs, key=lambda z: (round(z.real, 8), round(z.imag, 8)))]
                _emit_mat(
                    "Eigenvalue spectrum",
                    f"spec(A) = {eig_strs}",
                    0.9,
                    {"group": "similarity", "eigenvalues": eig_strs},
                )
            except Exception:
                pass

    evidence.append(
        EvidenceItem(
            kind="matrix_invariants",
            description=f"Computed {len(candidates)} exact/spectral invariants for {n}x{m} matrix",
            symbolic_check=True,
        )
    )
    explanations.append(f"Extracted {len(candidates)} matrix invariants for {n}x{m} matrix.")
    return candidates, evidence, explanations, VerificationStatus.CANDIDATE, {"shape": [n, m]}


def _discover_graph_invariants(
    inp: DiscoverInvariantsInput,
) -> tuple[list[CandidateResult], list[EvidenceItem], list[str], VerificationStatus, dict[str, Any]]:
    if inp.edges is None:
        raise UnsupportedNotationError("Graph invariant discovery requires 'edges' list")
    g = nx.Graph()
    if "nodes" in inp.initial_state and isinstance(inp.initial_state["nodes"], list):
        g.add_nodes_from(inp.initial_state["nodes"])
    g.add_edges_from(inp.edges)

    n = g.number_of_nodes()
    m = g.number_of_edges()
    deg_seq = sorted(d for _, d in g.degree())
    deg_sum = sum(deg_seq)
    components = nx.number_connected_components(g) if n > 0 else 0
    cyclomatic = m - n + components
    bipartite = nx.is_bipartite(g)

    candidates: list[CandidateResult] = []
    specs: list[tuple[str, str, float, dict[str, Any], str | None]] = [
        ("Vertex and edge counts", f"|V| = {n}, |E| = {m}", 0.95, {"V": n, "E": m}, None),
        (
            "Handshaking degree-sum parity",
            f"sum(deg) = {deg_sum} = 2*|E| (mod 2 == 0)",
            0.96,
            {"degree_sum": deg_sum, "parity": deg_sum % 2},
            "theorem graph_handshaking_parity : (sum_degrees % 2) = 0",
        ),
        ("Connected components", f"c(G) = {components}", 0.94, {"components": components}, None),
        ("Cyclomatic number", f"mu(G) = |E| - |V| + c(G) = {cyclomatic}", 0.92, {"cyclomatic": cyclomatic}, None),
        ("Bipartiteness", f"is_bipartite = {bipartite}", 0.92, {"is_bipartite": bipartite}, None),
        ("Degree sequence", f"deg_seq = {deg_seq}", 0.9, {"degree_sequence": deg_seq}, None),
    ]

    alg_conn: float | None = None
    if n >= 2:
        lap = nx.laplacian_matrix(g).toarray().astype(float)
        evals = sorted(float(x) for x in np.linalg.eigvalsh(lap))
        alg_conn = round(max(0.0, evals[1]), 6)
        specs.append(
            (
                "Algebraic connectivity (Fiedler value)",
                f"lambda_2(L) = {alg_conn}",
                0.88,
                {"algebraic_connectivity": alg_conn, "laplacian_spectrum": [round(x, 6) for x in evals]},
                None,
            )
        )

    for title, expr_str, score, meta, lean_stmt in specs:
        fp = compute_structural_fingerprint(expr_str, "graph")
        cid = hashlib.sha256(f"{fp}::{title}".encode("utf-8")).hexdigest()[:16]
        candidates.append(
            CandidateResult(
                id=cid,
                title=title,
                domain="graph",
                expression=expr_str,
                canonical_form=expr_str,
                score=score,
                verification_status=VerificationStatus.CANDIDATE,
                holding_conditions=["Invariant under graph isomorphism"],
                formalizable_lean=lean_stmt,
                metadata={"structural_fingerprint": fp, **meta},
            )
        )

    evidence = [
        EvidenceItem(
            kind="graph_invariants",
            description=f"Computed {len(candidates)} graph isomorphism invariants for |V|={n}, |E|={m}",
            symbolic_check=True,
            data={"V": n, "E": m, "components": components, "bipartite": bipartite, "algebraic_connectivity": alg_conn},
        )
    ]
    explanations = [f"Extracted {len(candidates)} topological and spectral graph invariants."]
    return candidates, evidence, explanations, VerificationStatus.CANDIDATE, {"num_nodes": n, "num_edges": m}


def _discover_algebraic_invariants(
    inp: DiscoverInvariantsInput,
) -> tuple[list[CandidateResult], list[EvidenceItem], list[str], VerificationStatus, dict[str, Any]]:
    if not inp.expression:
        raise UnsupportedNotationError("Algebraic invariant discovery requires 'expression'")
    lhs, rhs = parse_safe_equation(inp.expression)
    expr = sp.simplify(lhs - rhs) if rhs is not None else lhs
    syms = sorted((s for s in expr.free_symbols if isinstance(s, sp.Symbol)), key=lambda s: s.name)

    candidates: list[CandidateResult] = []
    evidence: list[EvidenceItem] = []
    explanations: list[str] = []

    sym_gens = _compute_variable_symmetries(expr)
    if sym_gens:
        for idx, gen in enumerate(sym_gens):
            expr_str = f"Invariant under permutation {gen}"
            fp = compute_structural_fingerprint(f"{expr}::{gen}", "algebraic")
            cid = hashlib.sha256(fp.encode("utf-8")).hexdigest()[:16]
            candidates.append(
                CandidateResult(
                    id=cid,
                    title=f"Permutation symmetry #{idx + 1}",
                    domain="algebraic",
                    expression=expr_str,
                    canonical_form=str(expr),
                    score=0.92,
                    verification_status=VerificationStatus.CANDIDATE,
                    holding_conditions=[],
                    formalizable_lean=None,
                    metadata={"permutation": gen, "structural_fingerprint": fp},
                )
            )

    # Check scaling homogeneity f(t * x) = t^d * f(x)
    if syms:
        t = sp.Symbol("_t_scale", positive=True)
        scaled = expr.subs({s: t * s for s in syms}, simultaneous=True)
        try:
            ratio = sp.simplify(scaled / expr) if expr != 0 else sp.Integer(0)
            if ratio.is_Pow and ratio.base == t and ratio.exp.is_number:
                deg = ratio.exp
                expr_str = f"Homogeneous of degree {deg}: f(t*x) = t^({deg}) * f(x)"
                fp = compute_structural_fingerprint(expr_str, "algebraic")
                candidates.append(
                    CandidateResult(
                        id=hashlib.sha256(fp.encode("utf-8")).hexdigest()[:16],
                        title="Scaling homogeneity invariant",
                        domain="algebraic",
                        expression=expr_str,
                        canonical_form=str(expr),
                        score=0.9,
                        verification_status=VerificationStatus.CANDIDATE,
                        holding_conditions=["t > 0"],
                        metadata={"homogeneity_degree": str(deg), "structural_fingerprint": fp},
                    )
                )
        except Exception:
            pass

    # Check zero directional derivative (translation invariance along vector v)
    if len(syms) >= 2:
        grads = [sp.simplify(sp.diff(expr, s)) for s in syms]
        for i in range(len(syms)):
            for j in range(i + 1, len(syms)):
                if sp.simplify(grads[i] + grads[j]) == 0:
                    expr_str = f"Shift invariant along {syms[i].name} -> {syms[i].name} + c, {syms[j].name} -> {syms[j].name} + c"
                    fp = compute_structural_fingerprint(expr_str, "algebraic")
                    candidates.append(
                        CandidateResult(
                            id=hashlib.sha256(fp.encode("utf-8")).hexdigest()[:16],
                            title=f"Translation invariance ({syms[i].name}, {syms[j].name})",
                            domain="algebraic",
                            expression=expr_str,
                            canonical_form=str(expr),
                            score=0.9,
                            verification_status=VerificationStatus.CANDIDATE,
                            metadata={"variables": [syms[i].name, syms[j].name], "structural_fingerprint": fp},
                        )
                    )

    evidence.append(
        EvidenceItem(
            kind="algebraic_invariants",
            description=f"Checked permutation, scaling, and translation invariances; found {len(candidates)} invariant(s).",
            symbolic_check=True,
        )
    )
    status = VerificationStatus.CANDIDATE if candidates else VerificationStatus.INCONCLUSIVE
    explanations.append(f"Found {len(candidates)} algebraic invariance property/properties.")
    return candidates, evidence, explanations, status, {"variables": [s.name for s in syms]}


def discover_invariants(
    inp: DiscoverInvariantsInput | dict[str, Any],
) -> InvariantDiscoveryResult:
    """Discover mathematical invariants across supported system types (Module C)."""
    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    try:
        parsed = (
            inp
            if isinstance(inp, DiscoverInvariantsInput)
            else DiscoverInvariantsInput.model_validate(inp)
        )
    except MathMindError:
        raise
    except Exception as exc:
        raise UnsupportedNotationError(f"Invalid invariant discovery input: {exc}") from exc

    if parsed.system_type in ("transition", "recurrence"):
        cands, ev, expl, status, meta = _discover_transition_invariants(parsed)
    elif parsed.system_type == "matrix":
        cands, ev, expl, status, meta = _discover_matrix_invariants(parsed)
    elif parsed.system_type == "graph":
        cands, ev, expl, status, meta = _discover_graph_invariants(parsed)
    else:
        cands, ev, expl, status, meta = _discover_algebraic_invariants(parsed)

    cands.sort(key=lambda c: (-c.score, c.title))
    known_limitations = [
        "Symbolic invariants are tagged CANDIDATE (requiring Lean 4 kernel verification for VERIFIED); "
        "trajectory-only or numerical invariants are tagged EXPERIMENTAL."
    ]
    suggested: list[SuggestedOperation] = []
    if cands:
        suggested.append(
            SuggestedOperation(
                operator_name="attack_conjecture",
                reason="Stress-test discovered invariant with bounded counterexample search",
                suggested_parameters={"conjecture": cands[0].expression},
            )
        )

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0
    repro = build_reproducibility_metadata(
        input_data=parsed.model_dump(),
        algorithm="module_c_invariant_discovery",
        algorithm_version="1.0.0",
        parameters={"system_type": parsed.system_type, "max_degree": parsed.max_degree, "modulus": parsed.modulus},
        random_seed=20261215,
        output_data={"candidate_count": len(cands)},
        verification_status=status,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    return InvariantDiscoveryResult(
        system_type=parsed.system_type,
        candidates=cands,
        evidence=ev,
        mathematical_explanations=expl,
        verification_status=status,
        known_limitations=known_limitations,
        suggested_next_operations=suggested,
        reproducibility=repro,
        metadata=meta,
        wall_ms=wall_ms,
        cpu_ms=cpu_ms,
    )


def run_invariant_discovery(
    inp: DiscoverInvariantsInput | dict[str, Any],
) -> InvariantDiscoveryResult:
    """Alias entrypoint for Module C Invariant Discovery."""
    return discover_invariants(inp)
