"""Module H: Mathematical Experimentation Engine.

Executes reproducible seeded mathematical experiments across 5 modes:
  - symbolic_sweep
  - numerical_eval
  - monte_carlo
  - bounded_exhaustive
  - asymptotic_scaling
Executes untrusted predicates exclusively inside core.sandbox.run_sandboxed_predicate
and outputs structured summaries and candidate conjectures tagged strictly EXPERIMENTAL
or CANDIDATE (never VERIFIED).
"""

from __future__ import annotations

import itertools
import math
import random
import time
from typing import Any, Literal

import numpy as np
import sympy as sp
from pydantic import Field

from mathmind.core.cancellation import CancellationToken
from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import BudgetExceededError, UnsupportedNotationError
from mathmind.core.sandbox import (
    parse_safe_equation,
    parse_safe_expression,
    run_sandboxed_predicate,
)
from mathmind.core.schemas import CandidateResult, EvidenceItem, FrozenModel

ExperimentType = Literal[
    "symbolic_sweep",
    "numerical_eval",
    "monte_carlo",
    "bounded_exhaustive",
    "asymptotic_scaling",
]


class AsymptoticFitResult(FrozenModel):
    """Least-squares scaling fit against standard complexity classes."""

    best_model: str
    best_r2: float
    r2_by_model: dict[str, float | None]
    sample_sizes: list[float]
    measured_values: list[float]


class ExperimentSummary(FrozenModel):
    """Structured numerical/symbolic summary of an experiment run."""

    experiment_type: ExperimentType
    seed: int | None
    total_evaluations: int
    successful_evaluations: int
    failed_evaluations: int
    exhaustive_completed: bool = False
    numeric_mean: float | None = None
    numeric_std: float | None = None
    numeric_min: float | None = None
    numeric_max: float | None = None
    equation_hold_count: int | None = None
    predicate_pass_count: int | None = None
    predicate_fail_count: int | None = None
    predicate_pass_rate: float | None = None
    first_predicate_failure: dict[str, Any] | None = None
    value_scaling: AsymptoticFitResult | None = None
    runtime_scaling: AsymptoticFitResult | None = None
    sample_records: list[dict[str, Any]] = Field(default_factory=list)


class ExperimentEngineResult(FrozenModel):
    """Complete structured output from Module H (Mathematical Experimentation Engine)."""

    verification_status: VerificationStatus
    summary: ExperimentSummary
    candidates: list[CandidateResult] = Field(default_factory=list)
    evidence: list[EvidenceItem] = Field(default_factory=list)
    explanations: list[str] = Field(default_factory=list)
    limitations: list[str] = Field(default_factory=list)


# ---------------------------------------------------------------------------
# Parameter Grid & Sampling Helpers
# ---------------------------------------------------------------------------


def _expand_parameter_spec(
    name: str,
    spec: list[Any] | dict[str, Any],
    *,
    default_points: int = 11,
    max_points: int = 5000,
) -> tuple[list[Any], dict[str, Any]]:
    """Expand a parameter specification into discrete values + sampling metadata.

    ``range``/``arange``/``linspace`` values are capped at ``max_points``
    *before* any list is materialised, so an oversized specification cannot
    exhaust memory (the iteration budget only applies later during execution).
    """
    if isinstance(spec, list):
        return list(spec), {"mode": "list", "values": list(spec)}

    if not isinstance(spec, dict):
        raise UnsupportedNotationError(f"Invalid parameter specification for {name!r}")

    if "values" in spec and isinstance(spec["values"], list):
        vals = list(spec["values"])
        return vals, {"mode": "list", "values": vals}

    low = spec.get("min", spec.get("start", 1))
    high = spec.get("max", spec.get("stop", 10))
    step = spec.get("step")
    num = spec.get("num")
    p_type = spec.get("type")

    if p_type is None:
        is_int = isinstance(low, int) and isinstance(high, int) and (
            step is None or isinstance(step, int)
        )
    else:
        is_int = str(p_type).lower() in ("int", "integer")

    if is_int:
        s = int(step) if step is not None else 1
        if s <= 0:
            raise UnsupportedNotationError(f"Parameter step must be > 0 for {name!r}")
        lo, hi = int(low), int(high)
        span = (hi - lo) // s + 1 if hi >= lo else 0
        count = min(span, max_points)
        vals = [lo + i * s for i in range(count)]
        return vals, {
            "mode": "int_range",
            "min": lo,
            "max": hi,
            "step": s,
            "truncated": count < span,
        }

    count = int(num) if num is not None else default_points
    if step is not None:
        f_step = float(step)
        if f_step <= 0:
            raise UnsupportedNotationError(f"Parameter step must be > 0 for {name!r}")
        lo_f, hi_f = float(low), float(high)
        span = int(math.floor((hi_f - lo_f) / f_step + 1e-9)) + 1 if hi_f >= lo_f else 0
        count = min(max(0, span), max_points)
        vals = [round(lo_f + i * f_step, 10) for i in range(count)]
    else:
        count = min(max(2, count), max_points)
        vals = [round(float(v), 10) for v in np.linspace(float(low), float(high), count)]
    return vals, {"mode": "float_range", "min": float(low), "max": float(high)}


