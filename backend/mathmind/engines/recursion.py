"""Module E: Recursive Structure Discovery Engine.

Discovers linear recurrences with constant coefficients (exact rational Hankel matrix
rank + RREF and Berlekamp-Massey over QQ), finite-difference polynomial closed forms,
rational generating functions P(x)/Q(x), SymPy rsolve closed forms, fixed-point
equations x = f(x), matrix block-diagonal/Kronecker self-similarity, and enforces
well-founded base-case verification to detect circular decompositions.
"""

from __future__ import annotations

import math
from collections import deque
from typing import Any

import sympy as sp
from pydantic import Field
from sympy.core.function import AppliedUndef

from mathmind.core.cancellation import CancellationToken
from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import UnsupportedNotationError
from mathmind.core.sandbox import parse_safe_equation, parse_safe_expression
from mathmind.core.schemas import CandidateResult, EvidenceItem, FrozenModel


class LinearRecurrenceResult(FrozenModel):
    """Detected constant-coefficient linear recurrence a_n = sum_{j=1}^k c_j a_{n-j}."""

    order: int
    coefficients: list[str]
    characteristic_polynomial: str
    hankel_rank: int
    recurrence_equation: str
    generating_function: str | None = None
    generating_function_numerator: str | None = None
    generating_function_denominator: str | None = None
    closed_form: str | None = None
    base_cases: list[str] = Field(default_factory=list)
    verified_terms: int = 0
    total_terms: int = 0


class FiniteDifferenceResult(FrozenModel):
    """Finite-difference table and polynomial closed form if constant layer exists."""

    degree: int | None = None
    difference_table: list[list[str]] = Field(default_factory=list)
    polynomial_closed_form: str | None = None
    verified_terms: int = 0


class FixedPointResult(FrozenModel):
    """Fixed-point decomposition x = f(x) and local contraction diagnostics."""

    variable: str
    rhs_expression: str
    equation: str
    fixed_points: list[str] = Field(default_factory=list)
    derivative_expression: str | None = None
    contractive_at_fixed_points: list[bool | None] = Field(default_factory=list)


class MatrixSelfSimilarityResult(FrozenModel):
    """Block-diagonal / permutation-reducible and Kronecker self-similarity analysis."""

    rows: int
    cols: int
    is_square: bool
    connected_components: list[list[int]] = Field(default_factory=list)
    is_block_diagonal_reducible: bool = False
    is_strictly_block_diagonal: bool = False
    kronecker_factorization: dict[str, Any] | None = None
    identical_diagonal_blocks: bool = False
    companion_structure: bool = False


class RecursionAnalysisResult(FrozenModel):
    """Complete structured output from Module E (Recursive Structure Discovery)."""

    verification_status: VerificationStatus
    circular_detected: bool = False
    well_founded: bool = True
    base_cases_verified: bool = False
    linear_recurrence: LinearRecurrenceResult | None = None
    finite_differences: FiniteDifferenceResult | None = None
    fixed_point: FixedPointResult | None = None
    matrix_structure: MatrixSelfSimilarityResult | None = None
    candidates: list[CandidateResult] = Field(default_factory=list)
    evidence: list[EvidenceItem] = Field(default_factory=list)
    explanations: list[str] = Field(default_factory=list)
    limitations: list[str] = Field(default_factory=list)
    iterations: int = 0


def _to_exact_rational(value: int | float | str | sp.Basic) -> sp.Rational | None:
    """Convert a numeric/string term into an exact SymPy Rational when possible."""
    if isinstance(value, bool):
        return None
    if isinstance(value, sp.Rational):
        return value
    if isinstance(value, int):
        return sp.Rational(value)
    if isinstance(value, float):
        if not math.isfinite(value):
            return None
        # Rational(str(value)) preserves exact decimal representation (e.g., 0.25 -> 1/4)
        return sp.Rational(str(value))
    if isinstance(value, str):
        text = value.strip()
        if not text:
            return None
        try:
            expr = parse_safe_expression(text)
            simplified = sp.nsimplify(expr, rational=True)
            if isinstance(simplified, sp.Rational):
                return simplified
            if simplified.is_Rational:
                return sp.Rational(simplified)
        except Exception:
            return None
    if isinstance(value, sp.Basic):
        simplified = sp.nsimplify(value, rational=True)
        if simplified.is_Rational:
            return sp.Rational(simplified)
    return None


def _berlekamp_massey_qq(seq: list[sp.Rational]) -> list[sp.Rational]:
    """Compute minimal linear recurrence coefficients over QQ via Berlekamp-Massey.

    Returns ``[c_1, c_2, ..., c_L]`` such that ``seq[n] = sum_{j=1}^L c_j * seq[n - j]``
    for all ``n >= L`` covered by the sequence.
    """
    n_len = len(seq)
    if n_len == 0:
        return []

    c: list[sp.Rational] = [sp.Rational(1)]
    b: list[sp.Rational] = [sp.Rational(1)]
    L = 0
    m = 1
    bb = sp.Rational(1)

    for n in range(n_len):
        d = seq[n]
        for i in range(1, L + 1):
            d += c[i] * seq[n - i]
        if d == 0:
            m += 1
        else:
            t = list(c)
            factor = d / bb
            needed_len = max(len(c), len(b) + m)
            if len(c) < needed_len:
                c.extend([sp.Rational(0)] * (needed_len - len(c)))
            for i, bi in enumerate(b):
                c[i + m] -= factor * bi
            if 2 * L <= n:
                L = n + 1 - L
                b = t
                bb = d
                m = 1
            else:
                m += 1

    # C(z) = 1 + c[1] z + ... + c[L] z^L => a_n = -sum_{j=1}^L c[j] a_{n-j}
    return [-c[j] if j < len(c) else sp.Rational(0) for j in range(1, L + 1)]


