//! Module H: reproducible mathematical experimentation.
//!
//! Native port of `backend/mathmind/engines/experiment.py`. Experiments are
//! driven by an explicit parameter grid, a deterministic seed, and a bounded
//! iteration budget, so the same configuration always produces the same
//! [`ExperimentRecord`]s and the same configuration fingerprint.
//!
//! Five modes are supported: symbolic sweeps, numerical evaluation, Monte
//! Carlo sampling, bounded exhaustive enumeration, and asymptotic scaling.
//! Observed patterns (constants, polynomials, linear recurrences, monotonicity,
//! alternating signs) are detected exactly, and least-squares fits rank the
//! usual growth classes approximately.
//!
//! Findings are represented by [`ExperimentalFinding`], whose status type
//! [`ExperimentalStatus`] deliberately has no `Verified` variant: an
//! experiment can never promote itself to a proof. The strongest status it can
//! report is `CANDIDATE`, and only for a completed bounded exhaustive check or
//! an exact symbolic identity.

use std::collections::{BTreeMap, BTreeSet};

use mathmind_core::MathMindError;
use mathmind_core::VerificationStatus;
use mathmind_core::expr::{BinaryOp, Expr, split_equation};
use mathmind_core::schemas::{CandidateResult, EvidenceItem, JsonMap};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{Signed, ToPrimitive, Zero};
use serde_json::{Value, json};

use crate::counterexample::SeededRng;
use crate::polynomial::Poly;
use crate::recursion::{compute_finite_differences, detect_linear_recurrence};
use crate::support::{eval_at, expr_symbols, json_map, structural_fingerprint};

/// Default seed used by [`ExperimentConfig::new`].
pub const DEFAULT_SEED: u64 = 20_261_215;

// ---------------------------------------------------------------------------
// Experiment types and parameter grids
// ---------------------------------------------------------------------------

/// Supported experiment modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExperimentType {
    /// Sweep a parameter grid and evaluate exactly.
    SymbolicSweep,
    /// Evaluate numerically (the exact value is still recorded).
    NumericalEval,
    /// Random sampling from the parameter grid.
    MonteCarlo,
    /// Enumerate the whole grid when it fits the budget.
    BoundedExhaustive,
    /// Evaluate along a primary parameter for scaling fits.
    AsymptoticScaling,
}

impl ExperimentType {
    /// Stable snake-case label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SymbolicSweep => "symbolic_sweep",
            Self::NumericalEval => "numerical_eval",
            Self::MonteCarlo => "monte_carlo",
            Self::BoundedExhaustive => "bounded_exhaustive",
            Self::AsymptoticScaling => "asymptotic_scaling",
        }
    }
}

/// Discrete parameter specification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParameterSpec {
    /// Explicit value list.
    List(Vec<BigRational>),
    /// Inclusive integer range with a positive step.
    IntegerRange {
        /// Lower bound.
        min: i64,
        /// Upper bound.
        max: i64,
        /// Positive step.
        step: u64,
    },
    /// Evenly spaced rational interval.
    RationalRange {
        /// Lower endpoint.
        min: BigRational,
        /// Upper endpoint.
        max: BigRational,
        /// Number of points (at least one).
        points: usize,
    },
}

impl ParameterSpec {
    /// Stable canonical rendering used in fingerprints.
    pub fn canonical(&self) -> String {
        match self {
            Self::List(values) => format!(
                "list[{}]",
                values
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::IntegerRange { min, max, step } => format!("int[{min},{max},{step}]"),
            Self::RationalRange { min, max, points } => {
                format!("rat[{min},{max},{points}]")
            }
        }
    }

    /// Expand into values, truncated to `max_points`.
    pub fn expand(&self, max_points: usize) -> (Vec<BigRational>, Value) {
        let cap = max_points.max(1);
        match self {
            Self::List(values) => {
                let truncated = values.len() > cap;
                let values: Vec<BigRational> = values.iter().take(cap).cloned().collect();
                (values, json!({"mode": "list", "truncated": truncated}))
            }
            Self::IntegerRange { min, max, step } => {
                let step = i128::from((*step).max(1));
                let span = if max >= min {
                    let distance = i128::from(*max) - i128::from(*min);
                    u64::try_from(distance / step + 1).unwrap_or(u64::MAX)
                } else {
                    0
                };
                let count = usize::try_from(span.min(cap as u64)).unwrap_or(cap);
                let values: Vec<BigRational> = (0..count)
                    .map(|index| {
                        let value =
                            i128::from(*min).saturating_add((index as i128).saturating_mul(step));
                        BigRational::from_integer(BigInt::from(i64::try_from(value).unwrap_or(
                            if value.is_negative() {
                                i64::MIN
                            } else {
                                i64::MAX
                            },
                        )))
                    })
                    .collect();
                (
                    values,
                    json!({
                        "mode": "int_range",
                        "min": min,
                        "max": max,
                        "step": step,
                        "truncated": span > cap as u64,
                    }),
                )
            }
            Self::RationalRange { min, max, points } => {
                let requested = (*points).max(1);
                let count = requested.min(cap);
                let values: Vec<BigRational> = if count <= 1 {
                    vec![min.clone()]
                } else {
                    let span = max - min;
                    let denominator = BigInt::from(count - 1);
                    (0..count)
                        .map(|index| {
                            min + &span * BigRational::new(BigInt::from(index), denominator.clone())
                        })
                        .collect()
                };
                (
                    values,
                    json!({
                        "mode": "rational_range",
                        "min": min.to_string(),
                        "max": max.to_string(),
                        "points": count,
                        "truncated": requested > cap,
                    }),
                )
            }
        }
    }
}

/// Expanded parameter grid together with sampling metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpandedParameter {
    /// Parameter name.
    pub name: String,
    /// Expanded values.
    pub values: Vec<BigRational>,
    /// Sampling metadata for reports.
    pub sampling: Value,
}

/// Expand one parameter specification.
pub fn expand_parameter(name: &str, spec: &ParameterSpec, max_points: usize) -> ExpandedParameter {
    let (values, sampling) = spec.expand(max_points);
    ExpandedParameter {
        name: name.to_owned(),
        values,
        sampling,
    }
}

/// Complete experiment configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExperimentConfig {
    /// Experiment mode.
    pub experiment_type: ExperimentType,
    /// Expression or equation source.
    pub expression: String,
    /// Parameter specifications (empty means inferred defaults).
    pub parameters: BTreeMap<String, ParameterSpec>,
    /// Optional predicate: a relational comparison (`=`, `==`, `!=`, `<`,
    /// `<=`, `>`, `>=`) between two exact expressions, or a bare expression
    /// whose truth means a non-zero exact value. The special symbol `result`
    /// is bound to the evaluated target value.
    pub predicate: Option<String>,
    /// Trial count for randomized/swept modes.
    pub trials: usize,
    /// Deterministic seed.
    pub seed: u64,
    /// Iteration budget.
    pub max_iterations: usize,
}

impl ExperimentConfig {
    /// Experiment over `expression` with default budget and inference.
    pub fn new(experiment_type: ExperimentType, expression: impl Into<String>) -> Self {
        Self {
            experiment_type,
            expression: expression.into(),
            parameters: BTreeMap::new(),
            predicate: None,
            trials: 100,
            seed: DEFAULT_SEED,
            max_iterations: 5000,
        }
    }

    /// Add or replace a parameter specification.
    pub fn with_parameter(mut self, name: &str, spec: ParameterSpec) -> Self {
        self.parameters.insert(name.to_owned(), spec);
        self
    }

    /// Attach a predicate.
    pub fn with_predicate(mut self, predicate: impl Into<String>) -> Self {
        self.predicate = Some(predicate.into());
        self
    }

    /// Override the seed.
    pub fn with_seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    /// Override the trial count.
    pub fn with_trials(mut self, trials: usize) -> Self {
        self.trials = trials;
        self
    }

    /// Override the iteration budget.
    pub fn with_max_iterations(mut self, max_iterations: usize) -> Self {
        self.max_iterations = max_iterations;
        self
    }
}

