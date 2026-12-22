//! Interpretable empirical learning layer backed by real SQLite telemetry.
//!
//! Rust port of `backend/mathmind/orchestrator/learning.py`. Every statistic is
//! derived from rows actually recorded in the `operator_executions` table of a
//! [`KnowledgeRepository`]; when no repository is attached the layer reports an
//! empty telemetry set instead of inventing prior labels. A run is only counted
//! as a *verified yield* when its operator output really was
//! [`VerificationStatus::Verified`] (which, in MathMind, requires a passing Lean
//! kernel check).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use mathmind_core::schemas::ScoreFactor;
use mathmind_core::{OperatorOutput, ProblemClass, ReproducibilityMetadata, VerificationStatus};
use mathmind_knowledge::{
    KnowledgeError, KnowledgeRepository, NewOperatorExecution, OperatorExecutionDTO,
};

/// Default UCB1 exploration constant.
pub const DEFAULT_EXPLORATION_C: f64 = 0.35;
/// Default weight of the normalized latency penalty.
pub const DEFAULT_COST_WEIGHT: f64 = 0.15;
/// Latency (ms) at which the cost penalty saturates.
pub const DEFAULT_DURATION_SCALE_MS: f64 = 5000.0;
/// Upper bound on telemetry rows loaded for one aggregation.
pub const MAX_TELEMETRY_ROWS: usize = 100_000;

/// Operator-selection strategy for [`LearningLayer::score_operator`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BanditStrategy {
    /// UCB1 with empirical success + exploration bonus - cost (default,
    /// frozen historical behaviour).
    #[default]
    Ucb1,
    /// Thompson (Beta-Bernoulli posterior) sampling: each score draws
    /// from Beta(successes+1, trials-successes+1) under a seeded
    /// deterministic PRNG, so replay with the same seed and telemetry
    /// sequence reproduces the same choices. Opt-in only.
    Thompson,
}

/// Default PRNG state (splitmix64 stream) for Thompson sampling.
const DEFAULT_RNG_STATE: u64 = 0x9E37_79B9_7F4A_7C15;

fn round6(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    (value * 1_000_000.0).round() / 1_000_000.0
}

/// One aggregated `(operator, problem_class)` learning statistic.
#[derive(Debug, Clone, PartialEq)]
pub struct OperatorLearningStat {
    /// Operator name.
    pub operator_name: String,
    /// Problem class the operator ran on.
    pub problem_class: String,
    /// Number of recorded executions.
    pub trials: usize,
    /// Executions whose outcome counted as a success.
    pub successes: usize,
    /// Executions that produced a `VERIFIED` result.
    pub verified_yields: usize,
    /// Executions that refuted a claim.
    pub refutations: usize,
    /// Mean wall time in milliseconds.
    pub avg_duration_ms: f64,
    /// Mean abstract cost score.
    pub avg_cost_score: f64,
    /// `successes / trials`.
    pub success_rate: f64,
    /// UCB1 preview: success rate + exploration bonus - cost penalty.
    pub ucb_preview_score: f64,
    /// Most recent execution timestamp in the group.
    pub last_updated: String,
}

/// Aggregated telemetry for one problem class.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LearningTelemetry {
    /// Total number of execution rows aggregated.
    pub total_executions: usize,
    /// Per-operator statistics, best UCB1 preview first.
    pub stats: Vec<OperatorLearningStat>,
}

/// Compact per-operator statistics consumed by the path ranker.
#[derive(Debug, Clone, PartialEq)]
pub struct OperatorStats {
    /// Number of recorded executions.
    pub trials: usize,
    /// Successful executions.
    pub successes: usize,
    /// Executions that produced a verified result.
    pub verified_yields: usize,
    /// Executions that refuted a claim.
    pub refutations: usize,
    /// `successes / trials`.
    pub success_rate: f64,
    /// Mean wall time in milliseconds.
    pub avg_duration_ms: f64,
    /// Mean abstract cost score.
    pub avg_cost_score: f64,
    /// UCB1 preview score.
    pub ucb_preview_score: f64,
}

/// JSON-friendly summary of the learning layer for a single problem class.
#[derive(Debug, Clone, PartialEq)]
pub struct LearningStatsMap {
    /// Problem class summarized.
    pub problem_class: String,
    /// Total runs recorded for the class.
    pub total_runs: usize,
    /// Statistics keyed by operator name.
    pub by_operator: BTreeMap<String, OperatorStats>,
}

impl LearningStatsMap {
    /// Empty map for a problem class (no recorded runs).
    pub fn empty(problem_class: ProblemClass) -> Self {
        Self {
            problem_class: problem_class.as_str().to_owned(),
            total_runs: 0,
            by_operator: BTreeMap::new(),
        }
    }

    /// Look up one operator's statistics.
    pub fn operator(&self, operator_name: &str) -> Option<&OperatorStats> {
        self.by_operator.get(operator_name)
    }

    /// Convert to a JSON value (for reproducibility output and tests).
    pub fn to_json(&self) -> serde_json::Value {
        let by_operator: BTreeMap<String, serde_json::Value> = self
            .by_operator
            .iter()
            .map(|(name, stats)| {
                (
                    name.clone(),
                    serde_json::json!({
                        "trials": stats.trials,
                        "successes": stats.successes,
                        "verified_yields": stats.verified_yields,
                        "refutations": stats.refutations,
                        "success_rate": stats.success_rate,
                        "avg_duration_ms": stats.avg_duration_ms,
                        "avg_cost_score": stats.avg_cost_score,
                        "ucb_preview_score": stats.ucb_preview_score,
                    }),
                )
            })
            .collect();
        serde_json::json!({
            "problem_class": self.problem_class,
            "total_runs": self.total_runs,
            "by_operator": by_operator,
        })
    }
}