def _hankel_matrix_qq(seq: list[sp.Rational], rows: int, cols: int) -> sp.Matrix:
    """Construct exact rational Hankel matrix H_{i,j} = seq[i + j]."""
    data = [[seq[i + j] for j in range(cols)] for i in range(rows)]
    return sp.Matrix(data)


def _solve_recurrence_rref_qq(
    seq: list[sp.Rational], order: int
) -> tuple[list[sp.Rational] | None, int]:
    """Solve H * c = b using exact rational SymPy RREF and compute Hankel rank."""
    rows = len(seq) - order
    if rows <= 0 or order <= 0:
        return None, 0
    # Matrix A_{i, j} = seq[i + order - 1 - j], b_i = seq[i + order]
    A = sp.Matrix(
        [[seq[i + order - 1 - j] for j in range(order)] for i in range(rows)]
    )
    b = sp.Matrix([seq[i + order] for i in range(rows)])
    hankel_rank = int(A.rank())

    aug = A.row_join(b)
    rref_mat, pivots = aug.rref()
    # Check consistency: pivot in last column means inconsistent
    if order in pivots:
        return None, hankel_rank

    coeffs = [sp.Rational(0) for _ in range(order)]
    for r_idx, p_col in enumerate(pivots):
        if p_col < order:
            coeffs[p_col] = sp.Rational(rref_mat[r_idx, order])

    # Verify against all remaining terms
    for idx in range(order, len(seq)):
        pred = sum(coeffs[j] * seq[idx - 1 - j] for j in range(order))
        if pred != seq[idx]:
            return None, hankel_rank
    return coeffs, hankel_rank


def _build_generating_function(
    seq: list[sp.Rational], coeffs: list[sp.Rational]
) -> tuple[sp.Expr, sp.Expr, sp.Expr]:
    """Build reduced rational generating function P(x)/Q(x) for linear recurrence."""
    x = sp.Symbol("x")
    k = len(coeffs)
    if k == 0:
        return sp.Rational(0), sp.Rational(0), sp.Rational(1)

    q_poly = sp.Integer(1) - sum(coeffs[j] * x ** (j + 1) for j in range(k))
    p_terms = []
    for m in range(k):
        c_m = seq[m] - sum(coeffs[j] * seq[m - 1 - j] for j in range(min(m, k)))
        if c_m != 0:
            p_terms.append(c_m * x**m)
    p_poly = sp.expand(sum(p_terms, sp.Integer(0)))
    gf = sp.cancel(p_poly / q_poly)
    num, den = sp.fraction(gf)
    return gf, sp.expand(num), sp.expand(den)


def _verify_generating_function(
    gf: sp.Expr, seq: list[sp.Rational]
) -> bool:
    """Verify Taylor expansion of P(x)/Q(x) around x=0 matches all sequence terms."""
    x = sp.Symbol("x")
    try:
        series_poly = sp.series(gf, x, 0, len(seq)).removeO()
        expanded = sp.Poly(sp.expand(series_poly), x)
        for idx, val in enumerate(seq):
            if sp.Rational(expanded.coeff_monomial(x**idx)) != val:
                return False
        return True
    except Exception:
        return False


def _solve_closed_form_rsolve(
    seq: list[sp.Rational], coeffs: list[sp.Rational]
) -> sp.Expr | None:
    """Attempt exact closed-form solution via sympy.rsolve and verify on all terms."""
    k = len(coeffs)
    if k == 0:
        return sp.Rational(0)
    if k > 4 or len(seq) < k:
        return None
    n = sp.Symbol("n", integer=True, nonnegative=True)
    f = sp.Function("f")
    rec_expr = f(n) - sum(coeffs[j] * f(n - (j + 1)) for j in range(k))
    init_conds = {f(i): seq[i] for i in range(k)}
    try:
        sol = sp.rsolve(rec_expr, f(n), init_conds)
    except Exception:
        return None
    if sol is None:
        return None
    try:
        sol_simplified = sp.simplify(sol)
        for idx, expected in enumerate(seq):
            val = sp.simplify(sol_simplified.subs(n, idx))
            if val != expected:
                return None
        return sol_simplified
    except Exception:
        return None