// ---------------------------------------------------------------------------
// Records and outcomes
// ---------------------------------------------------------------------------

/// Outcome of evaluating one parameter binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvaluationOutcome {
    /// The expression evaluated; the predicate result is attached when one
    /// was requested and decidable.
    Value {
        /// Exact value.
        value: BigRational,
        /// Predicate truth (non-zero), when available.
        predicate: Option<bool>,
    },
    /// The expression was undefined at this point (division by zero, ...).
    Undefined {
        /// Human-readable reason.
        reason: String,
    },
    /// Evaluation failed for another reason.
    Failed {
        /// Human-readable reason.
        reason: String,
    },
}

/// One structured evaluation record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExperimentRecord {
    /// Zero-based evaluation index.
    pub index: usize,
    /// Exact parameter binding.
    pub parameters: BTreeMap<String, BigRational>,
    /// Evaluation outcome.
    pub outcome: EvaluationOutcome,
}

impl ExperimentRecord {
    /// Exact value, when evaluation succeeded.
    pub fn value(&self) -> Option<&BigRational> {
        match &self.outcome {
            EvaluationOutcome::Value { value, .. } => Some(value),
            _ => None,
        }
    }

    /// Predicate outcome, when available.
    pub fn predicate(&self) -> Option<bool> {
        match &self.outcome {
            EvaluationOutcome::Value { predicate, .. } => *predicate,
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Asymptotic scaling
// ---------------------------------------------------------------------------

/// Growth classes considered by [`fit_asymptotic_models`], simplest first.
pub const GROWTH_MODELS: [&str; 6] = ["O(1)", "O(log n)", "O(n)", "O(n log n)", "O(n^2)", "O(2^n)"];

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f64>() / values.len() as f64
}

/// Least-squares scaling fit against the standard complexity classes.
///
/// `R^2` values are approximate (floating point) and are always labelled as
/// such; ties are broken in favour of the simpler model. A negative slope
/// penalizes non-constant growth models.
pub fn fit_asymptotic_models(sample_sizes: &[f64], measured_values: &[f64]) -> AsymptoticFit {
    let length = sample_sizes.len().min(measured_values.len());
    let sizes: Vec<f64> = sample_sizes[..length].to_vec();
    let values: Vec<f64> = measured_values[..length].to_vec();
    let mut r2_by_model: BTreeMap<String, Option<f64>> = BTreeMap::new();
    if length == 0 {
        for model in GROWTH_MODELS {
            r2_by_model.insert(model.to_owned(), None);
        }
        return AsymptoticFit {
            best_model: "O(1)".to_owned(),
            best_r2: 0.0,
            r2_by_model,
            sample_sizes: sizes,
            measured_values: values,
        };
    }
    let y_mean = mean(&values);
    let ss_tot: f64 = values.iter().map(|value| (value - y_mean).powi(2)).sum();
    if ss_tot <= 1e-18 {
        for model in GROWTH_MODELS {
            r2_by_model.insert(
                model.to_owned(),
                Some(if model == "O(1)" { 1.0 } else { 0.0 }),
            );
        }
        return AsymptoticFit {
            best_model: "O(1)".to_owned(),
            best_r2: 1.0,
            r2_by_model,
            sample_sizes: sizes,
            measured_values: values,
        };
    }
    let safe: Vec<f64> = sizes.iter().map(|size| size.max(2.0)).collect();
    let models: [(&str, Option<Vec<f64>>); 6] = [
        ("O(1)", Some(vec![1.0; length])),
        (
            "O(log n)",
            Some(safe.iter().map(|size| size.log2()).collect()),
        ),
        ("O(n)", Some(sizes.clone())),
        (
            "O(n log n)",
            Some(
                sizes
                    .iter()
                    .zip(&safe)
                    .map(|(size, safe)| size * safe.log2())
                    .collect(),
            ),
        ),
        (
            "O(n^2)",
            Some(sizes.iter().map(|size| size * size).collect()),
        ),
        (
            "O(2^n)",
            if sizes.iter().copied().fold(f64::NEG_INFINITY, f64::max) <= 500.0 {
                Some(sizes.iter().map(|size| 2f64.powf(*size)).collect())
            } else {
                None
            },
        ),
    ];
    let mut best_name = "O(1)";
    let mut best_r2 = -1e9f64;
    for (name, basis) in models {
        let Some(basis) = basis.filter(|basis| basis.iter().all(|value| value.is_finite())) else {
            r2_by_model.insert(name.to_owned(), None);
            continue;
        };
        if name == "O(1)" {
            r2_by_model.insert(name.to_owned(), Some(0.0));
            if 0.0 > best_r2 + 1e-6 {
                best_r2 = 0.0;
                best_name = name;
            }
            continue;
        }
        let basis_mean = mean(&basis);
        let denominator: f64 = basis.iter().map(|value| (value - basis_mean).powi(2)).sum();
        if denominator <= 1e-18 {
            r2_by_model.insert(name.to_owned(), Some(0.0));
            continue;
        }
        let covariance: f64 = basis
            .iter()
            .zip(&values)
            .map(|(basis, value)| (basis - basis_mean) * (value - y_mean))
            .sum();
        let slope = covariance / denominator;
        let intercept = y_mean - slope * basis_mean;
        let residual: f64 = basis
            .iter()
            .zip(&values)
            .map(|(basis, value)| (value - (slope * basis + intercept)).powi(2))
            .sum();
        let mut raw = 1.0 - residual / ss_tot;
        if slope < -1e-12 {
            raw = raw.min(-1.0);
        }
        let r2 = raw.clamp(-1.0, 1.0);
        r2_by_model.insert(name.to_owned(), Some(r2));
        if r2 > best_r2 + 1e-6 {
            best_r2 = r2;
            best_name = name;
        }
    }
    AsymptoticFit {
        best_model: best_name.to_owned(),
        best_r2,
        r2_by_model,
        sample_sizes: sizes,
        measured_values: values,
    }
}

/// Least-squares scaling fit against standard complexity classes.
#[derive(Clone, Debug, PartialEq)]
pub struct AsymptoticFit {
    /// Best-fitting model name.
    pub best_model: String,
    /// Its approximate `R^2`.
    pub best_r2: f64,
    /// Approximate `R^2` per model (`None` when the basis is unusable).
    pub r2_by_model: BTreeMap<String, Option<f64>>,
    /// Sample sizes.
    pub sample_sizes: Vec<f64>,
    /// Measured values.
    pub measured_values: Vec<f64>,
}

// ---------------------------------------------------------------------------
// Exact pattern detection
// ---------------------------------------------------------------------------

/// Patterns detected exactly on a sequence of values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetectedPattern {
    /// Every value is the same constant.
    Constant(BigRational),
    /// Polynomial closed form from finite differences.
    Polynomial {
        /// Degree.
        degree: usize,
        /// Closed form `a(n) = ...`.
        closed_form: String,
    },
    /// Constant-coefficient linear recurrence.
    LinearRecurrence {
        /// Order.
        order: usize,
        /// Coefficients.
        coefficients: Vec<BigRational>,
    },
    /// Strictly increasing.
    MonotoneIncreasing,
    /// Strictly decreasing.
    MonotoneDecreasing,
    /// Non-zero terms alternate in sign.
    AlternatingSign,
    /// Nothing was detected.
    NoPattern,
}

impl DetectedPattern {
    /// Stable label.
    pub fn label(&self) -> String {
        match self {
            Self::Constant(_) => "constant".to_owned(),
            Self::Polynomial { .. } => "polynomial".to_owned(),
            Self::LinearRecurrence { .. } => "linear_recurrence".to_owned(),
            Self::MonotoneIncreasing => "monotone_increasing".to_owned(),
            Self::MonotoneDecreasing => "monotone_decreasing".to_owned(),
            Self::AlternatingSign => "alternating_sign".to_owned(),
            Self::NoPattern => "no_pattern".to_owned(),
        }
    }
}

/// Detect exact patterns in `values`.
pub fn detect_patterns(values: &[BigRational]) -> Vec<DetectedPattern> {
    if values.is_empty() {
        return vec![DetectedPattern::NoPattern];
    }
    let mut patterns = Vec::new();
    if values.windows(2).all(|pair| pair[0] == pair[1]) {
        patterns.push(DetectedPattern::Constant(values[0].clone()));
    }
    if let Some(differences) = compute_finite_differences(values, 6)
        && let Some(closed_form) = differences.polynomial_closed_form.clone()
    {
        patterns.push(DetectedPattern::Polynomial {
            degree: differences.degree.unwrap_or(0),
            closed_form,
        });
    }
    if values.len() >= 4
        && let Some(recurrence) = detect_linear_recurrence(values, 4)
        && recurrence.order * 2 <= values.len()
    {
        patterns.push(DetectedPattern::LinearRecurrence {
            order: recurrence.order,
            coefficients: recurrence.coefficients,
        });
    }
    if values.len() >= 2 {
        if values.windows(2).all(|pair| pair[0] < pair[1]) {
            patterns.push(DetectedPattern::MonotoneIncreasing);
        }
        if values.windows(2).all(|pair| pair[0] > pair[1]) {
            patterns.push(DetectedPattern::MonotoneDecreasing);
        }
    }
    let non_zero: Vec<&BigRational> = values.iter().filter(|value| !value.is_zero()).collect();
    if non_zero.len() >= 3
        && non_zero
            .windows(2)
            .all(|pair| pair[0].is_positive() != pair[1].is_positive())
    {
        patterns.push(DetectedPattern::AlternatingSign);
    }
    if patterns.is_empty() {
        patterns.push(DetectedPattern::NoPattern);
    }
    patterns
}

// ---------------------------------------------------------------------------
// Findings (never auto-promoted)
// ---------------------------------------------------------------------------

/// Epistemic status of an experimental finding.
///
/// This enum intentionally has no `Verified` variant: findings can only be
/// `Experimental` or `Candidate`, so no code path in this engine can promote
/// an empirical observation to a proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExperimentalStatus {
    /// Raw empirical observation.
    Experimental,
    /// Supported by a completed bounded exhaustive check or exact identity.
    Candidate,
}