/// A concrete execution observation handed to the learning layer.
///
/// Labels are copied from the real [`OperatorOutput`] (or supplied by a caller
/// that measured them); the layer never derives `success` from the mere
/// existence of a candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionTelemetry {
    /// Operator that ran.
    pub operator_name: String,
    /// Problem class it ran on.
    pub problem_class: String,
    /// Verification status of its output.
    pub verification_status: VerificationStatus,
    /// Whether the outcome counted as a success.
    pub success: bool,
    /// Whether the output was formally verified.
    pub verified_yield: bool,
    /// Whether the run refuted a claim.
    pub refuted: bool,
    /// Measured wall time in milliseconds.
    pub duration_ms: f64,
    /// Abstract cost score in `[0, 1]`.
    pub cost_score: f64,
    /// Short input summary.
    pub input_summary: String,
    /// Reproducibility record of the run.
    pub reproducibility: ReproducibilityMetadata,
}

/// Whether an output counts as a successful outcome.
///
/// Mirrors the Python contract: `VERIFIED`, `CANDIDATE` and `REFUTED` are
/// successful outcomes; `EXPERIMENTAL` only when it produced candidates.
pub fn is_successful_outcome(output: &OperatorOutput) -> bool {
    match output.verification_status {
        VerificationStatus::Verified
        | VerificationStatus::Candidate
        | VerificationStatus::Refuted => true,
        VerificationStatus::Experimental => !output.candidates.is_empty(),
        VerificationStatus::Inconclusive | VerificationStatus::Error => false,
    }
}

/// Abstract cost score: `0.7 * normalized wall time + 0.3 * normalized iterations`.
pub fn compute_cost_score(output: &OperatorOutput) -> f64 {
    let wall_term = (output.computational_cost.wall_ms / 5000.0).clamp(0.0, 1.0);
    let iter_term = (output.computational_cost.iterations as f64 / 10_000.0).clamp(0.0, 1.0);
    round6(0.7 * wall_term + 0.3 * iter_term)
}

impl ExecutionTelemetry {
    /// Derive honest labels from an operator output.
    pub fn from_output(problem_class: ProblemClass, output: &OperatorOutput) -> Self {
        Self {
            operator_name: output.operator_name.clone(),
            problem_class: problem_class.as_str().to_owned(),
            verification_status: output.verification_status,
            success: is_successful_outcome(output),
            verified_yield: output.verification_status == VerificationStatus::Verified,
            refuted: output.verification_status == VerificationStatus::Refuted,
            duration_ms: output.computational_cost.wall_ms,
            cost_score: compute_cost_score(output),
            input_summary: output.input_summary.clone(),
            reproducibility: output.reproducibility.clone(),
        }
    }

    /// An explicit failure row (for errors raised before an output existed).
    pub fn failure(
        operator_name: impl Into<String>,
        problem_class: ProblemClass,
        input_summary: impl Into<String>,
        reproducibility: ReproducibilityMetadata,
    ) -> Self {
        Self {
            operator_name: operator_name.into(),
            problem_class: problem_class.as_str().to_owned(),
            verification_status: VerificationStatus::Error,
            success: false,
            verified_yield: false,
            refuted: false,
            duration_ms: 0.0,
            cost_score: 0.0,
            input_summary: input_summary.into(),
            reproducibility,
        }
    }
}

/// Interpretable UCB1 scoring over recorded operator executions.
#[derive(Debug)]
pub struct LearningLayer {
    exploration_c: f64,
    cost_weight: f64,
    duration_scale_ms: f64,
    strategy: BanditStrategy,
    rng_state: AtomicU64,
}

// Manual Clone/PartialEq: the atomic PRNG state clones by value and is
// excluded from equality (configuration + strategy define the layer).
impl Clone for LearningLayer {
    fn clone(&self) -> Self {
        Self {
            exploration_c: self.exploration_c,
            cost_weight: self.cost_weight,
            duration_scale_ms: self.duration_scale_ms,
            strategy: self.strategy,
            rng_state: AtomicU64::new(self.rng_state.load(Ordering::Relaxed)),
        }
    }
}

impl PartialEq for LearningLayer {
    fn eq(&self, other: &Self) -> bool {
        self.exploration_c == other.exploration_c
            && self.cost_weight == other.cost_weight
            && self.duration_scale_ms == other.duration_scale_ms
            && self.strategy == other.strategy
    }
}

impl Default for LearningLayer {
    fn default() -> Self {
        Self {
            exploration_c: DEFAULT_EXPLORATION_C,
            cost_weight: DEFAULT_COST_WEIGHT,
            duration_scale_ms: DEFAULT_DURATION_SCALE_MS,
            strategy: BanditStrategy::Ucb1,
            rng_state: AtomicU64::new(DEFAULT_RNG_STATE),
        }
    }
}

impl LearningLayer {
    /// Layer with the frozen default constants.
    pub fn new() -> Self {
        Self::default()
    }