def detect_linear_recurrence(
    sequence: list[int | float | str | sp.Basic],
    *,
    max_order: int = 6,
    cancellation_token: CancellationToken | None = None,
) -> LinearRecurrenceResult | None:
    """Detect minimal constant-coefficient linear recurrence via Hankel/RREF + Berlekamp-Massey."""
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    if len(sequence) < 2:
        return None

    rationals: list[sp.Rational] = []
    for item in sequence:
        r = _to_exact_rational(item)
        if r is None:
            return None
        rationals.append(r)

    n_len = len(rationals)
    # All-zero sequence is a trivial order-1 (or order-0) recurrence
    if all(v == 0 for v in rationals):
        return LinearRecurrenceResult(
            order=1,
            coefficients=["0"],
            characteristic_polynomial="t",
            hankel_rank=0,
            recurrence_equation="a(n) = 0",
            generating_function="0",
            generating_function_numerator="0",
            generating_function_denominator="1",
            closed_form="0",
            base_cases=["a(0) = 0"],
            verified_terms=n_len,
            total_terms=n_len,
        )

    # First run Berlekamp-Massey over QQ
    bm_coeffs = _berlekamp_massey_qq(rationals)

    # Also search minimal order k via exact RREF on Hankel system
    upper_order = min(max_order, max(1, n_len - 1))
    chosen_coeffs: list[sp.Rational] | None = None
    chosen_rank = 0

    for order in range(1, upper_order + 1):
        if cancellation_token is not None:
            cancellation_token.raise_if_cancelled()
        # Require at least one overdetermined verification equation when sequence length allows,
        # or 2*order <= n_len for uniqueness. For order=1, n_len >= 2 gives 1 equation;
        # require n_len >= order + 1, and prefer n_len >= 2 * order when possible.
        if n_len - order < 1:
            continue
        if n_len < 2 * order and n_len >= 3:
            # Avoid overfitting short sequences with high-order recurrences unless BM agrees
            if len(bm_coeffs) != order:
                continue
        coeffs, h_rank = _solve_recurrence_rref_qq(rationals, order)
        if coeffs is not None:
            chosen_coeffs = coeffs
            chosen_rank = h_rank
            break

    # Cross-check with Berlekamp-Massey if RREF didn't find one within strict threshold
    if chosen_coeffs is None and bm_coeffs and len(bm_coeffs) <= max_order:
        k_bm = len(bm_coeffs)
        # Only accept if at least k_bm terms remain after initial k_bm, or at least 2 verification equations
        if n_len >= max(2 * k_bm, k_bm + 1):
            all_ok = all(
                sum(bm_coeffs[j] * rationals[idx - 1 - j] for j in range(k_bm))
                == rationals[idx]
                for idx in range(k_bm, n_len)
            )
            if all_ok:
                chosen_coeffs = bm_coeffs
                h_mat = _hankel_matrix_qq(
                    rationals, max(1, n_len - k_bm), min(k_bm, max(1, n_len - k_bm))
                )
                chosen_rank = int(h_mat.rank())

    if chosen_coeffs is None:
        return None

    k = len(chosen_coeffs)
    t = sp.Symbol("t")
    char_poly = sp.expand(
        t**k - sum(chosen_coeffs[j] * t ** (k - 1 - j) for j in range(k))
    )

    gf, gf_num, gf_den = _build_generating_function(rationals, chosen_coeffs)
    gf_ok = _verify_generating_function(gf, rationals)
    closed_form_expr = _solve_closed_form_rsolve(rationals, chosen_coeffs)

    rhs_terms = []
    for j, coeff in enumerate(chosen_coeffs, start=1):
        if coeff == 0:
            continue
        if coeff == 1:
            rhs_terms.append(f"a(n - {j})")
        elif coeff == -1:
            rhs_terms.append(f"-a(n - {j})")
        else:
            rhs_terms.append(f"({coeff})*a(n - {j})")
    rec_eq = f"a(n) = {' + '.join(rhs_terms).replace('+ -', '- ') if rhs_terms else '0'}"

    return LinearRecurrenceResult(
        order=k,
        coefficients=[str(c) for c in chosen_coeffs],
        characteristic_polynomial=str(char_poly),
        hankel_rank=chosen_rank,
        recurrence_equation=rec_eq,
        generating_function=str(gf) if gf_ok else None,
        generating_function_numerator=str(gf_num) if gf_ok else None,
        generating_function_denominator=str(gf_den) if gf_ok else None,
        closed_form=str(closed_form_expr) if closed_form_expr is not None else None,
        base_cases=[f"a({i}) = {rationals[i]}" for i in range(k)],
        verified_terms=n_len,
        total_terms=n_len,
    )


def compute_finite_differences(
    sequence: list[int | float | str | sp.Basic],
    *,
    max_order: int = 6,
) -> FiniteDifferenceResult | None:
    """Compute forward finite-difference table and detect polynomial closed form."""
    if len(sequence) < 2:
        return None

    rationals: list[sp.Rational] = []
    for item in sequence:
        r = _to_exact_rational(item)
        if r is None:
            return None
        rationals.append(r)

    table: list[list[sp.Rational]] = [rationals]
    max_levels = min(max_order + 1, len(rationals) - 1)
    detected_degree: int | None = None

    for level in range(1, max_levels + 1):
        prev = table[-1]
        diffs = [prev[i + 1] - prev[i] for i in range(len(prev) - 1)]
        table.append(diffs)
        # Constant non-zero previous row => next row is all zeros
        if len(diffs) >= 1 and all(d == 0 for d in diffs) and detected_degree is None:
            # Ensure we have at least 2 terms in the constant layer (n >= degree + 2)
            if len(prev) >= 2:
                detected_degree = level - 1
                break

    poly_str: str | None = None
    verified_terms = 0
    if detected_degree is not None:
        n = sp.Symbol("n", integer=True, nonnegative=True)
        poly_expr = sp.Integer(0)
        for j in range(detected_degree + 1):
            delta_0 = table[j][0]
            if delta_0 != 0:
                poly_expr += delta_0 * sp.binomial(n, j)
        poly_expr = sp.expand(poly_expr)
        ok = all(
            sp.Rational(poly_expr.subs(n, idx)) == val
            for idx, val in enumerate(rationals)
        )
        if ok:
            poly_str = str(poly_expr)
            verified_terms = len(rationals)

    return FiniteDifferenceResult(
        degree=detected_degree,
        difference_table=[[str(v) for v in row] for row in table],
        polynomial_closed_form=poly_str,
        verified_terms=verified_terms,
    )