def _infer_default_parameters(
    lhs_expr: sp.Expr, rhs_expr: sp.Expr | None
) -> dict[str, list[Any] | dict[str, Any]]:
    syms = sorted(
        lhs_expr.free_symbols | (rhs_expr.free_symbols if rhs_expr is not None else set()),
        key=lambda s: s.name,
    )
    out: dict[str, list[Any] | dict[str, Any]] = {}
    for sym in syms:
        if sym.name in ("n", "k", "m", "i", "j", "p", "q"):
            out[sym.name] = {"min": 1, "max": 10, "step": 1, "type": "int"}
        else:
            out[sym.name] = {"min": -5, "max": 5, "step": 1, "type": "int"}
    return out


def _coerce_parameter_value(val: Any) -> sp.Expr:
    """Convert a parameter value to a SymPy scalar without evaluating untrusted strings.

    Numeric values are converted directly; strings are parsed through the Level-1
    safe parser in :mod:`mathmind.core.sandbox` (never ``sp.sympify``).
    """
    if isinstance(val, bool):
        return sp.Integer(int(val))
    if isinstance(val, (int, np.integer)):
        return sp.Integer(int(val))
    if isinstance(val, (float, np.floating)):
        return sp.Float(float(val))
    if isinstance(val, sp.Basic):
        return val
    if isinstance(val, str):
        return parse_safe_expression(val)
    raise UnsupportedNotationError(
        f"Unsupported parameter value type {type(val).__name__!r}"
    )


def _to_json_scalar(val: Any) -> Any:
    if isinstance(val, bool):
        return val
    if isinstance(val, (int, str)) or val is None:
        return val
    if isinstance(val, float):
        return val if math.isfinite(val) else None
    if isinstance(val, sp.Integer):
        return int(val)
    if isinstance(val, sp.Basic):
        if val.is_Boolean:
            return bool(val == sp.true)
        try:
            c = complex(sp.N(val))
            if abs(c.imag) < 1e-12 and math.isfinite(c.real):
                return float(c.real)
            return str(val)
        except Exception:
            return str(val)
    return str(val)


# ---------------------------------------------------------------------------
# Asymptotic Scaling Regression
# ---------------------------------------------------------------------------