impl ExperimentalStatus {
    /// Stable label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Experimental => "EXPERIMENTAL",
            Self::Candidate => "CANDIDATE",
        }
    }

    /// Corresponding core status.
    pub const fn verification_status(self) -> VerificationStatus {
        match self {
            Self::Experimental => VerificationStatus::Experimental,
            Self::Candidate => VerificationStatus::Candidate,
        }
    }
}

/// Structured experimental finding with a non-promotable status.
#[derive(Clone, Debug, PartialEq)]
pub struct ExperimentalFinding {
    /// Stable identifier.
    pub id: String,
    /// Short title.
    pub title: String,
    /// Claimed statement.
    pub statement: String,
    /// Canonical form.
    pub canonical_form: String,
    /// Status (never `VERIFIED`).
    pub status: ExperimentalStatus,
    /// Ranking score.
    pub score: f64,
    /// Conditions under which the observation held.
    pub holding_conditions: Vec<String>,
    /// Structured metadata.
    pub metadata: JsonMap,
}

impl ExperimentalFinding {
    /// Convert to the shared candidate DTO (status capped at `CANDIDATE`).
    pub fn to_candidate(&self) -> CandidateResult {
        CandidateResult {
            id: self.id.clone(),
            title: self.title.clone(),
            domain: "experiment".to_owned(),
            expression: self.statement.clone(),
            canonical_form: self.canonical_form.clone(),
            score: self.score,
            verification_status: self.status.verification_status(),
            holding_conditions: self.holding_conditions.clone(),
            formalizable_lean: None,
            metadata: self.metadata.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// Summary and result
// ---------------------------------------------------------------------------

/// Structured summary of one experiment run.
#[derive(Clone, Debug, PartialEq)]
pub struct ExperimentSummary {
    /// Experiment mode.
    pub experiment_type: ExperimentType,
    /// Seed used.
    pub seed: u64,
    /// Number of bindings evaluated.
    pub total_evaluations: usize,
    /// Successful evaluations.
    pub successful_evaluations: usize,
    /// Failed evaluations.
    pub failed_evaluations: usize,
    /// Undefined evaluations.
    pub undefined_evaluations: usize,
    /// Whether the parameter grid was fully enumerated.
    pub exhaustive_completed: bool,
    /// Exact mean of numeric values.
    pub numeric_mean: Option<BigRational>,
    /// Exact minimum.
    pub numeric_min: Option<BigRational>,
    /// Exact maximum.
    pub numeric_max: Option<BigRational>,
    /// Approximate standard deviation.
    pub numeric_std: Option<f64>,
    /// Number of equation evaluations equal to zero.
    pub equation_hold_count: Option<usize>,
    /// Predicate passes.
    pub predicate_pass_count: Option<usize>,
    /// Predicate failures.
    pub predicate_fail_count: Option<usize>,
    /// Predicate pass rate (approximate ratio).
    pub predicate_pass_rate: Option<f64>,
    /// First binding where the predicate failed.
    pub first_predicate_failure: Option<BTreeMap<String, BigRational>>,
    /// Approximate value-scaling fit.
    pub value_scaling: Option<AsymptoticFit>,
    /// Runtime scaling is not measured: wall-clock data would break
    /// reproducibility, so it is always `None` in this port.
    pub runtime_scaling: Option<AsymptoticFit>,
    /// Exact patterns detected on the value sequence.
    pub detected_patterns: Vec<DetectedPattern>,
    /// First records kept for inspection.
    pub sample_records: Vec<ExperimentRecord>,
}

/// Complete output of [`run_experiment`].
#[derive(Clone, Debug, PartialEq)]
pub struct ExperimentResult {
    /// Aggregate status (`EXPERIMENTAL` or `CANDIDATE` only).
    pub verification_status: VerificationStatus,
    /// Structured summary.
    pub summary: ExperimentSummary,
    /// Every evaluation record.
    pub records: Vec<ExperimentRecord>,
    /// Findings (never `VERIFIED`).
    pub findings: Vec<ExperimentalFinding>,
    /// Supporting evidence.
    pub evidence: Vec<EvidenceItem>,
    /// Explanations.
    pub explanations: Vec<String>,
    /// Limitations.
    pub limitations: Vec<String>,
    /// Reproducibility fingerprint of the configuration.
    pub fingerprint: String,
}

impl ExperimentResult {
    /// Candidate DTOs derived from the findings.
    pub fn candidates(&self) -> Vec<CandidateResult> {
        self.findings
            .iter()
            .map(ExperimentalFinding::to_candidate)
            .collect()
    }

    /// Look up a finding by id.
    pub fn finding(&self, id: &str) -> Option<&ExperimentalFinding> {
        self.findings.iter().find(|finding| finding.id == id)
    }

    /// Same configuration fingerprint and identical records.
    pub fn is_reproducible_with(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint && self.records == other.records
    }
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

/// Reproducibility fingerprint of an experiment configuration.
pub fn experiment_fingerprint(config: &ExperimentConfig) -> String {
    let parameters: Vec<String> = config
        .parameters
        .iter()
        .map(|(name, spec)| format!("{name}={}", spec.canonical()))
        .collect();
    structural_fingerprint(
        &format!(
            "{}|{}|{}|{}|{}|{}|{}",
            config.experiment_type.as_str(),
            config.expression,
            parameters.join(";"),
            config.predicate.clone().unwrap_or_default(),
            config.trials,
            config.seed,
            config.max_iterations
        ),
        "experiment",
    )
}

/// Relational operator supported inside an experiment predicate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PredicateOp {
    /// `=` / `==`
    Eq,
    /// `!=`
    Ne,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
}

impl PredicateOp {
    fn apply(self, lhs: &BigRational, rhs: &BigRational) -> bool {
        match self {
            Self::Eq => lhs == rhs,
            Self::Ne => lhs != rhs,
            Self::Lt => lhs < rhs,
            Self::Le => lhs <= rhs,
            Self::Gt => lhs > rhs,
            Self::Ge => lhs >= rhs,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }
}

/// Parsed experiment predicate.
///
/// A bare expression `p` is normalized to `p != 0`, matching the historical
/// "truth means a non-zero exact value" contract. Relational predicates
/// compare two exact expressions and support the same operators as the
/// Python engine: `=`, `==`, `!=`, `<`, `<=`, `>`, `>=`.
#[derive(Clone, Debug)]
struct Predicate {
    lhs: Expr,
    rhs: Expr,
    op: PredicateOp,
}

impl Predicate {
    /// Parse a predicate string.
    ///
    /// Only a single top-level relational operator is accepted; nested
    /// comparisons (for example `0 < n < 5`) are rejected as ambiguous.
    fn parse(text: &str) -> Result<Self, MathMindError> {
        let (lhs_text, op, rhs_text) = split_relational(text)?;
        let lhs: Expr = lhs_text.trim().parse()?;
        let (rhs, op) = match rhs_text {
            Some(rhs_text) => (rhs_text.trim().parse()?, op),
            // A bare expression keeps its historical truthiness: non-zero.
            None => (Expr::int(0), PredicateOp::Ne),
        };
        Ok(Self { lhs, rhs, op })
    }

    /// Free symbols that must be sampled as parameters.
    ///
    /// `result` is excluded: it is bound from the evaluated target, exactly
    /// like the Python engine's `pred_row["result"]`.
    fn parameter_symbols(&self) -> BTreeSet<String> {
        let mut symbols = expr_symbols(&self.lhs);
        symbols.extend(expr_symbols(&self.rhs));
        symbols.remove("result");
        symbols
    }

    /// Evaluate the comparison at one exact point; `None` when a side is
    /// undefined (division by zero, unbound symbol, ...).
    fn evaluate(&self, bindings: &BTreeMap<String, BigRational>) -> Option<bool> {
        let lhs = eval_at(&self.lhs, bindings)?;
        let rhs = eval_at(&self.rhs, bindings)?;
        Some(self.op.apply(&lhs, &rhs))
    }
}

/// Split `text` on its single top-level relational operator.
///
/// Returns `(lhs, op, Some(rhs))` when a comparison is present and
/// `(text, Ne, None)` for a bare expression.
fn split_relational(text: &str) -> Result<(&str, PredicateOp, Option<&str>), MathMindError> {
    let chars: Vec<char> = text.chars().collect();
    let mut depth = 0i64;
    let mut found: Option<(usize, usize, PredicateOp)> = None;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            '<' | '>' | '=' | '!' if depth == 0 => {
                let next = chars.get(index + 1).copied();
                let (op, width) = match (ch, next) {
                    ('<', Some('=')) => (PredicateOp::Le, 2),
                    ('>', Some('=')) => (PredicateOp::Ge, 2),
                    ('!', Some('=')) => (PredicateOp::Ne, 2),
                    ('=', Some('=')) => (PredicateOp::Eq, 2),
                    ('<', _) => (PredicateOp::Lt, 1),
                    ('>', _) => (PredicateOp::Gt, 1),
                    ('=', _) => (PredicateOp::Eq, 1),
                    // A bare '!' is postfix factorial, not a comparison.
                    _ => {
                        index += 1;
                        continue;
                    }
                };
                if found.is_some() {
                    return Err(MathMindError::unsupported_notation_at(
                        "Predicate contains more than one relational operator",
                        Some(op.as_str().to_owned()),
                        Some(index),
                    ));
                }
                found = Some((index, width, op));
                index += width;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    let Some((start, width, op)) = found else {
        return Ok((text, PredicateOp::Ne, None));
    };
    let byte = |position: usize| {
        text.chars()
            .take(position)
            .map(char::len_utf8)
            .sum::<usize>()
    };
    let lhs = &text[..byte(start)];
    let rhs = &text[byte(start + width)..];
    if lhs.trim().is_empty() || rhs.trim().is_empty() {
        return Err(MathMindError::unsupported_notation(
            "Relational predicate requires an expression on both sides",
        ));
    }
    Ok((lhs, op, Some(rhs)))
}

fn infer_default_parameters(
    target: &Expr,
    predicate: Option<&Predicate>,
) -> BTreeMap<String, ParameterSpec> {
    let mut symbols: BTreeSet<String> = expr_symbols(target);
    if let Some(predicate) = predicate {
        symbols.extend(predicate.parameter_symbols());
    }
    symbols
        .into_iter()
        .map(|name| {
            let spec = if matches!(name.as_str(), "n" | "k" | "m" | "i" | "j" | "p" | "q") {
                ParameterSpec::IntegerRange {
                    min: 1,
                    max: 10,
                    step: 1,
                }
            } else {
                ParameterSpec::IntegerRange {
                    min: -5,
                    max: 5,
                    step: 1,
                }
            };
            (name, spec)
        })
        .collect()
}

fn cartesian(grids: &[Vec<BigRational>], limit: usize) -> (Vec<Vec<BigRational>>, bool) {
    if grids.is_empty() {
        return (vec![Vec::new()], true);
    }
    let mut result: Vec<Vec<BigRational>> = vec![Vec::new()];
    let mut complete = true;
    for grid in grids {
        let mut next = Vec::new();
        'build: for prefix in &result {
            for value in grid {
                if next.len() >= limit {
                    complete = false;
                    break 'build;
                }
                let mut row = prefix.clone();
                row.push(value.clone());
                next.push(row);
            }
        }
        result = next;
        if !complete {
            break;
        }
    }
    (result, complete)
}

fn binding_rows(
    names: &[String],
    rows: Vec<Vec<BigRational>>,
) -> Vec<BTreeMap<String, BigRational>> {
    rows.into_iter()
        .map(|row| names.iter().cloned().zip(row).collect())
        .collect()
}

fn build_bindings(
    config: &ExperimentConfig,
    expanded: &BTreeMap<String, ExpandedParameter>,
    rng: &mut SeededRng,
) -> (Vec<BTreeMap<String, BigRational>>, bool, Vec<f64>) {
    let names: Vec<String> = expanded.keys().cloned().collect();
    let budget = config.max_iterations.max(1);
    if names.is_empty() {
        return (vec![BTreeMap::new()], true, Vec::new());
    }
    match config.experiment_type {
        ExperimentType::AsymptoticScaling => {
            let primary = if expanded.contains_key("n") {
                "n".to_owned()
            } else {
                names[0].clone()
            };
            let mut sizes = expanded[&primary].values.clone();
            if sizes.len() < 3 {
                sizes = [4i64, 8, 16, 32, 64, 128, 256]
                    .iter()
                    .map(|value| BigRational::from_integer(BigInt::from(*value)))
                    .collect();
            }
            sizes.truncate(budget);
            let scaling_sizes: Vec<f64> = sizes.iter().filter_map(ToPrimitive::to_f64).collect();
            let bindings: Vec<BTreeMap<String, BigRational>> = sizes
                .iter()
                .map(|size| {
                    let mut row: BTreeMap<String, BigRational> = names
                        .iter()
                        .map(|name| {
                            (
                                name.clone(),
                                expanded[name]
                                    .values
                                    .first()
                                    .cloned()
                                    .unwrap_or_else(BigRational::zero),
                            )
                        })
                        .collect();
                    row.insert(primary.clone(), size.clone());
                    row
                })
                .collect();
            (bindings, true, scaling_sizes)
        }
        ExperimentType::MonteCarlo => {
            let draws = config.trials.min(budget);
            let bindings: Vec<BTreeMap<String, BigRational>> = (0..draws)
                .map(|_| {
                    names
                        .iter()
                        .map(|name| {
                            (
                                name.clone(),
                                rng.choose(&expanded[name].values)
                                    .cloned()
                                    .unwrap_or_else(BigRational::zero),
                            )
                        })
                        .collect()
                })
                .collect();
            (bindings, false, Vec::new())
        }
        ExperimentType::BoundedExhaustive => {
            let grids: Vec<Vec<BigRational>> = names
                .iter()
                .map(|name| expanded[name].values.clone())
                .collect();
            let (rows, complete) = cartesian(&grids, budget);
            (binding_rows(&names, rows), complete, Vec::new())
        }
        ExperimentType::SymbolicSweep | ExperimentType::NumericalEval => {
            let cap = budget.min(config.trials.max(200));
            let grids: Vec<Vec<BigRational>> = names
                .iter()
                .map(|name| expanded[name].values.clone())
                .collect();
            let (rows, complete) = cartesian(&grids, cap);
            (binding_rows(&names, rows), complete, Vec::new())
        }
    }
}

fn evaluate_bindings(
    target: &Expr,
    predicate: Option<&Predicate>,
    bindings: &[BTreeMap<String, BigRational>],
) -> Vec<ExperimentRecord> {
    bindings
        .iter()
        .enumerate()
        .map(|(index, parameters)| {
            let outcome = match eval_at(target, parameters) {
                Some(value) => {
                    let mut point = parameters.clone();
                    // The Python engine exposes the evaluated target as
                    // `result` to the predicate; an explicit binding wins.
                    point.entry("result".to_owned()).or_insert(value.clone());
                    let predicate_result =
                        predicate.and_then(|predicate| predicate.evaluate(&point));
                    EvaluationOutcome::Value {
                        value,
                        predicate: predicate_result,
                    }
                }
                None => EvaluationOutcome::Undefined {
                    reason: "expression undefined at this point".to_owned(),
                },
            };
            ExperimentRecord {
                index,
                parameters: parameters.clone(),
                outcome,
            }
        })
        .collect()
}

fn exact_mean(values: &[BigRational]) -> Option<BigRational> {
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<BigRational>() / BigRational::from_integer(BigInt::from(values.len())))
}

fn approximate_std(values: &[BigRational], mean: &BigRational) -> Option<f64> {
    let mean = mean.to_f64()?;
    let converted: Vec<f64> = values.iter().filter_map(ToPrimitive::to_f64).collect();
    if converted.is_empty() {
        return None;
    }
    let count = converted.len() as f64;
    let variance: f64 = converted
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / count;
    Some(variance.sqrt())
}

fn build_summary(
    config: &ExperimentConfig,
    records: &[ExperimentRecord],
    exhaustive_completed: bool,
    scaling_sizes: &[f64],
    is_equation: bool,
) -> ExperimentSummary {
    let values: Vec<BigRational> = records
        .iter()
        .filter_map(|record| record.value().cloned())
        .collect();
    let numeric_mean = exact_mean(&values);
    let numeric_min = values.iter().min().cloned();
    let numeric_max = values.iter().max().cloned();
    let numeric_std = numeric_mean
        .as_ref()
        .and_then(|mean| approximate_std(&values, mean));
    let equation_hold_count = if is_equation {
        Some(values.iter().filter(|value| value.is_zero()).count())
    } else {
        None
    };
    let predicate_results: Vec<bool> = records
        .iter()
        .filter_map(ExperimentRecord::predicate)
        .collect();
    let predicate_pass_count = if predicate_results.is_empty() {
        None
    } else {
        Some(predicate_results.iter().filter(|value| **value).count())
    };
    let predicate_fail_count =
        predicate_pass_count.map(|pass| predicate_results.len().saturating_sub(pass));
    let predicate_pass_rate =
        predicate_pass_count.map(|pass| pass as f64 / predicate_results.len().max(1) as f64);
    let first_predicate_failure = records
        .iter()
        .find(|record| record.predicate() == Some(false))
        .map(|record| record.parameters.clone());
    let value_scaling = if config.experiment_type == ExperimentType::AsymptoticScaling {
        let pairs: Vec<(f64, f64)> = records
            .iter()
            .zip(scaling_sizes)
            .filter_map(|(record, size)| {
                record
                    .value()
                    .and_then(ToPrimitive::to_f64)
                    .map(|value| (*size, value))
            })
            .collect();
        if pairs.len() >= 3 {
            let sizes: Vec<f64> = pairs.iter().map(|(size, _)| *size).collect();
            let measured: Vec<f64> = pairs.iter().map(|(_, value)| *value).collect();
            Some(fit_asymptotic_models(&sizes, &measured))
        } else {
            None
        }
    } else {
        None
    };
    let detected_patterns = detect_patterns(&values);
    let sample_records = records.iter().take(25).cloned().collect();
    let successful_evaluations = values.len();
    let undefined_evaluations = records
        .iter()
        .filter(|record| matches!(record.outcome, EvaluationOutcome::Undefined { .. }))
        .count();
    let failed_evaluations = records
        .len()
        .saturating_sub(successful_evaluations + undefined_evaluations);
    ExperimentSummary {
        experiment_type: config.experiment_type,
        seed: config.seed,
        total_evaluations: records.len(),
        successful_evaluations,
        failed_evaluations,
        undefined_evaluations,
        exhaustive_completed,
        numeric_mean,
        numeric_min,
        numeric_max,
        numeric_std,
        equation_hold_count,
        predicate_pass_count,
        predicate_fail_count,
        predicate_pass_rate,
        first_predicate_failure,
        value_scaling,
        runtime_scaling: None,
        detected_patterns,
        sample_records,
    }
}

// A private constructor for the many-field `ExperimentalFinding` DTO.
#[allow(clippy::too_many_arguments)]
fn finding(
    id: &str,
    title: &str,
    statement: &str,
    canonical_form: &str,
    status: ExperimentalStatus,
    score: f64,
    holding_conditions: Vec<String>,
    metadata: JsonMap,
) -> ExperimentalFinding {
    ExperimentalFinding {
        id: id.to_owned(),
        title: title.to_owned(),
        statement: statement.to_owned(),
        canonical_form: canonical_form.to_owned(),
        status,
        score,
        holding_conditions,
        metadata,
    }
}

fn build_findings(
    config: &ExperimentConfig,
    summary: &ExperimentSummary,
    target: &Expr,
    is_equation: bool,
) -> Vec<ExperimentalFinding> {
    let mut findings = Vec::new();
    let successful = summary.successful_evaluations;

    if is_equation
        && successful > 0
        && summary.equation_hold_count == Some(successful)
        && summary.failed_evaluations == 0
        && summary.undefined_evaluations == 0
    {
        let symbolic_zero = Poly::from_expr_auto(target).is_some_and(|poly| poly.is_zero());
        let status = if symbolic_zero
            || (config.experiment_type == ExperimentType::BoundedExhaustive
                && summary.exhaustive_completed)
        {
            ExperimentalStatus::Candidate
        } else {
            ExperimentalStatus::Experimental
        };
        findings.push(finding(
            "empirical_equation_identity",
            "Observed Equation Identity",
            &config.expression,
            &target.to_string(),
            status,
            if status == ExperimentalStatus::Candidate {
                0.92
            } else {
                0.75
            },
            vec![format!("verified over {successful} samples")],
            json_map([
                ("exhaustive_checked", json!(summary.exhaustive_completed)),
                ("symbolic_zero", json!(symbolic_zero)),
            ]),
        ));
    }

    if let (Some(pass), Some(fail), Some(rate)) = (
        summary.predicate_pass_count,
        summary.predicate_fail_count,
        summary.predicate_pass_rate,
    ) {
        let status = if fail == 0
            && config.experiment_type == ExperimentType::BoundedExhaustive
            && summary.exhaustive_completed
        {
            ExperimentalStatus::Candidate
        } else {
            ExperimentalStatus::Experimental
        };
        let predicate = config.predicate.clone().unwrap_or_default();
        findings.push(finding(
            "predicate_conjecture",
            "Predicate Hypothesis",
            &predicate,
            &predicate,
            status,
            0.4 + 0.55 * rate,
            vec![format!("pass_rate={rate:.6} ({pass}/{})", pass + fail)],
            json_map([(
                "first_failure",
                json!(summary.first_predicate_failure.as_ref().map(|binding| {
                    binding
                        .iter()
                        .map(|(name, value)| format!("{name}={value}"))
                        .collect::<Vec<_>>()
                })),
            )]),
        ));
    }

    if !is_equation
        && let Some(minimum) = &summary.numeric_min
        && minimum >= &BigRational::zero()
    {
        findings.push(finding(
            "nonnegativity_conjecture",
            "Empirical Non-Negativity Conjecture",
            &format!("({}) >= 0", config.expression),
            &format!("({target}) >= 0"),
            ExperimentalStatus::Experimental,
            0.70,
            vec![format!("observed min={minimum} over {successful} samples")],
            json_map([("minimum", json!(minimum.to_string()))]),
        ));
    }

    if let (Some(minimum), Some(maximum)) = (&summary.numeric_min, &summary.numeric_max)
        && minimum == maximum
        && successful > 0
    {
        findings.push(finding(
            "constant_value_conjecture",
            "Empirical Constant Conjecture",
            &format!("{} = {minimum}", config.expression),
            &target.to_string(),
            ExperimentalStatus::Experimental,
            0.82,
            vec![format!("constant across {successful} samples")],
            json_map([("value", json!(minimum.to_string()))]),
        ));
    }

    if let Some(fit) = &summary.value_scaling {
        findings.push(finding(
            "asymptotic_value_scaling",
            &format!("Asymptotic Growth {}", fit.best_model),
            &format!("{} = {}", config.expression, fit.best_model),
            &fit.best_model,
            ExperimentalStatus::Experimental,
            fit.best_r2.clamp(0.1, 0.95),
            vec![format!("R^2 = {}", fit.best_r2)],
            json_map([
                ("best_model", json!(fit.best_model)),
                ("best_r2", json!(fit.best_r2)),
            ]),
        ));
    }

    for pattern in &summary.detected_patterns {
        match pattern {
            DetectedPattern::LinearRecurrence {
                order,
                coefficients,
            } => {
                findings.push(finding(
                    "empirical_linear_recurrence",
                    &format!("Empirical Order-{order} Linear Recurrence"),
                    &format!(
                        "a(n) = {}",
                        coefficients
                            .iter()
                            .enumerate()
                            .map(|(index, coefficient)| format!(
                                "({coefficient})*a(n - {})",
                                index + 1
                            ))
                            .collect::<Vec<_>>()
                            .join(" + ")
                    ),
                    &coefficients
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                    ExperimentalStatus::Experimental,
                    0.72,
                    vec![format!("fitted over {successful} samples")],
                    json_map([("order", json!(order))]),
                ));
            }
            DetectedPattern::Polynomial {
                degree,
                closed_form,
            } if *degree > 0 => {
                findings.push(finding(
                    "empirical_polynomial_form",
                    &format!("Empirical Degree-{degree} Polynomial"),
                    &format!("a(n) = {closed_form}"),
                    closed_form,
                    ExperimentalStatus::Experimental,
                    0.74,
                    vec![format!("verified over {successful} samples")],
                    json_map([("degree", json!(degree))]),
                ));
            }
            _ => {}
        }
    }

    findings
}

/// Run a reproducible experiment and summarize it.
///
/// The same [`ExperimentConfig`] always yields the same records and
/// fingerprint. Statuses never exceed `CANDIDATE`.
pub fn run_experiment(config: &ExperimentConfig) -> Result<ExperimentResult, MathMindError> {
    let (lhs_text, rhs_text) = split_equation(&config.expression)?;
    let lhs: Expr = lhs_text.parse()?;
    let rhs: Option<Expr> = match rhs_text {
        Some(text) => Some(text.parse()?),
        None => None,
    };
    let is_equation = rhs.is_some();
    let target = match &rhs {
        Some(rhs) => Expr::binary(BinaryOp::Sub, lhs, rhs.clone()),
        None => lhs,
    };
    let predicate: Option<Predicate> = match config.predicate.as_deref() {
        Some(text) if !text.trim().is_empty() => Some(Predicate::parse(text)?),
        _ => None,
    };

    let budget = config.max_iterations.max(1);
    let raw_parameters = if config.parameters.is_empty() {
        infer_default_parameters(&target, predicate.as_ref())
    } else {
        config.parameters.clone()
    };
    let expanded: BTreeMap<String, ExpandedParameter> = raw_parameters
        .iter()
        .map(|(name, spec)| (name.clone(), expand_parameter(name, spec, budget)))
        .collect();

    let fingerprint = experiment_fingerprint(config);
    let mut rng = SeededRng::new(config.seed);
    // A parameter grid truncated by the per-spec point budget means the sweep
    // is not exhaustive, even when the Cartesian product itself fits.
    let sampling_truncated = expanded.values().any(|parameter| {
        parameter
            .sampling
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    });
    let (bindings, exhaustive_completed, scaling_sizes) =
        build_bindings(config, &expanded, &mut rng);
    let exhaustive_completed = exhaustive_completed && !sampling_truncated;
    let records = evaluate_bindings(&target, predicate.as_ref(), &bindings);
    let summary = build_summary(
        config,
        &records,
        exhaustive_completed,
        &scaling_sizes,
        is_equation,
    );
    let findings = build_findings(config, &summary, &target, is_equation);

    let overall_status = if findings
        .iter()
        .any(|finding| finding.status == ExperimentalStatus::Candidate)
    {
        VerificationStatus::Candidate
    } else {
        VerificationStatus::Experimental
    };

    let mut explanations = vec![format!(
        "Ran {} over {} bindings ({} successful, {} failed, {} undefined); exhaustive={}.",
        config.experiment_type.as_str(),
        summary.total_evaluations,
        summary.successful_evaluations,
        summary.failed_evaluations,
        summary.undefined_evaluations,
        summary.exhaustive_completed
    )];
    explanations.push(format!(
        "Detected patterns: {:?}.",
        summary
            .detected_patterns
            .iter()
            .map(DetectedPattern::label)
            .collect::<Vec<_>>()
    ));
    if !findings.is_empty() {
        explanations.push(format!(
            "Recorded {} finding(s): {}.",
            findings.len(),
            findings
                .iter()
                .map(|finding| format!("{} ({})", finding.id, finding.status.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let mut limitations = vec![
        "Empirical/finite checks cannot establish universal formal proof without Lean 4 verification."
            .to_owned(),
    ];
    if !summary.exhaustive_completed {
        limitations.push("Parameter grid was truncated to the iteration budget.".to_owned());
    }
    limitations.push(
        "Runtime scaling is not measured: wall-clock data would break reproducibility.".to_owned(),
    );
    if predicate.is_some() && summary.predicate_pass_count.is_none() {
        limitations.push("Predicate could not be evaluated on any sample.".to_owned());
    }

    let evidence = vec![EvidenceItem {
        kind: format!("experiment_{}", config.experiment_type.as_str()),
        description: format!(
            "Executed {} with seed={}, {} successful and {} failed evaluations.",
            config.experiment_type.as_str(),
            config.seed,
            summary.successful_evaluations,
            summary.failed_evaluations + summary.undefined_evaluations
        ),
        symbolic_check: if overall_status == VerificationStatus::Candidate {
            Some(true)
        } else {
            None
        },
        numerical_trials: Some(summary.successful_evaluations as u64),
        counterexample: summary.first_predicate_failure.clone().map(|binding| {
            binding
                .into_iter()
                .map(|(name, value)| (name, Value::String(value.to_string())))
                .collect()
        }),
        data: json_map([
            ("seed", json!(config.seed)),
            ("exhaustive_checked", json!(summary.exhaustive_completed)),
            ("predicate_pass_rate", json!(summary.predicate_pass_rate)),
            ("fingerprint", json!(fingerprint)),
        ]),
    }];

    Ok(ExperimentResult {
        verification_status: overall_status,
        summary,
        records,
        findings,
        evidence,
        explanations,
        limitations,
        fingerprint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rational(value: i64) -> BigRational {
        BigRational::from_integer(BigInt::from(value))
    }

    fn rationals(values: &[i64]) -> Vec<BigRational> {
        values.iter().map(|&value| rational(value)).collect()
    }

    fn q(numerator: i64, denominator: i64) -> BigRational {
        BigRational::new(BigInt::from(numerator), BigInt::from(denominator))
    }

    #[test]
    fn parameter_specs_expand_exactly() {
        let (values, metadata) = ParameterSpec::IntegerRange {
            min: 0,
            max: 4,
            step: 2,
        }
        .expand(100);
        assert_eq!(values, rationals(&[0, 2, 4]));
        assert_eq!(metadata["truncated"], json!(false));

        let (values, _) = ParameterSpec::RationalRange {
            min: rational(0),
            max: rational(1),
            points: 5,
        }
        .expand(100);
        assert_eq!(
            values,
            vec![rational(0), q(1, 4), q(1, 2), q(3, 4), rational(1)]
        );

        let (values, metadata) = ParameterSpec::IntegerRange {
            min: 0,
            max: 1000,
            step: 1,
        }
        .expand(10);
        assert_eq!(values.len(), 10);
        assert_eq!(metadata["truncated"], json!(true));

        let expanded = expand_parameter("x", &ParameterSpec::List(rationals(&[1, 2, 3, 4, 5])), 2);
        assert_eq!(expanded.name, "x");
        assert_eq!(expanded.values, rationals(&[1, 2]));
        assert_eq!(expanded.sampling["truncated"], json!(true));

        // Descending rational ranges interpolate in the given direction.
        let (values, _) = ParameterSpec::RationalRange {
            min: rational(3),
            max: rational(1),
            points: 3,
        }
        .expand(100);
        assert_eq!(values, rationals(&[3, 2, 1]));

        // Empty integer ranges expand to no values.
        let (values, _) = ParameterSpec::IntegerRange {
            min: 5,
            max: -5,
            step: 1,
        }
        .expand(10);
        assert!(values.is_empty());

        // Extreme endpoints and steps must not overflow.
        let (values, _) = ParameterSpec::IntegerRange {
            min: i64::MIN,
            max: i64::MAX,
            step: u64::MAX,
        }
        .expand(5);
        assert!(!values.is_empty());
        assert!(values.len() <= 5);
    }

    #[test]
    fn asymptotic_fit_ranks_models() {
        let sizes = [4.0, 8.0, 16.0, 32.0, 64.0];
        let quadratic: Vec<f64> = sizes.iter().map(|n| 3.0 * n * n + 2.0).collect();
        let fit = fit_asymptotic_models(&sizes, &quadratic);
        assert_eq!(fit.best_model, "O(n^2)");
        assert!(fit.best_r2 > 0.999);
        assert_eq!(fit.sample_sizes.len(), 5);

        let linear: Vec<f64> = sizes.iter().map(|n| 5.0 * n).collect();
        assert_eq!(fit_asymptotic_models(&sizes, &linear).best_model, "O(n)");

        let constant = vec![7.0; 5];
        let fit = fit_asymptotic_models(&sizes, &constant);
        assert_eq!(fit.best_model, "O(1)");
        assert_eq!(fit.best_r2, 1.0);

        let empty = fit_asymptotic_models(&[], &[]);
        assert_eq!(empty.best_model, "O(1)");
        assert!(empty.sample_sizes.is_empty());
    }

    #[test]
    fn pattern_detection() {
        let squares = rationals(&[0, 1, 4, 9, 16, 25]);
        let patterns = detect_patterns(&squares);
        assert!(
            patterns
                .iter()
                .any(|pattern| matches!(pattern, DetectedPattern::Polynomial { degree: 2, .. }))
        );
        assert!(patterns.contains(&DetectedPattern::MonotoneIncreasing));

        let constant = detect_patterns(&rationals(&[7, 7, 7]));
        assert!(constant.contains(&DetectedPattern::Constant(rational(7))));

        let fib = rationals(&[1, 1, 2, 3, 5, 8, 13]);
        assert!(
            detect_patterns(&fib).iter().any(|pattern| matches!(
                pattern,
                DetectedPattern::LinearRecurrence { order: 2, .. }
            ))
        );

        let alternating = rationals(&[1, -2, 3, -4]);
        assert!(detect_patterns(&alternating).contains(&DetectedPattern::AlternatingSign));

        assert_eq!(detect_patterns(&[]), vec![DetectedPattern::NoPattern]);
        assert_eq!(
            detect_patterns(&rationals(&[1, 5, 2])),
            vec![DetectedPattern::NoPattern]
        );
        assert_eq!(DetectedPattern::NoPattern.label(), "no_pattern");
    }

    #[test]
    fn symbolic_sweep_is_reproducible() {
        let config = ExperimentConfig::new(ExperimentType::SymbolicSweep, "n^2").with_parameter(
            "n",
            ParameterSpec::IntegerRange {
                min: -3,
                max: 3,
                step: 1,
            },
        );
        let first = run_experiment(&config).unwrap();
        let second = run_experiment(&config).unwrap();
        assert!(first.is_reproducible_with(&second));
        assert_eq!(first.records.len(), 7);
        assert_eq!(first.records[0].value(), Some(&rational(9)));
        assert_eq!(first.summary.numeric_min, Some(rational(0)));
        assert_eq!(first.summary.numeric_max, Some(rational(9)));
        assert_eq!(first.summary.numeric_mean, Some(rational(4)));
        assert!(first.summary.exhaustive_completed);
        assert_eq!(first.fingerprint.len(), 64);

        let different = run_experiment(&config.clone().with_seed(1)).unwrap();
        assert_ne!(first.fingerprint, different.fingerprint);
    }

    #[test]
    fn equation_identity_is_a_candidate() {
        let config = ExperimentConfig::new(
            ExperimentType::BoundedExhaustive,
            "x^2 - 1 = (x - 1)*(x + 1)",
        )
        .with_parameter(
            "x",
            ParameterSpec::IntegerRange {
                min: -5,
                max: 5,
                step: 1,
            },
        );
        let result = run_experiment(&config).unwrap();
        assert_eq!(result.summary.equation_hold_count, Some(11));
        let finding = result.finding("empirical_equation_identity").unwrap();
        assert_eq!(finding.status, ExperimentalStatus::Candidate);
        assert_eq!(result.verification_status, VerificationStatus::Candidate);
        assert!(
            result
                .candidates()
                .iter()
                .all(|candidate| candidate.verification_status != VerificationStatus::Verified)
        );

        let false_identity = ExperimentConfig::new(ExperimentType::BoundedExhaustive, "x^2 = x")
            .with_parameter(
                "x",
                ParameterSpec::IntegerRange {
                    min: -5,
                    max: 5,
                    step: 1,
                },
            );
        let result = run_experiment(&false_identity).unwrap();
        assert_eq!(result.summary.equation_hold_count, Some(2));
        assert!(result.finding("empirical_equation_identity").is_none());
        assert_eq!(result.verification_status, VerificationStatus::Experimental);
    }

    #[test]
    fn monte_carlo_is_seeded() {
        let config = ExperimentConfig::new(ExperimentType::MonteCarlo, "n^2 + n")
            .with_parameter(
                "n",
                ParameterSpec::IntegerRange {
                    min: 0,
                    max: 20,
                    step: 1,
                },
            )
            .with_trials(30);
        let first = run_experiment(&config).unwrap();
        let second = run_experiment(&config).unwrap();
        assert!(first.is_reproducible_with(&second));
        assert_eq!(first.records.len(), 30);
        assert!(!first.summary.exhaustive_completed);
        let other = run_experiment(&config.clone().with_seed(99)).unwrap();
        assert_ne!(first.records, other.records);
    }

    #[test]
    fn bounded_exhaustive_completes_or_truncates() {
        let config = ExperimentConfig::new(ExperimentType::BoundedExhaustive, "a*b")
            .with_parameter(
                "a",
                ParameterSpec::IntegerRange {
                    min: 0,
                    max: 3,
                    step: 1,
                },
            )
            .with_parameter(
                "b",
                ParameterSpec::IntegerRange {
                    min: 0,
                    max: 3,
                    step: 1,
                },
            );
        let result = run_experiment(&config).unwrap();
        assert!(result.summary.exhaustive_completed);
        assert_eq!(result.records.len(), 16);

        let truncated = run_experiment(&config.clone().with_max_iterations(5)).unwrap();
        assert!(!truncated.summary.exhaustive_completed);
        assert_eq!(truncated.records.len(), 5);
    }

    #[test]
    fn truncated_parameter_grid_is_not_exhaustive() {
        // A single parameter with 10 values is expanded to only 4 points, so
        // the sweep must not be reported as exhaustive even though the
        // Cartesian product itself fits the budget.
        let truncated = ExperimentConfig::new(ExperimentType::BoundedExhaustive, "n^2")
            .with_parameter(
                "n",
                ParameterSpec::IntegerRange {
                    min: 0,
                    max: 9,
                    step: 1,
                },
            )
            .with_max_iterations(4);
        let result = run_experiment(&truncated).unwrap();
        assert_eq!(result.records.len(), 4);
        assert!(!result.summary.exhaustive_completed);
        assert!(
            result
                .limitations
                .iter()
                .any(|limitation| limitation.contains("truncated"))
        );

        // When the whole grid fits, the sweep is exhaustive again.
        let complete = run_experiment(&truncated.clone().with_max_iterations(100)).unwrap();
        assert_eq!(complete.records.len(), 10);
        assert!(complete.summary.exhaustive_completed);
    }

    #[test]
    fn predicate_findings_are_experimental() {
        let passing = ExperimentConfig::new(ExperimentType::BoundedExhaustive, "n")
            .with_parameter(
                "n",
                ParameterSpec::IntegerRange {
                    min: 0,
                    max: 6,
                    step: 1,
                },
            )
            .with_predicate("n^2 + 1");
        let result = run_experiment(&passing).unwrap();
        assert_eq!(result.summary.predicate_pass_count, Some(7));
        assert_eq!(result.summary.predicate_fail_count, Some(0));
        assert_eq!(
            result.finding("predicate_conjecture").unwrap().status,
            ExperimentalStatus::Candidate
        );

        let failing = ExperimentConfig::new(ExperimentType::BoundedExhaustive, "n")
            .with_parameter(
                "n",
                ParameterSpec::IntegerRange {
                    min: 0,
                    max: 6,
                    step: 1,
                },
            )
            .with_predicate("n - 3");
        let result = run_experiment(&failing).unwrap();
        assert_eq!(result.summary.predicate_pass_count, Some(6));
        assert_eq!(result.summary.predicate_fail_count, Some(1));
        assert_eq!(
            result.summary.first_predicate_failure.as_ref().unwrap()["n"],
            rational(3)
        );
        assert_eq!(
            result.finding("predicate_conjecture").unwrap().status,
            ExperimentalStatus::Experimental
        );
    }

    #[test]
    fn relational_predicates_match_the_python_engine() {
        let exhaustive = || {
            ExperimentConfig::new(ExperimentType::BoundedExhaustive, "n*(n + 1)/2").with_parameter(
                "n",
                ParameterSpec::IntegerRange {
                    min: 1,
                    max: 10,
                    step: 1,
                },
            )
        };

        // `==` compares against the evaluated target exposed as `result`,
        // exactly like the Python engine's predicate bindings.
        let result =
            run_experiment(&exhaustive().with_predicate("result == n * (n + 1) / 2")).unwrap();
        assert_eq!(result.summary.predicate_pass_count, Some(10));
        assert_eq!(result.summary.predicate_fail_count, Some(0));

        // Every relational operator accepted by the Python engine parses and
        // evaluates; n ranges over 1..=10.
        for (predicate, passes) in [
            ("n = 3", 1),
            ("n == 3", 1),
            ("n != 3", 9),
            ("n < 3", 2),
            ("n <= 3", 3),
            ("n > 8", 2),
            ("n >= 8", 3),
        ] {
            let result = run_experiment(&exhaustive().with_predicate(predicate)).unwrap();
            assert_eq!(
                result.summary.predicate_pass_count,
                Some(passes),
                "predicate {predicate:?}"
            );
            assert_eq!(
                result.summary.predicate_fail_count,
                Some(10 - passes),
                "predicate {predicate:?}"
            );
        }

        // A bare expression keeps its historical non-zero truthiness.
        let result = run_experiment(&exhaustive().with_predicate("n - 3")).unwrap();
        assert_eq!(result.summary.predicate_pass_count, Some(9));

        // `result` is bound from the target and is never inferred as a
        // parameter (which would multiply the grid by its range).
        let inferred = run_experiment(
            &ExperimentConfig::new(ExperimentType::SymbolicSweep, "n + 1")
                .with_predicate("result > 0"),
        )
        .unwrap();
        // Only `n` is a parameter (10 values); `result` is bound from the
        // target, so the grid is not multiplied by its range.
        assert_eq!(inferred.records.len(), 10);
        assert_eq!(inferred.summary.predicate_pass_count, Some(10));

        // Chained comparisons stay rejected instead of silently picking one.
        assert!(
            run_experiment(&exhaustive().with_predicate("0 < n < 5")).is_err(),
            "chained comparisons must be rejected as ambiguous"
        );
    }

    #[test]
    fn asymptotic_scaling_experiment() {
        let config = ExperimentConfig::new(ExperimentType::AsymptoticScaling, "n^2 + 1")
            .with_parameter(
                "n",
                ParameterSpec::IntegerRange {
                    min: 1,
                    max: 8,
                    step: 1,
                },
            );
        let result = run_experiment(&config).unwrap();
        assert_eq!(result.records.len(), 8);
        let fit = result.summary.value_scaling.as_ref().unwrap();
        assert_eq!(fit.best_model, "O(n^2)");
        assert!(fit.best_r2 > 0.999);
        assert!(result.summary.runtime_scaling.is_none());
        let finding = result.finding("asymptotic_value_scaling").unwrap();
        assert_eq!(finding.status, ExperimentalStatus::Experimental);
        assert!(result.finding("empirical_polynomial_form").is_some());
    }

    #[test]
    fn undefined_evaluations_are_recorded() {
        let config = ExperimentConfig::new(ExperimentType::SymbolicSweep, "1/x").with_parameter(
            "x",
            ParameterSpec::List(vec![rational(-1), rational(0), rational(1)]),
        );
        let result = run_experiment(&config).unwrap();
        assert_eq!(result.summary.undefined_evaluations, 1);
        assert_eq!(result.summary.successful_evaluations, 2);
        assert!(matches!(
            result.records[1].outcome,
            EvaluationOutcome::Undefined { .. }
        ));
        assert_eq!(result.records[0].value(), Some(&rational(-1)));
    }

    #[test]
    fn default_parameters_are_inferred() {
        let config = ExperimentConfig::new(ExperimentType::SymbolicSweep, "n + k");
        let result = run_experiment(&config).unwrap();
        assert_eq!(result.records.len(), 100);
        assert!(result.summary.exhaustive_completed);

        let constant =
            run_experiment(&ExperimentConfig::new(ExperimentType::NumericalEval, "42")).unwrap();
        assert_eq!(constant.records.len(), 1);
        assert_eq!(constant.records[0].value(), Some(&rational(42)));
        assert!(constant.summary.exhaustive_completed);
    }

    #[test]
    fn findings_can_never_be_verified_by_construction() {
        for status in [
            ExperimentalStatus::Experimental,
            ExperimentalStatus::Candidate,
        ] {
            assert_ne!(status.verification_status(), VerificationStatus::Verified);
        }
        assert_eq!(ExperimentalStatus::Candidate.as_str(), "CANDIDATE");
        assert_eq!(ExperimentalStatus::Experimental.as_str(), "EXPERIMENTAL");

        let config = ExperimentConfig::new(ExperimentType::BoundedExhaustive, "x = x")
            .with_parameter(
                "x",
                ParameterSpec::IntegerRange {
                    min: 0,
                    max: 2,
                    step: 1,
                },
            );
        let result = run_experiment(&config).unwrap();
        assert_ne!(result.verification_status, VerificationStatus::Verified);
        assert!(
            result
                .candidates()
                .iter()
                .all(|candidate| candidate.verification_status != VerificationStatus::Verified)
        );
    }
}