def _split_top_level_clauses(text: str) -> list[str]:
    """Split comma-separated clauses only when not inside parentheses/brackets."""
    clauses: list[str] = []
    depth = 0
    start = 0
    for idx, ch in enumerate(text):
        if ch in ("(", "["):
            depth += 1
        elif ch in (")", "]"):
            depth -= 1
        elif ch == "," and depth == 0:
            part = text[start:idx].strip()
            if part:
                clauses.append(part)
            start = idx + 1
    tail = text[start:].strip()
    if tail:
        clauses.append(tail)
    return clauses


def _prove_index_decrease(arg_sym: sp.Expr, call_arg: sp.Expr) -> int | None:
    """Return the number of base cases needed if ``call_arg`` provably decreases.

    The recursion index is assumed to range over nonnegative integers. Recognised
    decreasing forms are ``n % k`` for integer ``k > 1`` (all residues ``0..k-1``
    must be grounded) and ``floor(n / k)`` / ``n // k`` for rational ``k > 1``.

    A bare ``floor(...)`` containing the index is deliberately *not* accepted:
    ``floor(n/2)`` decreases, but ``floor(n/2) + n`` grows, so treating any
    floor argument as decreasing would make an ungrounded recursion look
    well-founded.
    """
    if not isinstance(call_arg, sp.Expr) or call_arg == arg_sym:
        return None

    if isinstance(call_arg, sp.Mod) and call_arg.args[0] == arg_sym:
        q = call_arg.args[1]
        if q.is_Integer and int(q) > 1:
            return int(q)
        return None

    if not isinstance(call_arg, sp.floor):
        return None

    inner = call_arg.args[0]
    try:
        coeff = sp.simplify(inner / arg_sym)
    except Exception:
        return None
    if coeff.is_Rational and 0 < coeff < 1:
        return 1
    return None