def fit_asymptotic_models(
    ns: list[float], ys: list[float]
) -> AsymptoticFitResult:
    """Fit empirical (n, y) data against O(1), O(log n), O(n), O(n log n), O(n^2), O(2^n)."""
    x_arr = np.asarray(ns, dtype=float)
    y_arr = np.asarray(ys, dtype=float)
    y_mean = float(np.mean(y_arr))
    ss_tot = float(np.sum((y_arr - y_mean) ** 2))

    if ss_tot <= 1e-18:
        r2_map: dict[str, float | None] = {
            "O(1)": 1.0,
            "O(log n)": 0.0,
            "O(n)": 0.0,
            "O(n log n)": 0.0,
            "O(n^2)": 0.0,
            "O(2^n)": 0.0,
        }
        return AsymptoticFitResult(
            best_model="O(1)",
            best_r2=1.0,
            r2_by_model=r2_map,
            sample_sizes=[float(v) for v in ns],
            measured_values=[float(v) for v in ys],
        )

    safe_n = np.maximum(x_arr, 2.0)
    models: list[tuple[str, np.ndarray | None]] = [
        ("O(1)", np.ones_like(x_arr)),
        ("O(log n)", np.log2(safe_n)),
        ("O(n)", x_arr),
        ("O(n log n)", x_arr * np.log2(safe_n)),
        ("O(n^2)", x_arr**2),
        ("O(2^n)", np.power(2.0, x_arr) if float(np.max(x_arr)) <= 500.0 else None),
    ]

    r2_results: dict[str, float | None] = {}
    best_name = "O(1)"
    best_r2 = -1e9

    for name, basis in models:
        if basis is None or not np.all(np.isfinite(basis)):
            r2_results[name] = None
            continue
        if name == "O(1)":
            r2 = 0.0
            r2_results[name] = 0.0
        else:
            b_mean = float(np.mean(basis))
            denom = float(np.sum((basis - b_mean) ** 2))
            if denom <= 1e-18:
                r2_results[name] = 0.0
                continue
            slope = float(np.sum((basis - b_mean) * (y_arr - y_mean)) / denom)
            intercept = y_mean - slope * b_mean
            preds = slope * basis + intercept
            ss_res = float(np.sum((y_arr - preds) ** 2))
            raw_r2 = 1.0 - (ss_res / ss_tot)
            # Penalize negative slope for non-constant growth models
            if slope < -1e-12:
                raw_r2 = min(raw_r2, -1.0)
            r2 = round(max(-1.0, min(1.0, raw_r2)), 6)
            r2_results[name] = r2

        # Tie-break strictly in favor of simpler complexity class (order in `models`)
        if r2 > best_r2 + 1e-6:
            best_r2 = r2
            best_name = name

    return AsymptoticFitResult(
        best_model=best_name,
        best_r2=best_r2,
        r2_by_model=r2_results,
        sample_sizes=[float(v) for v in ns],
        measured_values=[float(v) for v in ys],
    )


# ---------------------------------------------------------------------------
# Main Engine Entrypoint
# ---------------------------------------------------------------------------