    /// Layer with explicit constants (negative weights are clamped to zero and
    /// the duration scale is forced positive).
    pub fn with_parameters(exploration_c: f64, cost_weight: f64, duration_scale_ms: f64) -> Self {
        Self {
            exploration_c: if exploration_c.is_finite() {
                exploration_c.max(0.0)
            } else {
                DEFAULT_EXPLORATION_C
            },
            cost_weight: if cost_weight.is_finite() {
                cost_weight.max(0.0)
            } else {
                DEFAULT_COST_WEIGHT
            },
            duration_scale_ms: if duration_scale_ms.is_finite() {
                duration_scale_ms.max(1.0)
            } else {
                DEFAULT_DURATION_SCALE_MS
            },
            strategy: BanditStrategy::Ucb1,
            rng_state: AtomicU64::new(DEFAULT_RNG_STATE),
        }
    }

    /// Select the bandit strategy (UCB1 by default; Thompson is opt-in)
    /// and seed its deterministic PRNG stream.
    #[must_use]
    pub fn with_strategy_and_seed(mut self, strategy: BanditStrategy, seed: u64) -> Self {
        self.strategy = strategy;
        self.rng_state.store(
            DEFAULT_RNG_STATE ^ seed.wrapping_mul(0x9E37_79B9_7F4A_7C15),
            Ordering::Relaxed,
        );
        self
    }

    /// The bandit strategy in use.
    pub fn strategy(&self) -> BanditStrategy {
        self.strategy
    }