def _inspect_recursive_equation(
    clauses: list[str],
    sequence: list[int | float | str],
) -> tuple[
    bool,  # circular_detected
    bool,  # well_founded
    bool,  # base_cases_verified
    FixedPointResult | None,
    list[CandidateResult],
    list[EvidenceItem],
    list[str],
    list[str],
]:
    """Analyze recursive equations, fixed-point equations, and base-case well-foundedness."""
    circular_detected = False
    well_founded = True
    base_cases_verified = False
    fixed_point: FixedPointResult | None = None
    candidates: list[CandidateResult] = []
    evidence: list[EvidenceItem] = []
    explanations: list[str] = []
    limitations: list[str] = []

    main_clause = clauses[0]
    base_clauses = clauses[1:]

    lhs_expr, rhs_expr = parse_safe_equation(main_clause)

    # Parse any explicit base cases like a(0) = 1, a(1) = 1
    explicit_bases: dict[tuple[str, int], sp.Expr] = {}
    for bc in base_clauses:
        b_lhs, b_rhs = parse_safe_equation(bc)
        if b_rhs is None:
            continue
        if isinstance(b_lhs, AppliedUndef) and len(b_lhs.args) == 1:
            arg_val = b_lhs.args[0]
            if arg_val.is_Integer:
                explicit_bases[(b_lhs.func.__name__, int(arg_val))] = b_rhs

    # Case 1: Single equation with no '=' -> analyze expression for fixed-point or self-reference
    if rhs_expr is None:
        free_syms = sorted(lhs_expr.free_symbols, key=lambda s: s.name)
        if len(free_syms) == 1:
            var = free_syms[0]
            fp_eq = f"{var} = {lhs_expr}"
            fp_solutions: list[str] = []
            contractive: list[bool | None] = []
            deriv_expr: sp.Expr | None = None
            try:
                deriv_expr = sp.diff(lhs_expr, var)
                sols = sp.solve(sp.Eq(var, lhs_expr), var)
                for s in sols[:5]:
                    fp_solutions.append(str(sp.simplify(s)))
                    try:
                        d_val = complex(sp.N(deriv_expr.subs(var, s)))
                        contractive.append(abs(d_val) < 1.0)
                    except Exception:
                        contractive.append(None)
            except Exception:
                pass
            fixed_point = FixedPointResult(
                variable=var.name,
                rhs_expression=str(lhs_expr),
                equation=fp_eq,
                fixed_points=fp_solutions,
                derivative_expression=str(deriv_expr) if deriv_expr is not None else None,
                contractive_at_fixed_points=contractive,
            )
            candidates.append(
                CandidateResult(
                    id="fixed_point_map",
                    title=f"Fixed-Point Map {fp_eq}",
                    domain="recursion",
                    expression=fp_eq,
                    canonical_form=str(sp.simplify(var - lhs_expr)),
                    score=0.72,
                    verification_status=VerificationStatus.CANDIDATE,
                    holding_conditions=["fixed point x satisfies x = f(x)"],
                    metadata={"fixed_points": fp_solutions},
                )
            )
            explanations.append(f"Interpreted expression as fixed-point equation {fp_eq}.")
        return (
            circular_detected,
            well_founded,
            base_cases_verified,
            fixed_point,
            candidates,
            evidence,
            explanations,
            limitations,
        )

    # Case 2: Equation lhs = rhs
    # Subcase 2a: Recursive function definition e.g. a(n) = ... a(n-1) ...
    if isinstance(lhs_expr, AppliedUndef) and len(lhs_expr.args) == 1:
        fn_name = lhs_expr.func.__name__
        arg_sym = lhs_expr.args[0]
        rhs_calls = [
            call
            for call in rhs_expr.atoms(AppliedUndef)
            if call.func.__name__ == fn_name
        ]
        if rhs_calls:
            # Check well-foundedness of every recursive call argument
            shifts: list[int] = []
            non_decreasing = False
            unstructured_arg = False
            for call in rhs_calls:
                if len(call.args) != 1:
                    unstructured_arg = True
                    continue
                delta = sp.simplify(arg_sym - call.args[0])
                if delta.is_Integer:
                    step = int(delta)
                    shifts.append(step)
                    if step <= 0:
                        non_decreasing = True
                else:
                    # Check integer division e.g. n/2 or floor(n/2). Only a
                    # provably decreasing argument (floor(n/k), n // k, n % k
                    # with k > 1) is accepted; floor(n/2) + n is not.
                    required_bases = _prove_index_decrease(arg_sym, call.args[0])
                    if required_bases is not None:
                        shifts.append(required_bases)
                    else:
                        unstructured_arg = True

            max_step = max((s for s in shifts if s > 0), default=1)
            # Determine available base cases for n = 0, 1, ..., max_step - 1
            required_indices = list(range(max_step))
            provided_bases: dict[int, sp.Basic] = {}
            for (b_fn, b_idx), b_val in explicit_bases.items():
                if b_fn == fn_name:
                    provided_bases[b_idx] = b_val
            for idx, val in enumerate(sequence):
                if idx not in provided_bases:
                    r_val = _to_exact_rational(val)
                    if r_val is not None:
                        provided_bases[idx] = r_val

            missing_bases = [i for i in required_indices if i not in provided_bases]

            if non_decreasing or unstructured_arg:
                circular_detected = True
                well_founded = False
                base_cases_verified = False
                explanations.append(
                    f"Circular or non-well-founded recursive definition detected in {main_clause}: "
                    "recursive call does not strictly decrease the index argument."
                )
                evidence.append(
                    EvidenceItem(
                        kind="circular_recursion_check",
                        description="Non-decreasing or self-referential recursive call detected.",
                        symbolic_check=False,
                        data={"equation": main_clause, "shifts": shifts},
                    )
                )
            elif missing_bases:
                circular_detected = True
                well_founded = False
                base_cases_verified = False
                explanations.append(
                    f"Ungrounded self-referential recursion {main_clause}: missing base case(s) "
                    f"for n = {missing_bases}."
                )
                evidence.append(
                    EvidenceItem(
                        kind="base_case_verification",
                        description=f"Missing required base case(s) {missing_bases} for order-{max_step} recursion.",
                        symbolic_check=False,
                        data={
                            "required_indices": required_indices,
                            "missing_indices": missing_bases,
                        },
                    )
                )
            else:
                circular_detected = False
                well_founded = True
                base_cases_verified = True
                explanations.append(
                    f"Well-founded recursion {main_clause} verified with base cases "
                    f"{ {i: str(provided_bases[i]) for i in required_indices} }."
                )
                evidence.append(
                    EvidenceItem(
                        kind="base_case_verification",
                        description="All required base cases verified and recursive steps strictly decrease index.",
                        symbolic_check=True,
                        data={
                            "required_indices": required_indices,
                            "base_cases": {str(i): str(provided_bases[i]) for i in required_indices},
                            "shifts": shifts,
                        },
                    )
                )
                # Try rsolve if linear recurrence
                if isinstance(arg_sym, sp.Symbol):
                    f_sym = sp.Function(fn_name)
                    init_map = {f_sym(i): provided_bases[i] for i in required_indices}
                    try:
                        sol = sp.rsolve(sp.Eq(lhs_expr, rhs_expr), f_sym(arg_sym), init_map)
                    except Exception:
                        sol = None
                    if sol is not None:
                        sol_s = sp.simplify(sol)
                        candidates.append(
                            CandidateResult(
                                id="recurrence_closed_form",
                                title=f"Closed Form for {main_clause}",
                                domain="recursion",
                                expression=f"{fn_name}({arg_sym}) = {sol_s}",
                                canonical_form=str(sol_s),
                                score=0.93,
                                verification_status=VerificationStatus.CANDIDATE,
                                holding_conditions=[f"{arg_sym} >= 0"],
                                metadata={"base_cases": {str(k): str(v) for k, v in provided_bases.items()}},
                            )
                        )
                    else:
                        candidates.append(
                            CandidateResult(
                                id="well_founded_recurrence",
                                title=f"Well-Founded Recurrence {main_clause}",
                                domain="recursion",
                                expression=main_clause,
                                canonical_form=str(sp.simplify(lhs_expr - rhs_expr)),
                                score=0.80,
                                verification_status=VerificationStatus.CANDIDATE,
                                holding_conditions=[f"{arg_sym} >= {max_step}"],
                            )
                        )
            return (
                circular_detected,
                well_founded,
                base_cases_verified,
                fixed_point,
                candidates,
                evidence,
                explanations,
                limitations,
            )

    # Subcase 2b: Scalar fixed-point equation x = f(x)
    if isinstance(lhs_expr, sp.Symbol):
        var = lhs_expr
        if var in rhs_expr.free_symbols:
            # Check trivial/circular x = x + c (c != 0) or x = x
            diff = sp.simplify(rhs_expr - var)
            if diff.is_number and diff != 0:
                circular_detected = True
                well_founded = False
                explanations.append(
                    f"Inconsistent self-referential equation {main_clause} ({diff} = 0 has no fixed point)."
                )
                evidence.append(
                    EvidenceItem(
                        kind="fixed_point_check",
                        description="Inconsistent self-referential equation with no fixed point.",
                        symbolic_check=False,
                        data={"equation": main_clause},
                    )
                )
                return (
                    circular_detected,
                    well_founded,
                    base_cases_verified,
                    fixed_point,
                    candidates,
                    evidence,
                    explanations,
                    limitations,
                )
            if diff == 0:
                circular_detected = True
                well_founded = False
                explanations.append(
                    f"Circular tautological identity {main_clause} provides no well-founded reduction."
                )
                evidence.append(
                    EvidenceItem(
                        kind="circular_identity_check",
                        description="Self-referential tautology x = x.",
                        symbolic_check=False,
                        data={"equation": main_clause},
                    )
                )
                return (
                    circular_detected,
                    well_founded,
                    base_cases_verified,
                    fixed_point,
                    candidates,
                    evidence,
                    explanations,
                    limitations,
                )

            fp_solutions = []
            contractive = []
            deriv_expr = sp.diff(rhs_expr, var)
            try:
                sols = sp.solve(sp.Eq(var, rhs_expr), var)
            except Exception:
                sols = []
            for s in sols[:5]:
                fp_solutions.append(str(sp.simplify(s)))
                try:
                    d_val = complex(sp.N(deriv_expr.subs(var, s)))
                    contractive.append(abs(d_val) < 1.0)
                except Exception:
                    contractive.append(None)

            fixed_point = FixedPointResult(
                variable=var.name,
                rhs_expression=str(rhs_expr),
                equation=main_clause,
                fixed_points=fp_solutions,
                derivative_expression=str(deriv_expr),
                contractive_at_fixed_points=contractive,
            )
            candidates.append(
                CandidateResult(
                    id="fixed_point_equation",
                    title=f"Fixed-Point Equation {main_clause}",
                    domain="recursion",
                    expression=main_clause,
                    canonical_form=str(sp.simplify(var - rhs_expr)),
                    score=0.84,
                    verification_status=VerificationStatus.CANDIDATE,
                    holding_conditions=["Banach contraction holds where |f'(x)| < 1"],
                    metadata={
                        "fixed_points": fp_solutions,
                        "contractive": contractive,
                    },
                )
            )
            evidence.append(
                EvidenceItem(
                    kind="fixed_point_analysis",
                    description=f"Identified fixed-point equation {main_clause} with derivative f'({var}) = {deriv_expr}.",
                    symbolic_check=True,
                    data={"fixed_points": fp_solutions, "contractive": contractive},
                )
            )
            explanations.append(
                f"Identified fixed-point equation {main_clause}; derivative is {deriv_expr}."
            )

    return (
        circular_detected,
        well_founded,
        base_cases_verified,
        fixed_point,
        candidates,
        evidence,
        explanations,
        limitations,
    )