def run_experiment(
    *,
    experiment_type: ExperimentType = "symbolic_sweep",
    expression: str,
    parameters: dict[str, list[Any] | dict[str, Any]] | None = None,
    predicate: str | None = None,
    trials: int = 100,
    seed: int | None = 20261215,
    max_iterations: int = 5000,
    timeout_s: float = 10.0,
    cancellation_token: CancellationToken | None = None,
) -> ExperimentEngineResult:
    """Execute a reproducible seeded mathematical experiment (Module H)."""
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    lhs_expr, rhs_expr = parse_safe_equation(expression)
    is_equation = rhs_expr is not None
    target_expr = sp.simplify(lhs_expr - rhs_expr) if rhs_expr is not None else lhs_expr

    raw_params = dict(parameters) if parameters else _infer_default_parameters(lhs_expr, rhs_expr)
    expanded_grids: dict[str, list[Any]] = {}
    sampling_meta: dict[str, dict[str, Any]] = {}
    for p_name, p_spec in raw_params.items():
        vals, meta = _expand_parameter_spec(
            p_name, p_spec, max_points=max(1, max_iterations)
        )
        expanded_grids[p_name] = vals
        sampling_meta[p_name] = meta

    param_names = list(expanded_grids.keys())
    budget_cap = min(max_iterations, max(1, trials if experiment_type in ("monte_carlo", "symbolic_sweep") else max_iterations))

    rng = random.Random(seed)
    np_rng = np.random.Generator(np.random.PCG64(seed))

    # Build sample bindings according to experiment_type
    bindings: list[dict[str, Any]] = []
    exhaustive_completed = False

    if experiment_type == "asymptotic_scaling":
        if param_names:
            primary = "n" if "n" in expanded_grids else param_names[0]
            n_vals = expanded_grids[primary]
            if not n_vals or len(n_vals) < 3:
                n_vals = [4, 8, 16, 32, 64, 128, 256]
        else:
            primary = "n"
            n_vals = [4, 8, 16, 32, 64, 128, 256]
        for nv in n_vals[:max_iterations]:
            row = {p: expanded_grids[p][0] if expanded_grids[p] else 1 for p in param_names}
            row[primary] = nv
            bindings.append(row)

    elif experiment_type == "monte_carlo":
        if not param_names:
            bindings = [{}]
        else:
            n_draws = min(trials, max_iterations)
            for _ in range(n_draws):
                row: dict[str, Any] = {}
                for p in param_names:
                    meta = sampling_meta[p]
                    if meta["mode"] == "list" and meta["values"]:
                        row[p] = rng.choice(meta["values"])
                    elif meta["mode"] == "int_range":
                        row[p] = int(np_rng.integers(meta["min"], meta["max"] + 1))
                    else:
                        row[p] = float(np_rng.uniform(meta["min"], meta["max"]))
                bindings.append(row)

    elif experiment_type == "bounded_exhaustive":
        if not param_names:
            bindings = [{}]
            exhaustive_completed = True
        else:
            lists = [expanded_grids[p] for p in param_names]
            total_prod = 1
            for lst in lists:
                total_prod *= max(1, len(lst))
            if total_prod <= max_iterations:
                for combo in itertools.product(*lists):
                    bindings.append(dict(zip(param_names, combo)))
                exhaustive_completed = True
            else:
                for combo in itertools.islice(itertools.product(*lists), max_iterations):
                    bindings.append(dict(zip(param_names, combo)))
                exhaustive_completed = False

    else:  # symbolic_sweep or numerical_eval
        if not param_names:
            bindings = [{}]
            exhaustive_completed = True
        else:
            lists = [expanded_grids[p] for p in param_names]
            total_prod = 1
            for lst in lists:
                total_prod *= max(1, len(lst))
            cap = min(max_iterations, max(trials, 200))
            for combo in itertools.islice(itertools.product(*lists), cap):
                bindings.append(dict(zip(param_names, combo)))
            exhaustive_completed = total_prod <= cap

    # Execute evaluations
    start_time = time.perf_counter()
    numeric_values: list[float] = []
    sample_records: list[dict[str, Any]] = []
    predicate_bindings: list[dict[str, Any]] = []
    successful = 0
    failed = 0
    eq_hold_count = 0 if is_equation else None

    scaling_ns: list[float] = []
    scaling_vals: list[float] = []
    scaling_times_us: list[float] = []

    sym_map = {p: sp.Symbol(p) for p in param_names}

    for idx, row in enumerate(bindings):
        if cancellation_token is not None:
            cancellation_token.raise_if_cancelled()
        if time.perf_counter() - start_time > timeout_s:
            raise BudgetExceededError(
                f"Experiment exceeded wall-time budget ({timeout_s}s)",
                budget_kind="wall_time",
                limit=timeout_s,
            )

        sub_dict = {
            sym_map[k]: _coerce_parameter_value(v)
            for k, v in row.items()
            if k in sym_map
        }

        t0_ns = time.perf_counter_ns()
        try:
            if experiment_type == "numerical_eval":
                raw_val = sp.N(target_expr.subs(sub_dict), 30)
            else:
                raw_val = target_expr.subs(sub_dict)
                if experiment_type == "symbolic_sweep":
                    raw_val = sp.simplify(raw_val)
            elapsed_us = (time.perf_counter_ns() - t0_ns) / 1000.0

            if raw_val.has(sp.zoo, sp.nan):
                failed += 1
                continue

            successful += 1
            json_val = _to_json_scalar(raw_val)
            if is_equation and eq_hold_count is not None:
                if raw_val == 0 or (isinstance(json_val, float) and abs(json_val) < 1e-11):
                    eq_hold_count += 1

            num_f: float | None = None
            try:
                c_val = complex(sp.N(raw_val))
                if abs(c_val.imag) < 1e-11 and math.isfinite(c_val.real):
                    num_f = float(c_val.real)
                    numeric_values.append(num_f)
            except Exception:
                pass

            if experiment_type == "asymptotic_scaling":
                primary_key = "n" if "n" in row else (param_names[0] if param_names else "n")
                n_num = float(row.get(primary_key, idx + 1))
                scaling_ns.append(n_num)
                scaling_times_us.append(max(elapsed_us, 0.01))
                if num_f is not None:
                    scaling_vals.append(num_f)

            if len(sample_records) < 25:
                rec = {k: _to_json_scalar(v) for k, v in row.items()}
                rec["value"] = json_val
                sample_records.append(rec)

            pred_row = {k: _to_json_scalar(v) for k, v in row.items()}
            if "result" not in pred_row and isinstance(json_val, (int, float, bool, str)):
                pred_row["result"] = json_val
            predicate_bindings.append(pred_row)
        except Exception:
            failed += 1

    # Sandboxed predicate evaluation (Level 2 python -I -S subprocess)
    pred_pass: int | None = None
    pred_fail: int | None = None
    pred_rate: float | None = None
    first_pred_failure: dict[str, Any] | None = None

    if predicate is not None and predicate.strip() and predicate_bindings:
        # Run predicate on full bindings (or cap at budget_cap for safety)
        eval_rows = predicate_bindings[: min(budget_cap, len(predicate_bindings))]
        pred_results = run_sandboxed_predicate(
            predicate.strip(),
            eval_rows,
            timeout_s=min(timeout_s, 8.0),
            cancellation_token=cancellation_token,
        )
        bools = [bool(r) for r in pred_results]
        pred_pass = sum(1 for b in bools if b)
        pred_fail = len(bools) - pred_pass
        pred_rate = round(pred_pass / len(bools), 6) if bools else None
        for r_idx, b in enumerate(bools):
            if not b:
                first_pred_failure = eval_rows[r_idx]
                break

    # Asymptotic scaling fits
    val_scaling_fit: AsymptoticFitResult | None = None
    rt_scaling_fit: AsymptoticFitResult | None = None
    if experiment_type == "asymptotic_scaling" and len(scaling_ns) >= 3:
        if len(scaling_vals) == len(scaling_ns):
            val_scaling_fit = fit_asymptotic_models(scaling_ns, scaling_vals)
        rt_scaling_fit = fit_asymptotic_models(scaling_ns, scaling_times_us)

    # Numeric statistics
    mean_v = float(np.mean(numeric_values)) if numeric_values else None
    std_v = float(np.std(numeric_values)) if numeric_values else None
    min_v = float(np.min(numeric_values)) if numeric_values else None
    max_v = float(np.max(numeric_values)) if numeric_values else None

    summary = ExperimentSummary(
        experiment_type=experiment_type,
        seed=seed,
        total_evaluations=len(bindings),
        successful_evaluations=successful,
        failed_evaluations=failed,
        exhaustive_completed=exhaustive_completed,
        numeric_mean=round(mean_v, 8) if mean_v is not None else None,
        numeric_std=round(std_v, 8) if std_v is not None else None,
        numeric_min=round(min_v, 8) if min_v is not None else None,
        numeric_max=round(max_v, 8) if max_v is not None else None,
        equation_hold_count=eq_hold_count,
        predicate_pass_count=pred_pass,
        predicate_fail_count=pred_fail,
        predicate_pass_rate=pred_rate,
        first_predicate_failure=first_pred_failure,
        value_scaling=val_scaling_fit,
        runtime_scaling=rt_scaling_fit,
        sample_records=sample_records,
    )

    # Generate candidate conjectures strictly tagged EXPERIMENTAL or CANDIDATE (never VERIFIED)
    candidates: list[CandidateResult] = []
    explanations: list[str] = []
    limitations: list[str] = [
        "Empirical/finite checks cannot establish universal formal proof without Lean 4 verification."
    ]

    # Determine overall epistemic status (strictly EXPERIMENTAL or CANDIDATE)
    overall_status = VerificationStatus.EXPERIMENTAL

    if is_equation and eq_hold_count is not None and successful > 0:
        if eq_hold_count == successful and failed == 0:
            sym_zero = sp.simplify(target_expr) == 0
            cand_status = (
                VerificationStatus.CANDIDATE
                if (sym_zero or (experiment_type == "bounded_exhaustive" and exhaustive_completed))
                else VerificationStatus.EXPERIMENTAL
            )
            overall_status = cand_status
            candidates.append(
                CandidateResult(
                    id="empirical_equation_identity",
                    title="Observed Equation Identity",
                    domain="experiment",
                    expression=expression,
                    canonical_form=str(target_expr),
                    score=0.92 if cand_status == VerificationStatus.CANDIDATE else 0.75,
                    verification_status=cand_status,
                    holding_conditions=[f"verified over {successful} samples"],
                    metadata={"exhaustive_python_checked": exhaustive_completed},
                )
            )
            explanations.append(
                f"Equation {expression} held on all {successful}/{len(bindings)} evaluated points."
            )
        else:
            explanations.append(
                f"Equation {expression} held on {eq_hold_count}/{successful} evaluated points."
            )

    if predicate is not None and pred_pass is not None and pred_rate is not None:
        if pred_fail == 0 and experiment_type == "bounded_exhaustive" and exhaustive_completed:
            pred_status = VerificationStatus.CANDIDATE
            overall_status = VerificationStatus.CANDIDATE
        else:
            pred_status = VerificationStatus.EXPERIMENTAL
        candidates.append(
            CandidateResult(
                id="predicate_conjecture",
                title="Sandboxed Predicate Hypothesis",
                domain="experiment",
                expression=predicate,
                canonical_form=predicate,
                score=round(0.4 + 0.55 * pred_rate, 4),
                verification_status=pred_status,
                holding_conditions=[f"pass_rate={pred_rate} ({pred_pass}/{pred_pass + (pred_fail or 0)})"],
                metadata={
                    "exhaustive_python_checked": pred_status == VerificationStatus.CANDIDATE,
                    "first_failure": first_pred_failure,
                },
            )
        )
        explanations.append(
            f"Sandboxed predicate '{predicate}' passed {pred_pass}/{pred_pass + (pred_fail or 0)} trials "
            f"(rate={pred_rate})."
        )

    if val_scaling_fit is not None:
        candidates.append(
            CandidateResult(
                id="asymptotic_value_scaling",
                title=f"Asymptotic Growth {val_scaling_fit.best_model}",
                domain="experiment",
                expression=f"{expression} = {val_scaling_fit.best_model}",
                canonical_form=val_scaling_fit.best_model,
                score=round(max(0.1, min(0.95, val_scaling_fit.best_r2)), 4),
                verification_status=VerificationStatus.EXPERIMENTAL,
                holding_conditions=[f"R^2 = {val_scaling_fit.best_r2}"],
                metadata=val_scaling_fit.model_dump(),
            )
        )
        explanations.append(
            f"Asymptotic value scaling best fit: {val_scaling_fit.best_model} (R^2={val_scaling_fit.best_r2})."
        )
    elif numeric_values and not is_equation:
        if min_v is not None and min_v >= 0.0:
            candidates.append(
                CandidateResult(
                    id="nonnegativity_conjecture",
                    title="Empirical Non-Negativity Conjecture",
                    domain="experiment",
                    expression=f"({expression}) >= 0",
                    canonical_form=f"({target_expr}) >= 0",
                    score=0.70,
                    verification_status=VerificationStatus.EXPERIMENTAL,
                    holding_conditions=[f"observed min={min_v:.6g} over {len(numeric_values)} samples"],
                )
            )
        if min_v is not None and max_v is not None and abs(max_v - min_v) < 1e-12:
            candidates.append(
                CandidateResult(
                    id="constant_value_conjecture",
                    title="Empirical Constant Conjecture",
                    domain="experiment",
                    expression=f"{expression} = {min_v:.6g}",
                    canonical_form=str(target_expr),
                    score=0.82,
                    verification_status=VerificationStatus.EXPERIMENTAL,
                    holding_conditions=[f"constant across {len(numeric_values)} samples"],
                )
            )
        explanations.append(
            f"Executed {experiment_type} ({successful} successful evaluations; "
            f"mean={mean_v:.6g}, min={min_v:.6g}, max={max_v:.6g})."
        )

    evidence = [
        EvidenceItem(
            kind=f"experiment_{experiment_type}",
            description=(
                f"Executed {experiment_type} with seed={seed}, {successful} successful "
                f"and {failed} failed evaluations."
            ),
            symbolic_check=True if overall_status == VerificationStatus.CANDIDATE else None,
            numerical_trials=successful,
            counterexample=first_pred_failure,
            data={
                "exhaustive_python_checked": exhaustive_completed and overall_status == VerificationStatus.CANDIDATE,
                "seed": seed,
                "predicate_pass_rate": pred_rate,
            },
        )
    ]

    return ExperimentEngineResult(
        verification_status=overall_status,
        summary=summary,
        candidates=candidates,
        evidence=evidence,
        explanations=explanations,
        limitations=limitations,
    )