    /// Next splitmix64 draw (deterministic stream, replay-stable).
    fn next_u64(&self) -> u64 {
        let mut state = self
            .rng_state
            .fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed)
            .wrapping_add(0x9E37_79B9_7F4A_7C15);
        state = (state ^ (state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        state = (state ^ (state >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        state ^ (state >> 31)
    }

    /// Uniform draw in [0, 1).
    fn next_f64(&self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / 9_007_199_254_740_992.0)
    }

    /// Standard-normal draw via Box-Muller.
    fn next_normal(&self) -> f64 {
        let u1 = self.next_f64().max(f64::MIN_POSITIVE);
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }

    /// Gamma(shape, 1) draw via Marsaglia-Tsang (boost for shape < 1).
    fn gamma_sample(&self, shape: f64) -> f64 {
        if shape < 1.0 {
            let u = self.next_f64().max(f64::MIN_POSITIVE);
            return self.gamma_sample(shape + 1.0) * u.powf(1.0 / shape);
        }
        let d = shape - 1.0 / 3.0;
        let c = 1.0 / (9.0 * d).sqrt();
        loop {
            let x = self.next_normal();
            let v = 1.0 + c * x;
            if v <= 0.0 {
                continue;
            }
            let v = v * v * v;
            let u = self.next_f64();
            if u < 1.0 - 0.0331 * (x * x) * (x * x) {
                return d * v;
            }
            if u.ln() < 0.5 * x * x + d * (1.0 - v + v.ln()) {
                return d * v;
            }
        }
    }

    /// Beta(alpha, beta) draw (Thompson posterior sample in [0, 1]).
    fn beta_sample(&self, alpha: f64, beta: f64) -> f64 {
        let x = self.gamma_sample(alpha);
        let y = self.gamma_sample(beta);
        if x + y <= 0.0 {
            0.5
        } else {
            (x / (x + y)).clamp(0.0, 1.0)
        }
    }

    /// UCB1 exploration constant.
    pub fn exploration_c(&self) -> f64 {
        self.exploration_c
    }

    /// Weight of the latency penalty.
    pub fn cost_weight(&self) -> f64 {
        self.cost_weight
    }

    /// Latency at which the cost penalty saturates.
    pub fn duration_scale_ms(&self) -> f64 {
        self.duration_scale_ms
    }

    /// Persist one real execution row and return its identifier.
    pub fn record_execution(
        &self,
        repository: &mut KnowledgeRepository,
        telemetry: &ExecutionTelemetry,
    ) -> Result<String, KnowledgeError> {
        repository.record_operator_execution(&NewOperatorExecution {
            operator_name: telemetry.operator_name.clone(),
            problem_class: telemetry.problem_class.clone(),
            verification_status: telemetry.verification_status,
            success: telemetry.success,
            verified_yield: telemetry.verified_yield,
            refuted: telemetry.refuted,
            duration_ms: telemetry.duration_ms,
            cost_score: telemetry.cost_score,
            input_summary: telemetry.input_summary.clone(),
            reproducibility: telemetry.reproducibility.clone(),
        })
    }

    /// Aggregate the recorded executions, optionally restricted to one class.
    ///
    /// `repository = None` yields empty telemetry: the layer never fabricates
    /// executions that did not happen.
    pub fn get_telemetry(
        &self,
        repository: Option<&KnowledgeRepository>,
        problem_class: Option<ProblemClass>,
    ) -> Result<LearningTelemetry, KnowledgeError> {
        let Some(repository) = repository else {
            return Ok(LearningTelemetry::default());
        };
        let rows = repository.list_operator_executions(MAX_TELEMETRY_ROWS)?;
        Ok(self.aggregate(&rows, problem_class))
    }

    /// Aggregate already-loaded execution rows (exposed for tests and callers
    /// that page the table themselves).
    pub fn aggregate(
        &self,
        rows: &[OperatorExecutionDTO],
        problem_class: Option<ProblemClass>,
    ) -> LearningTelemetry {
        let filter = problem_class.map(|class| class.as_str());
        let selected: Vec<&OperatorExecutionDTO> = rows
            .iter()
            .filter(|row| filter.is_none_or(|class| row.problem_class == class))
            .collect();
        if selected.is_empty() {
            return LearningTelemetry::default();
        }

        let mut groups: BTreeMap<(String, String), Vec<&OperatorExecutionDTO>> = BTreeMap::new();
        let mut class_totals: BTreeMap<String, usize> = BTreeMap::new();
        for row in &selected {
            groups
                .entry((row.operator_name.clone(), row.problem_class.clone()))
                .or_default()
                .push(row);
            *class_totals.entry(row.problem_class.clone()).or_default() += 1;
        }

        let mut stats: Vec<OperatorLearningStat> = groups
            .into_iter()
            .map(|((operator_name, class), items)| {
                let trials = items.len();
                let successes = items.iter().filter(|row| row.success).count();
                let verified_yields = items.iter().filter(|row| row.verified_yield).count();
                let refutations = items.iter().filter(|row| row.refuted).count();
                let avg_duration_ms = items
                    .iter()
                    .map(|row| {
                        if row.duration_ms.is_finite() {
                            row.duration_ms
                        } else {
                            0.0
                        }
                    })
                    .sum::<f64>()
                    / trials as f64;
                let avg_cost_score = items
                    .iter()
                    .map(|row| {
                        if row.cost_score.is_finite() {
                            row.cost_score
                        } else {
                            0.0
                        }
                    })
                    .sum::<f64>()
                    / trials as f64;
                let success_rate = successes as f64 / trials as f64;
                let total_class_runs = class_totals.get(&class).copied().unwrap_or(trials);
                let ucb_bonus = self.exploration_c
                    * ((total_class_runs as f64 + 1.0).ln() / (trials as f64 + 1.0)).sqrt();
                let normalized_duration =
                    (avg_duration_ms / self.duration_scale_ms).clamp(0.0, 1.0);
                let ucb_preview = success_rate + ucb_bonus - self.cost_weight * normalized_duration;
                let last_updated = items
                    .iter()
                    .map(|row| row.created_at.clone())
                    .max()
                    .unwrap_or_default();

                OperatorLearningStat {
                    operator_name,
                    problem_class: class,
                    trials,
                    successes,
                    verified_yields,
                    refutations,
                    avg_duration_ms: round6(avg_duration_ms),
                    avg_cost_score: round6(avg_cost_score),
                    success_rate: round6(success_rate),
                    ucb_preview_score: round6(ucb_preview),
                    last_updated,
                }
            })
            .collect();

        stats.sort_by(|left, right| {
            right
                .ucb_preview_score
                .total_cmp(&left.ucb_preview_score)
                .then_with(|| right.trials.cmp(&left.trials))
                .then_with(|| left.operator_name.cmp(&right.operator_name))
        });
        LearningTelemetry {
            total_executions: selected.len(),
            stats,
        }
    }

    /// Fold one recorded execution into an already-loaded telemetry snapshot.
    ///
    /// This is the incremental counterpart of [`Self::aggregate`]: an
    /// orchestration loads telemetry once and updates it from the rows it
    /// records, instead of re-scanning (and re-deserializing) the SQLite table
    /// on every step.
    pub fn fold_execution(
        &self,
        telemetry: &mut LearningTelemetry,
        execution: &ExecutionTelemetry,
    ) {
        telemetry.total_executions += 1;
        let class = execution.problem_class.clone();
        let duration_ms = if execution.duration_ms.is_finite() {
            execution.duration_ms
        } else {
            0.0
        };
        let cost_score = if execution.cost_score.is_finite() {
            execution.cost_score
        } else {
            0.0
        };

        match telemetry.stats.iter_mut().find(|stat| {
            stat.operator_name == execution.operator_name && stat.problem_class == class
        }) {
            Some(stat) => {
                let previous_trials = stat.trials as f64;
                stat.trials += 1;
                stat.successes += if execution.success { 1 } else { 0 };
                stat.verified_yields += if execution.verified_yield { 1 } else { 0 };
                stat.refutations += if execution.refuted { 1 } else { 0 };
                stat.avg_duration_ms = round6(
                    (stat.avg_duration_ms * previous_trials + duration_ms)
                        / (previous_trials + 1.0),
                );
                stat.avg_cost_score = round6(
                    (stat.avg_cost_score * previous_trials + cost_score) / (previous_trials + 1.0),
                );
                stat.success_rate = round6(stat.successes as f64 / stat.trials as f64);
                stat.last_updated = execution.reproducibility.timestamp.clone();
            }
            None => telemetry.stats.push(OperatorLearningStat {
                operator_name: execution.operator_name.clone(),
                problem_class: class.clone(),
                trials: 1,
                successes: if execution.success { 1 } else { 0 },
                verified_yields: if execution.verified_yield { 1 } else { 0 },
                refutations: if execution.refuted { 1 } else { 0 },
                avg_duration_ms: round6(duration_ms),
                avg_cost_score: round6(cost_score),
                success_rate: if execution.success { 1.0 } else { 0.0 },
                ucb_preview_score: 0.0,
                last_updated: execution.reproducibility.timestamp.clone(),
            }),
        }

        // Only the touched problem class changes; recompute its UCB previews
        // exactly like `aggregate` does.
        let total_class_runs: usize = telemetry
            .stats
            .iter()
            .filter(|stat| stat.problem_class == class)
            .map(|stat| stat.trials)
            .sum();
        for stat in telemetry
            .stats
            .iter_mut()
            .filter(|stat| stat.problem_class == class)
        {
            let ucb_bonus = self.exploration_c
                * ((total_class_runs as f64 + 1.0).ln() / (stat.trials as f64 + 1.0)).sqrt();
            let normalized_duration =
                (stat.avg_duration_ms / self.duration_scale_ms).clamp(0.0, 1.0);
            stat.ucb_preview_score =
                round6(stat.success_rate + ucb_bonus - self.cost_weight * normalized_duration);
        }
        telemetry.stats.sort_by(|left, right| {
            right
                .ucb_preview_score
                .total_cmp(&left.ucb_preview_score)
                .then_with(|| right.trials.cmp(&left.trials))
                .then_with(|| left.operator_name.cmp(&right.operator_name))
        });
    }

    /// Score one operator with the interpretable formula
    ///
    /// `domain_fit + empirical_success_rate
    ///  + exploration_c * sqrt(ln(total_runs + 1) / (op_runs + 1))
    ///  - cost_weight * normalized_avg_ms`.
    pub fn score_operator(
        &self,
        problem_class: ProblemClass,
        operator_name: &str,
        domain_fit: f64,
        telemetry: &LearningTelemetry,
    ) -> (f64, Vec<ScoreFactor>) {
        let class_name = problem_class.as_str();
        let matching = telemetry
            .stats
            .iter()
            .find(|stat| stat.problem_class == class_name && stat.operator_name == operator_name);
        let class_stats: Vec<&OperatorLearningStat> = telemetry
            .stats
            .iter()
            .filter(|stat| stat.problem_class == class_name)
            .collect();
        let total_runs: usize = class_stats.iter().map(|stat| stat.trials).sum();

        let (op_runs, empirical_success, avg_duration_ms) = matching
            .map_or((0usize, 0.0f64, 0.0f64), |stat| {
                (stat.trials, stat.success_rate, stat.avg_duration_ms)
            });

        let ucb_term = if total_runs > 0 {
            self.exploration_c * ((total_runs as f64 + 1.0).ln() / (op_runs as f64 + 1.0)).sqrt()
        } else {
            0.0
        };
        let normalized_ms = (avg_duration_ms / self.duration_scale_ms).clamp(0.0, 1.0);
        let cost_penalty = self.cost_weight * normalized_ms;
        let domain_fit = if domain_fit.is_finite() {
            domain_fit
        } else {
            0.0
        };
        if self.strategy == BanditStrategy::Thompson {
            let successes = matching.map_or(0usize, |stat| stat.successes) as f64;
            let alpha = successes + 1.0;
            let beta_param = (op_runs as f64 - successes).max(0.0) + 1.0;
            let sample = self.beta_sample(alpha, beta_param);
            let total = round6(domain_fit + sample - cost_penalty);
            let factors = vec![
                ScoreFactor {
                    factor: "domain_fit".to_owned(),
                    value: round6(domain_fit),
                    weight: 1.0,
                    explanation: format!(
                        "Structural compatibility of '{operator_name}' with problem class '{class_name}'."
                    ),
                },
                ScoreFactor {
                    factor: "thompson_sample".to_owned(),
                    value: round6(sample),
                    weight: 1.0,
                    explanation: format!(
                        "Thompson posterior sample from Beta(successes+1={alpha:.0}, \
                         failures+1={beta_param:.0}) over {op_runs} recorded execution(s) \
                         in '{class_name}' (seeded PRNG, replay-stable)."
                    ),
                },
                ScoreFactor {
                    factor: "cost_penalty".to_owned(),
                    value: round6(-cost_penalty),
                    weight: self.cost_weight,
                    explanation: format!(
                        "Normalized latency penalty (-{}*min(1, {avg_duration_ms:.1}/{:.0}ms)).",
                        self.cost_weight, self.duration_scale_ms
                    ),
                },
            ];
            return (total, factors);
        }
        let total_score = round6(domain_fit + empirical_success + ucb_term - cost_penalty);

        let factors = vec![
            ScoreFactor {
                factor: "domain_fit".to_owned(),
                value: round6(domain_fit),
                weight: 1.0,
                explanation: format!(
                    "Structural compatibility of '{operator_name}' with problem class '{class_name}'."
                ),
            },
            ScoreFactor {
                factor: "empirical_success_rate".to_owned(),
                value: round6(empirical_success),
                weight: 1.0,
                explanation: if op_runs > 0 {
                    format!(
                        "Measured success rate over {op_runs} real execution(s) in '{class_name}'."
                    )
                } else {
                    format!(
                        "No prior executions of '{operator_name}' in '{class_name}' (neutral 0.0)."
                    )
                },
            },
            ScoreFactor {
                factor: "ucb_exploration".to_owned(),
                value: round6(ucb_term),
                weight: self.exploration_c,
                explanation: format!(
                    "UCB1 exploration term c*sqrt(ln({total_runs}+1)/({op_runs}+1)) with c={}.",
                    self.exploration_c
                ),
            },
            ScoreFactor {
                factor: "cost_penalty".to_owned(),
                value: round6(-cost_penalty),
                weight: self.cost_weight,
                explanation: format!(
                    "Normalized latency penalty (-{}*min(1, {avg_duration_ms:.1}/{:.0}ms)).",
                    self.cost_weight, self.duration_scale_ms
                ),
            },
        ];
        (total_score, factors)
    }

    /// Per-operator statistics map consumed by `rank_reasoning_paths`.
    pub fn operator_stats_map(
        &self,
        problem_class: ProblemClass,
        repository: Option<&KnowledgeRepository>,
    ) -> Result<LearningStatsMap, KnowledgeError> {
        let telemetry = self.get_telemetry(repository, Some(problem_class))?;
        Ok(Self::stats_map_from_telemetry(problem_class, &telemetry))
    }

    /// Build a [`LearningStatsMap`] from aggregated telemetry.
    pub fn stats_map_from_telemetry(
        problem_class: ProblemClass,
        telemetry: &LearningTelemetry,
    ) -> LearningStatsMap {
        let mut map = LearningStatsMap::empty(problem_class);
        map.total_runs = telemetry.stats.iter().map(|stat| stat.trials).sum();
        for stat in &telemetry.stats {
            map.by_operator.insert(
                stat.operator_name.clone(),
                OperatorStats {
                    trials: stat.trials,
                    successes: stat.successes,
                    verified_yields: stat.verified_yields,
                    refutations: stat.refutations,
                    success_rate: stat.success_rate,
                    avg_duration_ms: stat.avg_duration_ms,
                    avg_cost_score: stat.avg_cost_score,
                    ucb_preview_score: stat.ucb_preview_score,
                },
            );
        }
        map
    }
}

#[cfg(test)]
mod tests {
    use mathmind_core::schemas::{
        ComputationalCost, ExecutionEnvironment, JsonMap, SuggestedOperation,
    };
    use mathmind_core::{CandidateResult, EvidenceItem};
    use mathmind_knowledge::KnowledgeRepository;
    use serde_json::json;

    use super::*;

    fn reproducibility() -> ReproducibilityMetadata {
        ReproducibilityMetadata {
            input: json!({"expression": "x + 0"}),
            algorithm: "test".to_owned(),
            algorithm_version: "1.0.0".to_owned(),
            parameters: JsonMap::new(),
            random_seed: Some(7),
            output: json!({}),
            execution_environment: ExecutionEnvironment {
                python_version: "rust".to_owned(),
                platform: "test".to_owned(),
                sympy_version: "n/a".to_owned(),
                numpy_version: "n/a".to_owned(),
                scipy_version: "n/a".to_owned(),
                networkx_version: "n/a".to_owned(),
                lean_version: None,
                mathlib_available: false,
                sandboxed: true,
            },
            verification_status: VerificationStatus::Candidate,
            intermediate_artifacts: Vec::new(),
            timestamp: "2026-12-20T00:00:00Z".to_owned(),
            duration_ms: 1.0,
        }
    }

    fn output(
        status: VerificationStatus,
        candidates: usize,
        wall_ms: f64,
        iterations: u64,
    ) -> OperatorOutput {
        OperatorOutput {
            operation_id: "op-1".to_owned(),
            operator_name: "analyze_structure".to_owned(),
            input_summary: "x^2".to_owned(),
            candidates: (0..candidates)
                .map(|index| CandidateResult {
                    id: format!("c-{index}"),
                    title: "c".to_owned(),
                    domain: "algebra".to_owned(),
                    expression: "x^2".to_owned(),
                    canonical_form: "x**2".to_owned(),
                    score: 0.5,
                    verification_status: status,
                    holding_conditions: Vec::new(),
                    formalizable_lean: None,
                    metadata: JsonMap::new(),
                })
                .collect(),
            mathematical_explanations: Vec::new(),
            verification_status: status,
            evidence: Vec::<EvidenceItem>::new(),
            computational_cost: ComputationalCost {
                wall_ms,
                cpu_ms: wall_ms,
                iterations,
                memory_peak_mb: 0.0,
            },
            known_limitations: Vec::new(),
            reproducibility: reproducibility(),
            suggested_next_operations: Vec::<SuggestedOperation>::new(),
        }
    }

    fn telemetry_row(
        operator: &str,
        class: &str,
        success: bool,
        verified: bool,
        duration_ms: f64,
    ) -> ExecutionTelemetry {
        ExecutionTelemetry {
            operator_name: operator.to_owned(),
            problem_class: class.to_owned(),
            verification_status: if verified {
                VerificationStatus::Verified
            } else if success {
                VerificationStatus::Candidate
            } else {
                VerificationStatus::Error
            },
            success,
            verified_yield: verified,
            refuted: false,
            duration_ms,
            cost_score: 0.1,
            input_summary: format!("{operator} run"),
            reproducibility: reproducibility(),
        }
    }

    #[test]
    fn empty_repository_reports_no_fabricated_telemetry() {
        let layer = LearningLayer::new();
        let telemetry = layer.get_telemetry(None, None).unwrap();
        assert_eq!(telemetry, LearningTelemetry::default());
        assert_eq!(telemetry.total_executions, 0);
        assert!(telemetry.stats.is_empty());
    }

    #[test]
    fn recorded_executions_are_aggregated_from_sqlite() {
        let mut repository = KnowledgeRepository::open_in_memory().unwrap();
        let layer = LearningLayer::new();
        layer
            .record_execution(
                &mut repository,
                &telemetry_row(
                    "analyze_structure",
                    "polynomial_algebra",
                    true,
                    false,
                    100.0,
                ),
            )
            .unwrap();
        layer
            .record_execution(
                &mut repository,
                &telemetry_row("analyze_structure", "polynomial_algebra", true, true, 300.0),
            )
            .unwrap();
        layer
            .record_execution(
                &mut repository,
                &telemetry_row(
                    "attack_conjecture",
                    "polynomial_algebra",
                    false,
                    false,
                    500.0,
                ),
            )
            .unwrap();

        let telemetry = layer
            .get_telemetry(Some(&repository), Some(ProblemClass::PolynomialAlgebra))
            .unwrap();
        assert_eq!(telemetry.total_executions, 3);
        assert_eq!(telemetry.stats.len(), 2);

        let analyze = telemetry
            .stats
            .iter()
            .find(|stat| stat.operator_name == "analyze_structure")
            .unwrap();
        assert_eq!(analyze.trials, 2);
        assert_eq!(analyze.successes, 2);
        assert_eq!(analyze.verified_yields, 1);
        assert_eq!(analyze.refutations, 0);
        assert_eq!(analyze.avg_duration_ms, 200.0);
        assert_eq!(analyze.success_rate, 1.0);

        let attack = telemetry
            .stats
            .iter()
            .find(|stat| stat.operator_name == "attack_conjecture")
            .unwrap();
        assert_eq!(attack.trials, 1);
        assert_eq!(attack.successes, 0);
        assert_eq!(attack.success_rate, 0.0);

        // Filtering by a different class hides everything rather than
        // falling back to global statistics.
        let other = layer
            .get_telemetry(Some(&repository), Some(ProblemClass::GraphMatrix))
            .unwrap();
        assert_eq!(other.total_executions, 0);
        assert!(other.stats.is_empty());
    }

    #[test]
    fn telemetry_is_sorted_by_ucb_preview_then_trials() {
        let mut repository = KnowledgeRepository::open_in_memory().unwrap();
        let layer = LearningLayer::new();
        // Same success rate, different trials: fewer trials earn a larger UCB
        // bonus, so they must sort first.
        for _ in 0..4 {
            layer
                .record_execution(
                    &mut repository,
                    &telemetry_row("a", "general", true, false, 0.0),
                )
                .unwrap();
        }
        layer
            .record_execution(
                &mut repository,
                &telemetry_row("b", "general", true, false, 0.0),
            )
            .unwrap();
        let telemetry = layer.get_telemetry(Some(&repository), None).unwrap();
        assert_eq!(telemetry.stats[0].operator_name, "b");
        assert_eq!(telemetry.stats[1].operator_name, "a");
    }

    #[test]
    fn ucb_score_matches_the_closed_form() {
        let layer = LearningLayer::with_parameters(0.35, 0.15, 5000.0);
        let mut repository = KnowledgeRepository::open_in_memory().unwrap();
        for _ in 0..3 {
            layer
                .record_execution(
                    &mut repository,
                    &telemetry_row("analyze_structure", "general", true, false, 2500.0),
                )
                .unwrap();
        }
        layer
            .record_execution(
                &mut repository,
                &telemetry_row("experiment", "general", false, false, 5000.0),
            )
            .unwrap();
        let telemetry = layer.get_telemetry(Some(&repository), None).unwrap();

        let (score, factors) =
            layer.score_operator(ProblemClass::General, "analyze_structure", 0.9, &telemetry);
        let expected_ucb = 0.35 * ((4.0f64 + 1.0).ln() / 4.0).sqrt();
        let expected = 0.9 + 1.0 + expected_ucb - 0.15 * 0.5;
        assert!(
            (score - round6(expected)).abs() < 1e-9,
            "{score} vs {expected}"
        );

        assert_eq!(factors.len(), 4);
        assert_eq!(factors[0].factor, "domain_fit");
        assert_eq!(factors[0].value, 0.9);
        assert_eq!(factors[2].factor, "ucb_exploration");
        assert!((factors[2].value - round6(expected_ucb)).abs() < 1e-9);
        assert_eq!(factors[3].factor, "cost_penalty");
        assert!((factors[3].value - (-0.075)).abs() < 1e-9);
    }

    fn stat(operator: &str, trials: usize, successes: usize) -> OperatorLearningStat {
        OperatorLearningStat {
            operator_name: operator.to_owned(),
            problem_class: "general".to_owned(),
            trials,
            successes,
            verified_yields: 0,
            refutations: 0,
            avg_duration_ms: 0.0,
            avg_cost_score: 0.0,
            success_rate: if trials == 0 {
                0.0
            } else {
                successes as f64 / trials as f64
            },
            ucb_preview_score: 0.0,
            last_updated: String::new(),
        }
    }

    #[test]
    fn thompson_sampling_is_seeded_replay_stable_and_prefers_proven_input() {
        let telemetry = LearningTelemetry {
            total_executions: 20,
            stats: vec![stat("good_op", 10, 9), stat("bad_op", 10, 1)],
        };
        let make_layer =
            || LearningLayer::new().with_strategy_and_seed(BanditStrategy::Thompson, 42);
        let layer = make_layer();
        let (good, factors) =
            layer.score_operator(ProblemClass::General, "good_op", 0.5, &telemetry);
        let (bad, _) = layer.score_operator(ProblemClass::General, "bad_op", 0.5, &telemetry);
        assert!(good > bad, "{good} vs {bad}");
        assert!(
            factors
                .iter()
                .any(|factor| factor.factor == "thompson_sample")
        );
        assert!(
            factors
                .iter()
                .all(|factor| factor.factor != "ucb_exploration")
        );

        // Replay stability: same seed + same telemetry -> same score.
        let replay = make_layer();
        let (good_replay, _) =
            replay.score_operator(ProblemClass::General, "good_op", 0.5, &telemetry);
        assert_eq!(good, good_replay);
    }

    #[test]
    fn beta_sampler_mean_tracks_posterior() {
        // Beta(10, 2) has mean 10/12 ~= 0.833; seeded draws must land near it.
        let layer = LearningLayer::new().with_strategy_and_seed(BanditStrategy::Thompson, 7);
        let draws = 400;
        let mean: f64 = (0..draws)
            .map(|_| layer.beta_sample(10.0, 2.0))
            .sum::<f64>()
            / draws as f64;
        assert!((0.7..0.95).contains(&mean), "beta mean {mean}");
    }

    #[test]
    fn unseen_operator_gets_neutral_empirical_term() {
        let layer = LearningLayer::new();
        let telemetry = LearningTelemetry::default();
        let (score, factors) =
            layer.score_operator(ProblemClass::General, "brand_new", 0.5, &telemetry);
        assert_eq!(score, 0.5);
        assert_eq!(factors[1].value, 0.0);
        assert_eq!(factors[2].value, 0.0);
        assert!(factors[1].explanation.contains("No prior executions"));
    }

    #[test]
    fn stats_map_roundtrips_through_json() {
        let mut repository = KnowledgeRepository::open_in_memory().unwrap();
        let layer = LearningLayer::new();
        layer
            .record_execution(
                &mut repository,
                &telemetry_row("analyze_structure", "graph_matrix", true, true, 10.0),
            )
            .unwrap();
        let map = layer
            .operator_stats_map(ProblemClass::GraphMatrix, Some(&repository))
            .unwrap();
        assert_eq!(map.problem_class, "graph_matrix");
        assert_eq!(map.total_runs, 1);
        let stats = map.operator("analyze_structure").unwrap();
        assert_eq!(stats.trials, 1);
        assert_eq!(stats.verified_yields, 1);
        let json = map.to_json();
        assert_eq!(json["problem_class"], json!("graph_matrix"));
        assert_eq!(json["by_operator"]["analyze_structure"]["trials"], json!(1));
    }

    #[test]
    fn output_labels_are_never_upgraded() {
        let candidate = output(VerificationStatus::Candidate, 1, 10.0, 5);
        let telemetry = ExecutionTelemetry::from_output(ProblemClass::General, &candidate);
        assert!(telemetry.success);
        assert!(!telemetry.verified_yield);
        assert!(!telemetry.refuted);

        let experimental_without_candidates = output(VerificationStatus::Experimental, 0, 10.0, 5);
        assert!(!is_successful_outcome(&experimental_without_candidates));
        let experimental_with_candidates = output(VerificationStatus::Experimental, 2, 10.0, 5);
        assert!(is_successful_outcome(&experimental_with_candidates));

        let verified = output(VerificationStatus::Verified, 1, 10.0, 5);
        let telemetry = ExecutionTelemetry::from_output(ProblemClass::General, &verified);
        assert!(telemetry.verified_yield);

        let refuted = output(VerificationStatus::Refuted, 0, 10.0, 5);
        let telemetry = ExecutionTelemetry::from_output(ProblemClass::General, &refuted);
        assert!(telemetry.success);
        assert!(telemetry.refuted);

        let error = output(VerificationStatus::Error, 0, 10.0, 5);
        assert!(!is_successful_outcome(&error));
    }

    #[test]
    fn cost_score_weights_wall_time_and_iterations() {
        let cheap = output(VerificationStatus::Candidate, 1, 0.0, 0);
        assert_eq!(compute_cost_score(&cheap), 0.0);
        let saturated = output(VerificationStatus::Candidate, 1, 10_000.0, 20_000);
        assert_eq!(compute_cost_score(&saturated), 1.0);
        let mixed = output(VerificationStatus::Candidate, 1, 2500.0, 5000);
        assert_eq!(compute_cost_score(&mixed), round6(0.7 * 0.5 + 0.3 * 0.5));
    }

    #[test]
    fn parameters_are_sanitized() {
        let layer = LearningLayer::with_parameters(f64::NAN, -1.0, 0.0);
        assert_eq!(layer.exploration_c(), DEFAULT_EXPLORATION_C);
        assert_eq!(layer.cost_weight(), 0.0);
        assert_eq!(layer.duration_scale_ms(), 1.0);
        assert_eq!(LearningLayer::new().exploration_c(), 0.35);
    }

    #[test]
    fn incremental_folding_matches_the_batch_aggregate() {
        let mut repository = KnowledgeRepository::open_in_memory().unwrap();
        let layer = LearningLayer::new();
        let rows = vec![
            telemetry_row("analyze_structure", "general", true, false, 100.0),
            telemetry_row("analyze_structure", "general", true, true, 300.0),
            telemetry_row("experiment", "general", false, false, 500.0),
            telemetry_row("analyze_structure", "graph_matrix", true, false, 50.0),
        ];
        for row in &rows {
            layer.record_execution(&mut repository, row).unwrap();
        }
        let batch = layer.get_telemetry(Some(&repository), None).unwrap();
        let mut folded = LearningTelemetry::default();
        for row in &rows {
            layer.fold_execution(&mut folded, row);
        }
        assert_eq!(folded.total_executions, batch.total_executions);
        assert_eq!(folded.stats.len(), batch.stats.len());
        for expected in &batch.stats {
            let actual = folded
                .stats
                .iter()
                .find(|stat| {
                    stat.operator_name == expected.operator_name
                        && stat.problem_class == expected.problem_class
                })
                .expect("the same (operator, class) groups");
            assert_eq!(actual.trials, expected.trials);
            assert_eq!(actual.successes, expected.successes);
            assert_eq!(actual.verified_yields, expected.verified_yields);
            assert_eq!(actual.refutations, expected.refutations);
            assert_eq!(actual.success_rate, expected.success_rate);
            assert!((actual.avg_duration_ms - expected.avg_duration_ms).abs() < 1e-6);
            assert!((actual.avg_cost_score - expected.avg_cost_score).abs() < 1e-6);
            assert!((actual.ucb_preview_score - expected.ucb_preview_score).abs() < 1e-6);
        }
    }
}