def analyze_matrix_self_similarity(
    matrix: list[list[int | float | str]],
) -> MatrixSelfSimilarityResult:
    """Detect block-diagonal reducibility, Kronecker product structure, and companion form."""
    if not matrix or not matrix[0]:
        raise UnsupportedNotationError("Matrix cannot be empty")
    rows = len(matrix)
    cols = len(matrix[0])
    if any(len(row) != cols for row in matrix):
        raise UnsupportedNotationError("All matrix rows must have equal length")

    parsed_rows: list[list[sp.Expr]] = []
    for row in matrix:
        parsed_row: list[sp.Expr] = []
        for entry in row:
            r = _to_exact_rational(entry)
            if r is not None:
                parsed_row.append(r)
            else:
                parsed_row.append(parse_safe_expression(str(entry)))
        parsed_rows.append(parsed_row)

    mat = sp.Matrix(parsed_rows)
    is_square = rows == cols

    components: list[list[int]] = []
    is_reducible = False
    strictly_block_diag = False
    identical_diag_blocks = False
    kronecker_info: dict[str, Any] | None = None
    companion_flag = False

    if is_square and rows >= 2:
        # Connected components of undirected adjacency support
        visited = [False] * rows
        for start in range(rows):
            if visited[start]:
                continue
            comp: list[int] = []
            q: deque[int] = deque([start])
            visited[start] = True
            while q:
                u = q.popleft()
                comp.append(u)
                for v in range(rows):
                    if not visited[v] and (mat[u, v] != 0 or mat[v, u] != 0):
                        visited[v] = True
                        q.append(v)
            components.append(sorted(comp))

        is_reducible = len(components) > 1
        if is_reducible:
            # Check if components are contiguous ranges [0..k1-1], [k1..k2-1], ...
            strictly_block_diag = all(
                comp == list(range(comp[0], comp[-1] + 1)) for comp in components
            )
            if strictly_block_diag:
                blocks = [mat[comp[0] : comp[-1] + 1, comp[0] : comp[-1] + 1] for comp in components]
                if len(blocks) >= 2 and all(b == blocks[0] for b in blocks[1:]):
                    identical_diag_blocks = True

        # Check exact Kronecker factorization M = A \otimes B for factors rows = p * q
        for q in range(2, rows):
            if rows % q != 0:
                continue
            p = rows // q
            # Partition into p x p grid of q x q blocks
            blocks_grid = [
                [mat[i * q : (i + 1) * q, j * q : (j + 1) * q] for j in range(p)]
                for i in range(p)
            ]
            # Find first nonzero block
            ref_block: sp.Matrix | None = None
            ref_pos = (0, 0)
            for i in range(p):
                for j in range(p):
                    if not blocks_grid[i][j].is_zero_matrix:
                        ref_block = blocks_grid[i][j]
                        ref_pos = (i, j)
                        break
                if ref_block is not None:
                    break
            if ref_block is None:
                continue
            # Find first nonzero entry in ref_block to compute scalar ratios
            nz_r, nz_c = 0, 0
            found_nz = False
            for r_i in range(q):
                for c_j in range(q):
                    if ref_block[r_i, c_j] != 0:
                        nz_r, nz_c = r_i, c_j
                        found_nz = True
                        break
                if found_nz:
                    break
            if not found_nz:
                continue
            pivot_val = ref_block[nz_r, nz_c]
            outer_a = [[sp.Integer(0) for _ in range(p)] for _ in range(p)]
            kron_ok = True
            for i in range(p):
                for j in range(p):
                    blk = blocks_grid[i][j]
                    alpha = sp.simplify(blk[nz_r, nz_c] / pivot_val)
                    outer_a[i][j] = alpha
                    if sp.simplify(blk - alpha * ref_block) != sp.zeros(q, q):
                        kron_ok = False
                        break
                if not kron_ok:
                    break
            if kron_ok:
                kronecker_info = {
                    "outer_dim": p,
                    "inner_dim": q,
                    "outer_matrix": [[str(outer_a[i][j]) for j in range(p)] for i in range(p)],
                    "inner_block": [[str(ref_block[r_i, c_j]) for c_j in range(q)] for r_i in range(q)],
                    "reference_block_index": list(ref_pos),
                }
                break

        # Check recurrence companion matrix (superdiagonal or subdiagonal 1s)
        subdiag_ones = all(
            mat[i, i - 1] == 1 and all(mat[i, j] == 0 for j in range(rows) if j != i - 1)
            for i in range(1, rows)
        )
        superdiag_ones = all(
            mat[i, i + 1] == 1 and all(mat[i, j] == 0 for j in range(rows) if j != i + 1)
            for i in range(rows - 1)
        )
        companion_flag = subdiag_ones or superdiag_ones

    return MatrixSelfSimilarityResult(
        rows=rows,
        cols=cols,
        is_square=is_square,
        connected_components=components,
        is_block_diagonal_reducible=is_reducible,
        is_strictly_block_diagonal=strictly_block_diag,
        kronecker_factorization=kronecker_info,
        identical_diagonal_blocks=identical_diag_blocks,
        companion_structure=companion_flag,
    )


def find_recursive_structure(
    *,
    sequence: list[int | float | str] | None = None,
    expression: str | None = None,
    matrix: list[list[float | int | str]] | None = None,
    max_order: int = 6,
    cancellation_token: CancellationToken | None = None,
) -> RecursionAnalysisResult:
    """Main Module E entry point matching FindRecursiveStructureInput."""
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    seq = list(sequence or [])
    candidates: list[CandidateResult] = []
    evidence: list[EvidenceItem] = []
    explanations: list[str] = []
    limitations: list[str] = []
    iterations = 0

    circular_detected = False
    well_founded = True
    base_cases_verified = False

    lin_rec: LinearRecurrenceResult | None = None
    fin_diff: FiniteDifferenceResult | None = None
    fp_res: FixedPointResult | None = None
    mat_res: MatrixSelfSimilarityResult | None = None

    # 1. Sequence analysis
    if seq:
        iterations += len(seq)
        lin_rec = detect_linear_recurrence(
            seq, max_order=max_order, cancellation_token=cancellation_token
        )
        if lin_rec is not None:
            base_cases_verified = True
            explanations.append(
                f"Detected order-{lin_rec.order} linear recurrence: {lin_rec.recurrence_equation} "
                f"(Hankel rank={lin_rec.hankel_rank})."
            )
            evidence.append(
                EvidenceItem(
                    kind="linear_recurrence_hankel_rref",
                    description=(
                        f"Exact QQ Hankel/RREF & Berlekamp-Massey verified over {lin_rec.verified_terms} terms."
                    ),
                    symbolic_check=True,
                    numerical_trials=lin_rec.verified_terms,
                    data={
                        "order": lin_rec.order,
                        "coefficients": lin_rec.coefficients,
                        "hankel_rank": lin_rec.hankel_rank,
                        "characteristic_polynomial": lin_rec.characteristic_polynomial,
                        "generating_function": lin_rec.generating_function,
                    },
                )
            )
            candidates.append(
                CandidateResult(
                    id="linear_recurrence",
                    title=f"Order-{lin_rec.order} Linear Recurrence",
                    domain="recursion",
                    expression=lin_rec.recurrence_equation,
                    canonical_form=lin_rec.characteristic_polynomial,
                    score=0.95,
                    verification_status=VerificationStatus.CANDIDATE,
                    holding_conditions=[f"n >= {lin_rec.order}"] + lin_rec.base_cases,
                    formalizable_lean=None,
                    metadata={
                        "coefficients": lin_rec.coefficients,
                        "generating_function": lin_rec.generating_function,
                        "closed_form": lin_rec.closed_form,
                    },
                )
            )
            if lin_rec.generating_function is not None:
                candidates.append(
                    CandidateResult(
                        id="generating_function",
                        title="Rational Generating Function",
                        domain="recursion",
                        expression=f"G(x) = {lin_rec.generating_function}",
                        canonical_form=lin_rec.generating_function,
                        score=0.92,
                        verification_status=VerificationStatus.CANDIDATE,
                        holding_conditions=["formal power series |x| < convergence_radius"],
                    )
                )
            if lin_rec.closed_form is not None:
                candidates.append(
                    CandidateResult(
                        id="closed_form_rsolve",
                        title="Closed-Form Solution (rsolve)",
                        domain="recursion",
                        expression=f"a(n) = {lin_rec.closed_form}",
                        canonical_form=lin_rec.closed_form,
                        score=0.96,
                        verification_status=VerificationStatus.CANDIDATE,
                        holding_conditions=["n >= 0"],
                    )
                )

        fin_diff = compute_finite_differences(seq, max_order=max_order)
        if fin_diff is not None and fin_diff.polynomial_closed_form is not None:
            base_cases_verified = True
            explanations.append(
                f"Finite-difference table vanishes at order {fin_diff.degree + 1}; "
                f"polynomial closed form: a(n) = {fin_diff.polynomial_closed_form}."
            )
            evidence.append(
                EvidenceItem(
                    kind="finite_difference_table",
                    description=f"Degree-{fin_diff.degree} polynomial verified over {fin_diff.verified_terms} terms.",
                    symbolic_check=True,
                    numerical_trials=fin_diff.verified_terms,
                    data={
                        "degree": fin_diff.degree,
                        "table": fin_diff.difference_table,
                    },
                )
            )
            candidates.append(
                CandidateResult(
                    id="polynomial_finite_diff",
                    title=f"Degree-{fin_diff.degree} Polynomial Closed Form",
                    domain="recursion",
                    expression=f"a(n) = {fin_diff.polynomial_closed_form}",
                    canonical_form=fin_diff.polynomial_closed_form,
                    score=0.94,
                    verification_status=VerificationStatus.CANDIDATE,
                    holding_conditions=["n >= 0"],
                )
            )

        if lin_rec is None and (fin_diff is None or fin_diff.polynomial_closed_form is None):
            limitations.append(
                f"No exact constant-coefficient linear recurrence (order <= {max_order}) or "
                f"polynomial form detected over {len(seq)} terms."
            )

    # 2. Expression / Equation analysis
    if expression is not None and expression.strip():
        iterations += 1
        clauses = (
            _split_top_level_clauses(expression.strip())
            if expression.count("=") > 1
            else [expression.strip()]
        )
        (
            circ,
            wf,
            bc_ok,
            fp_res,
            expr_cands,
            expr_evid,
            expr_expl,
            expr_lim,
        ) = _inspect_recursive_equation(clauses, seq)
        circular_detected = circular_detected or circ
        well_founded = well_founded and wf
        base_cases_verified = base_cases_verified or bc_ok
        candidates.extend(expr_cands)
        evidence.extend(expr_evid)
        explanations.extend(expr_expl)
        limitations.extend(expr_lim)

    # 3. Matrix self-similarity analysis
    if matrix is not None:
        iterations += len(matrix)
        mat_res = analyze_matrix_self_similarity(matrix)
        if mat_res.is_block_diagonal_reducible:
            explanations.append(
                f"Matrix decomposes into {len(mat_res.connected_components)} independent block "
                f"components: {mat_res.connected_components}."
            )
            candidates.append(
                CandidateResult(
                    id="matrix_block_decomposition",
                    title="Block-Diagonal Matrix Decomposition",
                    domain="matrix",
                    expression=f"blocks={mat_res.connected_components}",
                    canonical_form=str(mat_res.connected_components),
                    score=0.88,
                    verification_status=VerificationStatus.CANDIDATE,
                    holding_conditions=["invariant under block permutation"],
                    metadata={
                        "strictly_block_diagonal": mat_res.is_strictly_block_diagonal,
                        "identical_diagonal_blocks": mat_res.identical_diagonal_blocks,
                    },
                )
            )
        if mat_res.kronecker_factorization is not None:
            kf = mat_res.kronecker_factorization
            explanations.append(
                f"Matrix admits exact Kronecker self-similar factorization "
                f"({kf['outer_dim']}x{kf['outer_dim']}) kron ({kf['inner_dim']}x{kf['inner_dim']})."
            )
            candidates.append(
                CandidateResult(
                    id="matrix_kronecker_self_similar",
                    title="Kronecker Product Self-Similar Structure",
                    domain="matrix",
                    expression=f"A({kf['outer_dim']}x{kf['outer_dim']}) kron B({kf['inner_dim']}x{kf['inner_dim']})",
                    canonical_form=str(kf),
                    score=0.92,
                    verification_status=VerificationStatus.CANDIDATE,
                    metadata=kf,
                )
            )
        if mat_res.companion_structure:
            explanations.append("Matrix exhibits linear recurrence companion shift structure.")
            candidates.append(
                CandidateResult(
                    id="matrix_companion_structure",
                    title="Recurrence Companion Matrix",
                    domain="matrix",
                    expression=f"{mat_res.rows}x{mat_res.cols} companion operator",
                    canonical_form="companion_matrix",
                    score=0.85,
                    verification_status=VerificationStatus.CANDIDATE,
                )
            )
        evidence.append(
            EvidenceItem(
                kind="matrix_self_similarity",
                description="Analyzed matrix support components, Kronecker blocks, and companion structure.",
                symbolic_check=True,
                data=mat_res.model_dump(),
            )
        )

    if not seq and not (expression and expression.strip()) and matrix is None:
        limitations.append("No sequence, expression, or matrix was provided for recursive analysis.")

    # Determine overall VerificationStatus (never VERIFIED without Lean 4)
    if circular_detected:
        status = VerificationStatus.REFUTED
    elif candidates:
        status = VerificationStatus.CANDIDATE
    else:
        status = VerificationStatus.INCONCLUSIVE

    return RecursionAnalysisResult(
        verification_status=status,
        circular_detected=circular_detected,
        well_founded=well_founded,
        base_cases_verified=base_cases_verified,
        linear_recurrence=lin_rec,
        finite_differences=fin_diff,
        fixed_point=fp_res,
        matrix_structure=mat_res,
        candidates=candidates,
        evidence=evidence,
        explanations=explanations,
        limitations=limitations,
        iterations=iterations,
    )
