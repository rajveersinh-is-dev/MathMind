//! Adaptive reasoning engine.
//!
//! Rust port of `backend/mathmind/orchestrator/engine.py`: a multi-step loop
//! that classifies the problem, queries Knowledge Memory, scores every viable
//! `(operator, input)` pair with the UCB1 learning layer plus structural
//! context boosts, executes the best operator, folds its findings back into the
//! working context, and optionally verifies formalizable candidates with Lean.
//!
//! # Epistemic guarantees
//!
//! - The aggregate status follows the Python precedence
//!   (`REFUTED` > `VERIFIED` > `CANDIDATE` > `EXPERIMENTAL` > `INCONCLUSIVE`).
//! - `VERIFIED` can only appear when a Lean kernel artifact accepted the
//!   candidate; operators themselves never produce it.
//! - Findings persisted to Knowledge Memory are stored in the tier that
//!   matches their status, so nothing is relabelled across tiers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mathmind_core::schemas::{
    AnalyzeStructureInput, CandidateResult, DuplicatePolicy, EvidenceItem, JsonMap,
    KnowledgeCreateRequest, OperatorOutput, OrchestrateResponse, OrchestrationCheckpoint,
    OrchestrationStep, ResourceBudget, ScalarValue, ScoreFactor, SuggestedOperation,
};
use mathmind_core::{
    KnowledgeTier, LeanVerifyRequest, MathMindError, ProblemClass, ReproducibilityMetadata,
    VerificationArtifactDTO, VerificationStatus,
};
use mathmind_knowledge::time::now_iso;
use mathmind_knowledge::{
    KnowledgeError, KnowledgeRepository, KnowledgeSearchRequest, LeanVerifier,
};
use mathmind_lean::{
    CancellationToken, DEFAULT_MAX_MEMORY_MB, LeanConfig, LeanDiagnostic, LeanError,
    VerifiedArtifact, diagnose_lean_error, verify_lean_code, verify_lean_code_with_cancellation,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::classifier::{
    ProblemClassification, classify_problem, compatibility, domain_compatibility,
};
use crate::error::{OrchestratorError, Result};
use crate::learning::{ExecutionTelemetry, LearningLayer};
use crate::operators::{
    DEFAULT_SEED, KnowledgeHit, OperatorCall, OperatorContext, OperatorKind, OperatorResult,
    analyze_domain, edges_from_json, execute_operator, execution_environment, json_map,
    scalar_matrix, scalar_sequence, sha256_hex, string_map, truncate,
};

/// Maximum accepted problem-dictionary size (mirrors the Python `max_length`).
pub const MAX_PROBLEM_KEYS: usize = 256;
/// Maximum accepted goal length in characters.
pub const MAX_GOAL_CHARS: usize = 65_536;
/// Maximum adaptive steps per orchestration (mirrors the Python schema bound).
pub const MAX_ORCHESTRATION_STEPS: u32 = 15;

fn round6(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    (value * 1_000_000.0).round() / 1_000_000.0
}

// ---------------------------------------------------------------------------
// Request & configuration
// ---------------------------------------------------------------------------

/// Input of one adaptive orchestration.
#[derive(Debug, Clone, PartialEq)]
pub struct OrchestrateRequest {
    /// Structured problem dictionary.
    pub problem: JsonMap,
    /// Optional natural-language goal.
    pub goal: Option<String>,
    /// Maximum number of reasoning steps (1..=15).
    pub max_steps: u32,
    /// Resource limits for the whole orchestration.
    pub budget: ResourceBudget,
    /// Deterministic random seed.
    pub seed: i64,
    /// Checkpoint from a previous partial run of the same request
    /// (`problem`/`goal`/`seed` must fingerprint-match), resumed
    /// without re-executing completed operator calls.
    pub checkpoint: Option<OrchestrationCheckpoint>,
}

impl Default for OrchestrateRequest {
    fn default() -> Self {
        Self {
            problem: JsonMap::new(),
            goal: None,
            max_steps: 5,
            budget: ResourceBudget::default(),
            seed: DEFAULT_SEED,
            checkpoint: None,
        }
    }
}

/// SHA-256 fingerprint binding a checkpoint to one
/// `(problem, goal, seed)` triple, over canonical sorted-key JSON
/// (mirrored by the Python implementation).
fn checkpoint_problem_fingerprint(request: &OrchestrateRequest) -> String {
    let canonical = serde_json::to_string(&json!({
        "goal": request.goal,
        "problem": request.problem,
        "seed": request.seed,
    }))
    .unwrap_or_default();
    let digest = Sha256::digest(canonical.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Snapshot the resumable state after a step (or at run exit).
fn orchestration_checkpoint(
    request: &OrchestrateRequest,
    steps: &[OrchestrationStep],
    executed_signatures: &BTreeSet<(String, String)>,
    iterations_used: u64,
    output_bytes_used: u64,
    budget_exhausted: bool,
) -> OrchestrationCheckpoint {
    OrchestrationCheckpoint {
        version: 1,
        problem_fingerprint: checkpoint_problem_fingerprint(request),
        steps: steps.to_vec(),
        executed_signatures: executed_signatures.iter().cloned().collect(),
        iterations_used,
        output_bytes_used,
        budget_exhausted,
    }
}

impl OrchestrateRequest {
    /// Request for a problem with default goal, steps, budget and seed.
    pub fn new(problem: JsonMap) -> Self {
        Self {
            problem,
            ..Default::default()
        }
    }

    /// Validate the documented bounds.
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_ORCHESTRATION_STEPS).contains(&self.max_steps) {
            return Err(MathMindError::validation(format!(
                "max_steps must be in 1..={MAX_ORCHESTRATION_STEPS}, got {}",
                self.max_steps
            ))
            .into());
        }
        if self.problem.len() > MAX_PROBLEM_KEYS {
            return Err(MathMindError::validation(format!(
                "problem must contain at most {MAX_PROBLEM_KEYS} keys, got {}",
                self.problem.len()
            ))
            .into());
        }
        if let Some(goal) = &self.goal {
            if goal.chars().count() > MAX_GOAL_CHARS {
                return Err(MathMindError::validation(format!(
                    "goal must be at most {MAX_GOAL_CHARS} characters"
                ))
                .into());
            }
        }
        self.budget.validate()?;
        if let Some(checkpoint) = &self.checkpoint {
            if checkpoint.version != 1 {
                return Err(MathMindError::validation(format!(
                    "unsupported checkpoint version {} (expected 1)",
                    checkpoint.version
                ))
                .into());
            }
            if checkpoint.steps.len() > MAX_ORCHESTRATION_STEPS as usize {
                return Err(MathMindError::validation(format!(
                    "checkpoint holds {} steps, more than the maximum {MAX_ORCHESTRATION_STEPS}",
                    checkpoint.steps.len()
                ))
                .into());
            }
        }
        Ok(())
    }

    /// JSON form used in reproducibility records.
    pub fn to_json(&self) -> Value {
        json!({
            "problem": self.problem,
            "goal": self.goal,
            "max_steps": self.max_steps,
            "budget": self.budget,
            "seed": self.seed,
            "checkpoint_fingerprint": self
                .checkpoint
                .as_ref()
                .map(|checkpoint| checkpoint.problem_fingerprint.clone()),
        })
    }
}

/// Engine-level switches.
#[derive(Debug, Clone, PartialEq)]
pub struct OrchestratorConfig {
    /// Persist combined findings into Knowledge Memory at the end of a run.
    pub persist_findings: bool,
    /// Attempt Lean verification of formalizable candidates.
    pub verify_with_lean: bool,
    /// Per-request Lean timeout cap in seconds.
    pub lean_timeout_s: f64,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            persist_findings: false,
            verify_with_lean: true,
            lean_timeout_s: 30.0,
        }
    }
}

impl OrchestratorConfig {
    /// Validate the configuration bounds.
    pub fn validate(&self) -> Result<()> {
        if !(self.lean_timeout_s.is_finite() && (0.5..=120.0).contains(&self.lean_timeout_s)) {
            return Err(MathMindError::validation(format!(
                "lean_timeout_s must be in 0.5..=120, got {}",
                self.lean_timeout_s
            ))
            .into());
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Lean verifier adapter
// ---------------------------------------------------------------------------

/// [`LeanVerifier`] implementation backed by the real Lean 4 process backend
/// in [`mathmind_lean`].
#[derive(Debug, Clone)]
pub struct LeanBackendVerifier {
    config: LeanConfig,
}

impl LeanBackendVerifier {
    /// Adapter for a Lean workspace configuration.
    ///
    /// A zero memory cap is treated as unset and replaced with the Lean
    /// backend default: Lean's `-M` flag cannot express it, and `-M 1` would
    /// fail every run instead of degrading.
    pub fn new(config: LeanConfig) -> Self {
        let mut config = config;
        if config.max_memory_mb == 0 {
            config.max_memory_mb = DEFAULT_MAX_MEMORY_MB;
        }
        Self { config }
    }

    /// Adapter for `workspace` with the Lean backend defaults.
    pub fn from_workspace(workspace: impl Into<std::path::PathBuf>) -> Self {
        Self::new(LeanConfig::new(workspace))
    }

    /// Forward an optional memory cap (MiB) into [`LeanConfig::max_memory_mb`].
    ///
    /// `None` - and `Some(0)`, which Lean's `-M` flag cannot express - keeps
    /// the configuration's current value. A fresh [`LeanConfig`] already
    /// defaults to the backend default, so callers without a memory budget
    /// never have to invent a number.
    pub fn with_max_memory_mb(mut self, max_memory_mb: Option<u64>) -> Self {
        if let Some(limit) = max_memory_mb.filter(|limit| *limit > 0) {
            self.config.max_memory_mb = limit;
        }
        self
    }

    /// Effective memory cap (MiB) forwarded to Lean; never zero.
    pub fn max_memory_mb(&self) -> u64 {
        self.config.max_memory_mb.max(1)
    }

    /// Borrow the underlying configuration.
    pub fn config(&self) -> &LeanConfig {
        &self.config
    }

    /// Run the 4-stage audit directly, preserving [`LeanError`].
    pub fn verify_request(
        &self,
        request: &LeanVerifyRequest,
    ) -> std::result::Result<VerificationArtifactDTO, LeanError> {
        verify_lean_code(request, &self.config)
    }

    /// Run the 4-stage audit and return the sealed artifact only when every
    /// stage passed, preserving [`LeanError`].
    ///
    /// Unlike [`Self::verify_request`], the sealed wrapper cannot represent a
    /// partial or rejected audit: `Ok(None)` means the audit ran (or
    /// short-circuited) and rejected the submission.
    pub fn verify_sealed(
        &self,
        request: &LeanVerifyRequest,
    ) -> std::result::Result<Option<VerifiedArtifact>, LeanError> {
        VerifiedArtifact::verify(request, &self.config)
    }
}

impl LeanVerifier for LeanBackendVerifier {
    fn verify(
        &self,
        request: &LeanVerifyRequest,
    ) -> mathmind_knowledge::Result<VerificationArtifactDTO> {
        verify_lean_code(request, &self.config).map_err(lean_error_to_knowledge)
    }
}

/// Axioms the Lean kernel may legitimately report for a verified theorem
/// (mirrors the knowledge repository's persistence-time allowlist).
pub const STANDARD_LEAN_AXIOMS: [&str; 3] = ["propext", "Classical.choice", "Quot.sound"];

fn lean_error_to_knowledge(error: LeanError) -> KnowledgeError {
    if let LeanError::Cancelled(reason) = &error {
        return KnowledgeError::Domain(
            MathMindError::cancelled(format!("Lean verification cancelled: {reason}"))
                .with_detail("reason", reason.clone()),
        );
    }
    KnowledgeError::Domain(MathMindError::verification(format!(
        "Lean verification failed: {error}"
    )))
}

/// [`LeanVerifier`] that can also observe cooperative cancellation.
///
/// The base trait lives in `mathmind-knowledge`, which cannot depend on
/// `mathmind-lean`; this orchestrator-local subtrait adds the optional
/// cancellation-aware entry point. Implementations that cannot be interrupted
/// inherit the default, which forwards to [`LeanVerifier::verify`].
pub trait CancellableLeanVerifier: LeanVerifier {
    /// Verify `request`, aborting when `cancellation` fires.
    fn verify_with_cancellation(
        &self,
        request: &LeanVerifyRequest,
        cancellation: Option<&CancellationToken>,
    ) -> mathmind_knowledge::Result<VerificationArtifactDTO> {
        let _ = cancellation;
        self.verify(request)
    }
}

impl CancellableLeanVerifier for LeanBackendVerifier {
    fn verify_with_cancellation(
        &self,
        request: &LeanVerifyRequest,
        cancellation: Option<&CancellationToken>,
    ) -> mathmind_knowledge::Result<VerificationArtifactDTO> {
        verify_lean_code_with_cancellation(request, &self.config, cancellation)
            .map_err(lean_error_to_knowledge)
    }
}

/// Adapter for a plain [`LeanVerifier`]: keeps the historical
/// [`ReasoningOrchestrator::with_lean_verifier`] entry point while documenting
/// that such a verifier cannot observe cancellation mid-run.
struct ForwardingVerifier(Box<dyn LeanVerifier>);

impl LeanVerifier for ForwardingVerifier {
    fn verify(
        &self,
        request: &LeanVerifyRequest,
    ) -> mathmind_knowledge::Result<VerificationArtifactDTO> {
        self.0.verify(request)
    }
}

impl CancellableLeanVerifier for ForwardingVerifier {}

// ---------------------------------------------------------------------------
// Orchestrator
// ---------------------------------------------------------------------------

/// Adaptive multi-step reasoning orchestrator integrating the learning layer,
/// Knowledge Memory and Lean verification.
pub struct ReasoningOrchestrator {
    repository: Option<KnowledgeRepository>,
    learning: LearningLayer,
    lean_verifier: Option<Box<dyn CancellableLeanVerifier>>,
    config: OrchestratorConfig,
    seed: i64,
    checkpoint_sink: Option<Arc<dyn Fn(&OrchestrationCheckpoint) + Send + Sync>>,
}

impl Default for ReasoningOrchestrator {
    fn default() -> Self {
        Self::new()
    }
}

impl ReasoningOrchestrator {
    /// Orchestrator without persistence, Lean verification or recorded history.
    pub fn new() -> Self {
        Self {
            repository: None,
            learning: LearningLayer::new(),
            lean_verifier: None,
            config: OrchestratorConfig::default(),
            seed: DEFAULT_SEED,
            checkpoint_sink: None,
        }
    }

    /// Attach a Knowledge Memory repository (also backs learning telemetry).
    pub fn with_repository(mut self, repository: KnowledgeRepository) -> Self {
        self.repository = Some(repository);
        self
    }

    /// Override the learning layer.
    pub fn with_learning(mut self, learning: LearningLayer) -> Self {
        self.learning = learning;
        self
    }

    /// Switch operator selection to seeded Thompson sampling
    /// (opt-in; UCB1 remains the default). The seed makes replays
    /// with identical telemetry reproduce identical choices.
    pub fn with_thompson_sampling(mut self, seed: u64) -> Self {
        self.learning = self
            .learning
            .with_strategy_and_seed(crate::learning::BanditStrategy::Thompson, seed);
        self
    }

    /// Attach a Lean verifier that cannot observe cancellation mid-run.
    ///
    /// Use [`Self::with_cancellable_lean_verifier`] for backends (such as
    /// [`LeanBackendVerifier`]) that can be interrupted while Lean runs.
    pub fn with_lean_verifier(mut self, verifier: Box<dyn LeanVerifier>) -> Self {
        self.lean_verifier = Some(Box::new(ForwardingVerifier(verifier)));
        self
    }

    /// Attach a Lean verifier that observes the orchestration's
    /// [`CancellationToken`] while the backend runs.
    pub fn with_cancellable_lean_verifier(
        mut self,
        verifier: Box<dyn CancellableLeanVerifier>,
    ) -> Self {
        self.lean_verifier = Some(verifier);
        self
    }

    /// Override the engine configuration.
    pub fn with_config(mut self, config: OrchestratorConfig) -> Self {
        self.config = config;
        self
    }

    /// Override the default seed used by direct operator invocations.
    pub fn with_seed(mut self, seed: i64) -> Self {
        self.seed = seed;
        self
    }

    /// Attach a sink invoked with a resumable checkpoint after every
    /// completed orchestration step. This is what makes a run
    /// recoverable after cancellation/interruption: persist the latest
    /// checkpoint and pass it back via
    /// [`OrchestrateRequest::checkpoint`] on the next invocation.
    pub fn with_checkpoint_sink(
        mut self,
        sink: Arc<dyn Fn(&OrchestrationCheckpoint) + Send + Sync>,
    ) -> Self {
        self.checkpoint_sink = Some(sink);
        self
    }

    /// Borrow the attached repository, if any.
    pub fn repository(&self) -> Option<&KnowledgeRepository> {
        self.repository.as_ref()
    }

    /// Mutably borrow the attached repository, if any.
    pub fn repository_mut(&mut self) -> Option<&mut KnowledgeRepository> {
        self.repository.as_mut()
    }

    /// The learning layer in use.
    pub fn learning(&self) -> &LearningLayer {
        &self.learning
    }

    /// The configuration in use.
    pub fn config(&self) -> &OrchestratorConfig {
        &self.config
    }

    /// Execute a single operator call with this engine's integrations, and
    /// record honest telemetry when a repository is attached.
    pub fn invoke_operator(
        &mut self,
        call: &OperatorCall,
        budget: ResourceBudget,
    ) -> Result<OperatorResult> {
        let problem_class = classify_call(call);
        let knowledge_hits = match call {
            OperatorCall::GenerateIntermediateLemmas(input) => {
                self.query_knowledge(&input.target_statement, 3)?
            }
            _ => Vec::new(),
        };
        let learning_stats = match call {
            OperatorCall::RankReasoningPaths(_) => Some(
                self.learning
                    .operator_stats_map(problem_class, self.repository.as_ref())?,
            ),
            _ => None,
        };
        let context = OperatorContext {
            budget,
            seed: self.seed,
            cancellation: None,
            knowledge_hits,
            learning_stats,
        };
        let result = execute_operator(call, &context)?;
        if let Some(repository) = self.repository.as_mut() {
            let telemetry = ExecutionTelemetry::from_output(problem_class, result.output());
            // Telemetry must never turn a successful run into an error.
            let _ = self.learning.record_execution(repository, &telemetry);
        }
        Ok(result)
    }

    /// Attempt Lean verification of every formalizable candidate in `result`.
    ///
    /// A candidate is promoted to [`VerificationStatus::Verified`] only when
    /// the artifact passes the full contract re-check (Lean 4 backend, exit
    /// code 0, no `sorry`, no forbidden constructs, standard axioms only,
    /// matching theorem/statement). Produced artifacts are persisted when a
    /// repository is attached. Returns the artifacts that were produced.
    pub fn verify_operator_result(
        &mut self,
        result: &mut OperatorResult,
        remaining_s: f64,
    ) -> Result<Vec<VerificationArtifactDTO>> {
        self.verify_operator_result_with_cancellation(result, remaining_s, None)
    }

    /// [`Self::verify_operator_result`] with cooperative cancellation.
    ///
    /// The remaining wall budget is treated as a deadline: it is recomputed
    /// before every Lean candidate and the per-candidate timeout is
    /// `min(remaining, lean_timeout_s)`.
    pub fn verify_operator_result_with_cancellation(
        &mut self,
        result: &mut OperatorResult,
        remaining_s: f64,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Vec<VerificationArtifactDTO>> {
        self.config.validate()?;
        check_cancellation(cancellation)?;
        let Some(verifier) = self.lean_verifier.as_ref() else {
            return Ok(Vec::new());
        };
        let artifacts = verify_result_candidates(
            result,
            verifier.as_ref(),
            self.config.lean_timeout_s,
            remaining_s,
            cancellation,
        );
        if let Some(repository) = self.repository.as_mut() {
            for artifact in &artifacts {
                if let Err(error) = repository.save_verification_artifact(artifact) {
                    result.output_mut().known_limitations.push(format!(
                        "Verification artifact {} could not be persisted: {error}",
                        artifact.id
                    ));
                }
            }
        }
        Ok(artifacts)
    }

    /// Run the adaptive reasoning loop on `request`.
    pub fn orchestrate(&mut self, request: &OrchestrateRequest) -> Result<OrchestrateResponse> {
        self.orchestrate_with_cancellation(request, None)
    }

    /// Run the adaptive loop with cooperative cancellation.
    pub fn orchestrate_with_cancellation(
        &mut self,
        request: &OrchestrateRequest,
        cancellation: Option<&CancellationToken>,
    ) -> Result<OrchestrateResponse> {
        request.validate()?;
        self.config.validate()?;
        check_cancellation(cancellation)?;
        let started = Instant::now();

        let classification = classify_problem(&request.problem, request.goal.as_deref());
        let problem_class = classification.problem_class;
        let knowledge_hits =
            self.query_problem_knowledge(&request.problem, request.goal.as_deref())?;
        let mut context = ProblemContext::new(request, &classification, knowledge_hits.clone());

        let candidate_operators: Vec<OperatorKind> = OperatorKind::ALL
            .into_iter()
            .filter(|operator| *operator != OperatorKind::RankReasoningPaths)
            .filter(|operator| {
                domain_compatibility(problem_class)
                    .iter()
                    .any(|(name, _)| *name == operator.as_str())
            })
            .collect();

        let max_steps = request.max_steps.min(MAX_ORCHESTRATION_STEPS);
        // Resume seeding: restore completed steps, re-fold their context
        // effects, and carry cumulative iteration/output counters over.
        // The wall-time budget applies per invocation; the cumulative
        // iteration/output caps span the whole logical run.
        let mut steps: Vec<OrchestrationStep> = Vec::new();
        let mut iterations_used: u64 = 0;
        let mut output_bytes_used: u64 = 0;
        let mut start_step: u32 = 0;
        if let Some(checkpoint) = &request.checkpoint {
            if checkpoint.problem_fingerprint != checkpoint_problem_fingerprint(request) {
                return Err(MathMindError::validation(
                    "checkpoint problem fingerprint does not match this request \
                     (problem/goal/seed); refusing to mix reasoning traces",
                )
                .into());
            }
            if checkpoint.steps.len() > max_steps as usize {
                return Err(MathMindError::validation(format!(
                    "checkpoint holds {} completed steps but max_steps is {max_steps}; \
                     raise max_steps to resume",
                    checkpoint.steps.len()
                ))
                .into());
            }
            for step in &checkpoint.steps {
                let kind = OperatorKind::from_name(&step.operator_name)?;
                update_context_from_output(kind, &step.output, &mut context);
            }
            for (operator_name, signature) in &checkpoint.executed_signatures {
                context
                    .executed_signatures
                    .insert((operator_name.clone(), signature.clone()));
            }
            iterations_used = checkpoint.iterations_used;
            output_bytes_used = checkpoint.output_bytes_used;
            start_step = checkpoint.steps.len() as u32;
            steps = checkpoint.steps.clone();
        }
        let resumed_from = start_step;
        let mut budget_exhausted = false;
        // One telemetry load per orchestration: recorded executions are folded
        // in incrementally instead of re-scanning SQLite on every step.
        let mut telemetry = self
            .learning
            .get_telemetry(self.repository.as_ref(), Some(problem_class))?;

        if request.budget.max_wall_time_s <= 0.05 {
            return Err(OrchestratorError::budget_exceeded(
                request.budget.max_wall_time_s,
                0.0,
            ));
        }

        for step_index in start_step..max_steps {
            check_cancellation(cancellation)?;
            let elapsed = started.elapsed().as_secs_f64();
            let remaining = request.budget.max_wall_time_s - elapsed;
            if remaining <= 0.05 {
                if steps.is_empty() {
                    return Err(OrchestratorError::budget_exceeded(
                        request.budget.max_wall_time_s,
                        elapsed,
                    ));
                }
                budget_exhausted = true;
                break;
            }
            // Cumulative caps: each step receives only what earlier steps did
            // not consume, so the orchestration cannot multiply them.
            let remaining_iterations = request
                .budget
                .max_iterations
                .saturating_sub(iterations_used);
            if remaining_iterations == 0 {
                budget_exhausted = true;
                break;
            }
            let remaining_output_bytes = request
                .budget
                .max_output_bytes
                .saturating_sub(output_bytes_used);
            if remaining_output_bytes < 1024 {
                budget_exhausted = true;
                break;
            }
            let step_budget = ResourceBudget {
                max_wall_time_s: remaining.max(0.05),
                max_iterations: remaining_iterations,
                max_output_bytes: remaining_output_bytes,
                ..request.budget.clone()
            };

            let mut scored: Vec<(f64, OperatorKind, OperatorCall, Vec<ScoreFactor>)> = Vec::new();
            for operator in &candidate_operators {
                let Some(call) = build_operator_input(*operator, &context) else {
                    continue;
                };
                let signature = call.signature();
                if context
                    .executed_signatures
                    .contains(&(operator.as_str().to_owned(), signature))
                {
                    continue;
                }
                let base_fit = compatibility(problem_class, operator.as_str());
                let boost = context
                    .boosts
                    .get(operator.as_str())
                    .copied()
                    .unwrap_or(0.0);
                let repeat_penalty = if context
                    .executed_operators
                    .iter()
                    .any(|name| name == operator.as_str())
                {
                    -0.35
                } else {
                    0.0
                };
                let effective_fit = (base_fit + boost + repeat_penalty).max(0.0);
                let (total_score, mut factors) = self.learning.score_operator(
                    problem_class,
                    operator.as_str(),
                    effective_fit,
                    &telemetry,
                );
                if boost != 0.0 || repeat_penalty != 0.0 {
                    factors.push(ScoreFactor {
                        factor: "adaptive_context_shift".to_owned(),
                        value: round6(boost + repeat_penalty),
                        weight: 1.0,
                        explanation: format!(
                            "Adaptive state adjustment after prior steps {:?}.",
                            context.executed_operators
                        ),
                    });
                }
                scored.push((total_score, *operator, call, factors));
            }
            if scored.is_empty() {
                break;
            }
            scored.sort_by(|left, right| {
                right
                    .0
                    .total_cmp(&left.0)
                    .then_with(|| left.1.as_str().cmp(right.1.as_str()))
            });
            let (_, chosen_operator, chosen_call, rationale) = scored.remove(0);
            context
                .executed_signatures
                .insert((chosen_operator.as_str().to_owned(), chosen_call.signature()));

            let operator_context = OperatorContext {
                budget: step_budget,
                seed: request.seed,
                cancellation: cancellation.cloned(),
                knowledge_hits: context.knowledge_hits.clone(),
                learning_stats: None,
            };
            let mut result = match execute_operator(&chosen_call, &operator_context) {
                Ok(result) => result,
                Err(error) => {
                    if let Some(repository) = self.repository.as_mut() {
                        let reproducibility =
                            error_reproducibility(&chosen_call, &error, request.seed);
                        let failure_record = ExecutionTelemetry::failure(
                            chosen_operator.as_str(),
                            problem_class,
                            format!(
                                "{} error: {}",
                                chosen_operator.as_str(),
                                truncate(&error.to_string(), 120)
                            ),
                            reproducibility,
                        );
                        if self
                            .learning
                            .record_execution(repository, &failure_record)
                            .is_ok()
                        {
                            self.learning
                                .fold_execution(&mut telemetry, &failure_record);
                        }
                    }
                    if error.is_budget_exceeded() && !steps.is_empty() {
                        budget_exhausted = true;
                        break;
                    }
                    return Err(error);
                }
            };

            if self.config.verify_with_lean {
                let remaining =
                    (request.budget.max_wall_time_s - started.elapsed().as_secs_f64()).max(0.0);
                self.verify_operator_result_with_cancellation(
                    &mut result,
                    remaining,
                    cancellation,
                )?;
            }
            check_cancellation(cancellation)?;

            if let Some(repository) = self.repository.as_mut() {
                let record = ExecutionTelemetry::from_output(problem_class, result.output());
                if self.learning.record_execution(repository, &record).is_ok() {
                    self.learning.fold_execution(&mut telemetry, &record);
                }
            }

            let output = result.into_output();
            let serialized_len = serde_json::to_vec(&output)
                .map(|bytes| bytes.len() as u64)
                .unwrap_or(0);
            iterations_used =
                iterations_used.saturating_add(output.computational_cost.iterations.max(1));
            output_bytes_used = output_bytes_used.saturating_add(serialized_len);
            update_context_from_output(chosen_operator, &output, &mut context);
            steps.push(OrchestrationStep {
                step_index,
                operator_name: chosen_operator.as_str().to_owned(),
                rationale_breakdown: rationale,
                output,
            });

            // Emit a resumable checkpoint after every completed step so
            // an interrupted run can be resumed from the sink's latest
            // snapshot instead of losing the reasoning trace.
            if let Some(sink) = &self.checkpoint_sink {
                sink(&orchestration_checkpoint(
                    request,
                    &steps,
                    &context.executed_signatures,
                    iterations_used,
                    output_bytes_used,
                    budget_exhausted,
                ));
            }

            // Wall time is re-checked after the step (including the final one).
            if started.elapsed().as_secs_f64() > request.budget.max_wall_time_s {
                budget_exhausted = true;
                break;
            }
        }

        let elapsed_at_exit = started.elapsed().as_secs_f64();
        if elapsed_at_exit > request.budget.max_wall_time_s {
            budget_exhausted = true;
        }
        if budget_exhausted && steps.is_empty() {
            return Err(OrchestratorError::budget_exceeded(
                request.budget.max_wall_time_s,
                elapsed_at_exit,
            ));
        }

        let statuses: Vec<VerificationStatus> = steps
            .iter()
            .map(|step| step.output.verification_status)
            .collect();
        let final_status = combine_verification_status(&statuses);

        let mut suggested_next: Vec<SuggestedOperation> = Vec::new();
        let mut seen_suggestions: BTreeSet<String> = BTreeSet::new();
        for step in steps.iter().rev() {
            for suggestion in &step.output.suggested_next_operations {
                if seen_suggestions.insert(suggestion.operator_name.clone()) {
                    suggested_next.push(suggestion.clone());
                }
            }
        }
        suggested_next.truncate(5);

        let combined = combine_step_findings(&steps);
        let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
        let operator_chain = steps
            .iter()
            .map(|step| step.operator_name.clone())
            .collect::<Vec<_>>();
        let chain_text = if operator_chain.is_empty() {
            "none".to_owned()
        } else {
            operator_chain.join(" -> ")
        };
        let mut summary = format!(
            "Classified problem as '{}' (knowledge hits={}). Executed {} adaptive step(s) [{}] with final status {}. Combined {} unique finding(s) ({}).",
            problem_class.as_str(),
            knowledge_hits.len(),
            steps.len(),
            chain_text,
            final_status.as_str(),
            combined.candidates.len(),
            combined.status.as_str(),
        );
        if budget_exhausted {
            summary.push_str(
                " Stopped early due to the cumulative resource budget (wall time, iterations or output size).",
            );
        }
        if resumed_from > 0 {
            summary.push_str(&format!(
                " Resumed from a checkpoint with {resumed_from} prior step(s); completed operator calls were not re-executed."
            ));
        }

        let reproducibility = ReproducibilityMetadata {
            input: request.to_json(),
            algorithm: "adaptive_reasoning_orchestrator".to_owned(),
            algorithm_version: "1.0.0".to_owned(),
            parameters: json_map(vec![
                ("problem_class", json!(problem_class.as_str())),
                ("max_steps", json!(max_steps)),
                ("knowledge_hits", json!(knowledge_hits.len())),
            ]),
            random_seed: Some(request.seed),
            output: json!({
                "step_count": steps.len(),
                "operator_chain": operator_chain,
                "final_status": final_status.as_str(),
                "knowledge_hit_ids": knowledge_hits.iter().map(|hit| hit.id.clone()).collect::<Vec<_>>(),
                "combined_findings": combined.candidates.len(),
                "combined_status": combined.status.as_str(),
                "budget_exhausted": budget_exhausted,
                "resumed_from_steps": resumed_from,
            }),
            execution_environment: execution_environment(),
            verification_status: final_status,
            intermediate_artifacts: Vec::new(),
            timestamp: now_iso(),
            duration_ms: wall_ms,
        };

        let checkpoint = if steps.is_empty() {
            None
        } else {
            Some(orchestration_checkpoint(
                request,
                &steps,
                &context.executed_signatures,
                iterations_used,
                output_bytes_used,
                budget_exhausted,
            ))
        };

        let response = OrchestrateResponse {
            orchestration_id: orchestration_id(),
            problem_class,
            steps,
            final_verification_status: final_status,
            summary,
            checkpoint,
            suggested_next_operations: suggested_next,
            reproducibility,
        };

        if self.config.persist_findings {
            self.persist_findings(&response)?;
        }
        Ok(response)
    }

    /// Query Knowledge Memory for a free-text query, keeping hits with score
    /// `>= 0.15` (the Python retrieval threshold).
    pub fn query_knowledge(&self, query: &str, limit: usize) -> Result<Vec<KnowledgeHit>> {
        let Some(repository) = self.repository.as_ref() else {
            return Ok(Vec::new());
        };
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let response = repository.search_knowledge(&KnowledgeSearchRequest {
            query: Some(query.to_owned()),
            limit: limit.clamp(1, 200),
            ..Default::default()
        })?;
        Ok(response
            .results
            .into_iter()
            .filter(|search_match| search_match.score >= 0.15)
            // Supporting premises only: REJECTED_OR_INVALID_RESULTS holds
            // refuted claims and failed runs and must never become a premise.
            .filter(|search_match| {
                matches!(
                    search_match.item.tier,
                    KnowledgeTier::VerifiedKnowledge
                        | KnowledgeTier::CandidateKnowledge
                        | KnowledgeTier::ExperimentalEvidence
                )
            })
            .map(|search_match| KnowledgeHit::from_search_match(&search_match))
            .collect())
    }

    fn query_problem_knowledge(
        &self,
        problem: &JsonMap,
        goal: Option<&str>,
    ) -> Result<Vec<KnowledgeHit>> {
        let mut parts: Vec<String> = Vec::new();
        for key in ["conjecture", "expression", "target_statement", "title"] {
            if let Some(text) = problem.get(key).and_then(Value::as_str) {
                if !text.is_empty() {
                    parts.push(text.to_owned());
                }
            }
        }
        if let Some(goal) = goal {
            parts.push(goal.to_owned());
        }
        self.query_knowledge(&parts.join(" "), 5)
    }

    /// Persist the combined findings of `response` into the tier matching each
    /// candidate's verification status. Returns the number of newly stored
    /// items.
    pub fn persist_findings(&mut self, response: &OrchestrateResponse) -> Result<usize> {
        let Some(repository) = self.repository.as_mut() else {
            return Ok(0);
        };
        let combined = combine_step_findings(&response.steps);
        let mut stored = 0usize;
        for candidate in combined.candidates {
            let status = candidate.verification_status;
            let tier = tier_for_status(status);
            let statement_text = if candidate.canonical_form.trim().is_empty() {
                candidate.expression.clone()
            } else {
                candidate.canonical_form.clone()
            };
            if statement_text.trim().is_empty() {
                continue;
            }
            let mut payload = candidate.metadata.clone();
            payload.insert(
                "orchestration_id".to_owned(),
                json!(response.orchestration_id),
            );
            payload.insert("operator_domain".to_owned(), json!(candidate.domain));
            let verification_artifact_id = payload
                .get("artifact_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let mut reproducibility = response.reproducibility.clone();
            reproducibility.verification_status = status;
            let request = KnowledgeCreateRequest {
                title: candidate.title,
                domain: candidate.domain,
                tier,
                verification_status: status,
                statement_text: statement_text.clone(),
                canonical_form: Some(candidate.canonical_form),
                structural_fingerprint: None,
                payload,
                reproducibility,
                verification_artifact_id,
                dependencies: Vec::new(),
                on_duplicate: DuplicatePolicy::ReturnExisting,
            };
            request.validate()?;
            let (_, created) = repository.create_item_with_status(&request)?;
            if created {
                stored += 1;
            }
        }
        Ok(stored)
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn check_cancellation(cancellation: Option<&CancellationToken>) -> Result<()> {
    if let Some(token) = cancellation {
        if token.is_cancelled() {
            return Err(OrchestratorError::cancelled(
                token
                    .reason()
                    .unwrap_or_else(|| "Operation cancelled".to_owned()),
            ));
        }
    }
    Ok(())
}

fn orchestration_id() -> String {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!(
        "orch_{}",
        &sha256_hex(&format!("orchestration::{stamp}"))[..16]
    )
}

/// Aggregate status using the Python precedence:
/// `REFUTED` > `VERIFIED` > `CANDIDATE` > `EXPERIMENTAL` > `INCONCLUSIVE`.
pub fn combine_verification_status(statuses: &[VerificationStatus]) -> VerificationStatus {
    if statuses.contains(&VerificationStatus::Refuted) {
        VerificationStatus::Refuted
    } else if statuses.contains(&VerificationStatus::Verified) {
        VerificationStatus::Verified
    } else if statuses.contains(&VerificationStatus::Candidate) {
        VerificationStatus::Candidate
    } else if statuses.contains(&VerificationStatus::Experimental) {
        VerificationStatus::Experimental
    } else {
        VerificationStatus::Inconclusive
    }
}

fn candidate_status_rank(status: VerificationStatus) -> u8 {
    match status {
        VerificationStatus::Refuted => 5,
        VerificationStatus::Verified => 4,
        VerificationStatus::Candidate => 3,
        VerificationStatus::Experimental => 2,
        VerificationStatus::Inconclusive => 1,
        VerificationStatus::Error => 0,
    }
}

/// Combine two statuses for the same statement. A refutation always wins (we
/// never claim a statement verified while another run refuted it); `VERIFIED`
/// beats unverified evidence; `ERROR` is the weakest label.
pub fn combine_candidate_status(
    left: VerificationStatus,
    right: VerificationStatus,
) -> VerificationStatus {
    if left == right {
        return left;
    }
    if candidate_status_rank(left) >= candidate_status_rank(right) {
        left
    } else {
        right
    }
}

/// Tier that may legally store a given status (the anti-conflation matrix).
pub fn tier_for_status(status: VerificationStatus) -> KnowledgeTier {
    match status {
        VerificationStatus::Verified => KnowledgeTier::VerifiedKnowledge,
        VerificationStatus::Candidate => KnowledgeTier::CandidateKnowledge,
        VerificationStatus::Experimental | VerificationStatus::Inconclusive => {
            KnowledgeTier::ExperimentalEvidence
        }
        VerificationStatus::Refuted | VerificationStatus::Error => {
            KnowledgeTier::RejectedOrInvalidResults
        }
    }
}

/// De-duplicated, combined findings across orchestration steps.
#[derive(Debug, Clone, PartialEq)]
pub struct CombinedFindings {
    /// Candidates merged by canonical form.
    pub candidates: Vec<CandidateResult>,
    /// De-duplicated evidence items.
    pub evidence: Vec<EvidenceItem>,
    /// Explanations, de-duplicated in first-seen order.
    pub explanations: Vec<String>,
    /// Combined epistemic status.
    pub status: VerificationStatus,
}

impl Default for CombinedFindings {
    fn default() -> Self {
        Self::empty()
    }
}

impl CombinedFindings {
    /// Default combined status when nothing ran.
    pub fn empty() -> Self {
        Self {
            candidates: Vec::new(),
            evidence: Vec::new(),
            explanations: Vec::new(),
            status: VerificationStatus::Inconclusive,
        }
    }
}

/// Identity of a finding claim used for de-duplication.
///
/// `canonical_form` alone is a heuristic alias, not an identity: different
/// domains or different statements can canonicalize to the same text. The key
/// therefore includes the normalized domain, the normalized canonical form and
/// the normalized expression, so only genuinely matching claims merge.
fn claim_key(candidate: &CandidateResult) -> (String, String, String) {
    let canonical = if candidate.canonical_form.trim().is_empty() {
        candidate.expression.trim()
    } else {
        candidate.canonical_form.trim()
    };
    (
        candidate.domain.trim().to_lowercase(),
        normalized_claim(canonical),
        normalized_claim(&candidate.expression),
    )
}

/// Whitespace-insensitive claim text. Case is preserved so that `X` and `x`
/// are not conflated.
fn normalized_claim(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// Merge compatible findings from all steps: identical claims (same domain and
/// normalized statement) are combined (highest score, strongest status, union
/// of conditions), evidence and explanations are de-duplicated.
pub fn combine_step_findings(steps: &[OrchestrationStep]) -> CombinedFindings {
    if steps.is_empty() {
        return CombinedFindings::empty();
    }
    let mut order: Vec<(String, String, String)> = Vec::new();
    let mut merged: BTreeMap<(String, String, String), CandidateResult> = BTreeMap::new();
    let mut evidence: Vec<EvidenceItem> = Vec::new();
    let mut seen_evidence: BTreeSet<(String, String)> = BTreeSet::new();
    let mut explanations: Vec<String> = Vec::new();

    for step in steps {
        for candidate in &step.output.candidates {
            let key = claim_key(candidate);
            match merged.get_mut(&key) {
                Some(existing) => {
                    existing.score = existing.score.max(candidate.score);
                    existing.verification_status = combine_candidate_status(
                        existing.verification_status,
                        candidate.verification_status,
                    );
                    for condition in &candidate.holding_conditions {
                        if !existing.holding_conditions.contains(condition) {
                            existing.holding_conditions.push(condition.clone());
                        }
                    }
                    if existing.formalizable_lean.is_none() {
                        existing.formalizable_lean = candidate.formalizable_lean.clone();
                    }
                    for (metadata_key, metadata_value) in &candidate.metadata {
                        if metadata_key == "artifact_id" {
                            // An artifact may only stay attached to the claim
                            // it was produced for: keep the first one and
                            // record any other instead of overwriting it.
                            match existing.metadata.get("artifact_id") {
                                Some(existing_id) if existing_id != metadata_value => {
                                    let merged_ids = existing
                                        .metadata
                                        .entry("merged_artifact_ids".to_owned())
                                        .or_insert_with(|| json!([]));
                                    if let Value::Array(ids) = merged_ids {
                                        if !ids.contains(metadata_value) {
                                            ids.push(metadata_value.clone());
                                        }
                                    }
                                }
                                Some(_) => {}
                                None => {
                                    existing
                                        .metadata
                                        .insert(metadata_key.clone(), metadata_value.clone());
                                }
                            }
                            continue;
                        }
                        existing
                            .metadata
                            .entry(metadata_key.clone())
                            .or_insert_with(|| metadata_value.clone());
                    }
                    let combined_from = existing
                        .metadata
                        .entry("combined_from".to_owned())
                        .or_insert_with(|| json!([]));
                    if let Value::Array(ids) = combined_from {
                        ids.push(json!(candidate.id));
                    }
                }
                None => {
                    order.push(key.clone());
                    merged.insert(key, candidate.clone());
                }
            }
        }
        for item in &step.output.evidence {
            if seen_evidence.insert((item.kind.clone(), item.description.clone())) {
                evidence.push(item.clone());
            }
        }
        for explanation in &step.output.mathematical_explanations {
            if !explanations.contains(explanation) {
                explanations.push(explanation.clone());
            }
        }
    }

    let candidates: Vec<CandidateResult> = order
        .into_iter()
        .filter_map(|key| merged.remove(&key))
        .collect();
    let status = if candidates.is_empty() {
        combine_verification_status(
            &steps
                .iter()
                .map(|step| step.output.verification_status)
                .collect::<Vec<_>>(),
        )
    } else {
        combine_verification_status(
            &candidates
                .iter()
                .map(|candidate| candidate.verification_status)
                .collect::<Vec<_>>(),
        )
    };
    CombinedFindings {
        candidates,
        evidence,
        explanations,
        status,
    }
}

/// Human-readable summary of a selection rationale.
pub fn explain_rationale(factors: &[ScoreFactor]) -> String {
    factors
        .iter()
        .map(|factor| {
            format!(
                "{}={:+.6} (weight {})",
                factor.factor, factor.value, factor.weight
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn classify_call(call: &OperatorCall) -> ProblemClass {
    let problem = match call {
        OperatorCall::RankReasoningPaths(input) => Some(&input.problem),
        OperatorCall::AbstractProblem(input) => Some(&input.problem),
        OperatorCall::RefineAbstraction(input) => Some(&input.problem),
        _ => None,
    };
    match problem {
        Some(problem) => classify_problem(problem, None).problem_class,
        None => {
            let value = call.input_value();
            let map: JsonMap = value
                .as_object()
                .map(|object| {
                    object
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect()
                })
                .unwrap_or_default();
            classify_problem(&map, None).problem_class
        }
    }
}

fn error_reproducibility(
    call: &OperatorCall,
    error: &OrchestratorError,
    seed: i64,
) -> ReproducibilityMetadata {
    ReproducibilityMetadata {
        input: call.input_value(),
        algorithm: format!("operator_{}", call.kind().as_str()),
        algorithm_version: "1.0.0".to_owned(),
        parameters: JsonMap::new(),
        random_seed: Some(seed),
        output: json!({"error": error.to_string()}),
        execution_environment: execution_environment(),
        verification_status: VerificationStatus::Error,
        intermediate_artifacts: Vec::new(),
        timestamp: now_iso(),
        duration_ms: 0.0,
    }
}

fn extract_theorem_name(lean_source: &str) -> Option<String> {
    let mut tokens = lean_source.split_whitespace();
    while let Some(token) = tokens.next() {
        if token == "theorem" {
            return tokens.next().map(str::to_owned);
        }
    }
    None
}

/// Normalize a theorem constant for the artifact/request binding check
/// (`@Foo.t`, `_root_.Foo.t` and `Foo.t` are the same declaration).
fn normalized_theorem_name(name: &str) -> &str {
    let name = name.trim();
    let name = name.strip_prefix('@').unwrap_or(name);
    name.strip_prefix("_root_.").unwrap_or(name).trim()
}

/// Every way `artifact` fails the full Lean contract for the request.
///
/// The promotion gate re-checks the artifact instead of trusting its
/// `verified` boolean: [`LeanVerifier`] is a public trait, so a mock or future
/// backend must not be able to mint a `VERIFIED` candidate in the response.
fn artifact_contract_violations(
    artifact: &VerificationArtifactDTO,
    theorem_name: &str,
    expected_statement: &str,
) -> Vec<String> {
    let mut violations: Vec<String> = Vec::new();
    if !artifact.verified {
        violations.push("verified=false".to_owned());
    }
    if artifact.backend != "lean4" {
        violations.push(format!(
            "backend={:?} (expected \"lean4\")",
            artifact.backend
        ));
    }
    if artifact.exit_code != 0 {
        violations.push(format!("exit_code={}", artifact.exit_code));
    }
    if artifact.has_sorry {
        violations.push("has_sorry=true".to_owned());
    }
    if !artifact.forbidden_constructs.is_empty() {
        violations.push(format!(
            "forbidden_constructs={:?}",
            artifact.forbidden_constructs
        ));
    }
    if !artifact.unintended_axioms.is_empty() {
        violations.push(format!(
            "unintended_axioms={:?}",
            artifact.unintended_axioms
        ));
    }
    let unexpected_axioms: Vec<&str> = artifact
        .axioms_used
        .iter()
        .map(String::as_str)
        .filter(|axiom| !STANDARD_LEAN_AXIOMS.contains(axiom))
        .collect();
    if !unexpected_axioms.is_empty() {
        violations.push(format!("non_standard_axioms={unexpected_axioms:?}"));
    }
    if !artifact.statement_matched {
        violations.push("statement_matched=false".to_owned());
    }
    if normalized_theorem_name(&artifact.theorem_name) != normalized_theorem_name(theorem_name) {
        violations.push(format!(
            "theorem_name={:?} (expected {theorem_name:?})",
            artifact.theorem_name
        ));
    }
    if artifact.expected_statement.trim() != expected_statement.trim() {
        violations.push(format!(
            "expected_statement={:?} (expected {:?})",
            artifact.expected_statement,
            expected_statement.trim()
        ));
    }
    violations
}

/// JSON form of one structured Lean diagnostic.
///
/// Stored in candidate metadata so downstream consumers can react to the
/// category instead of re-parsing the human-readable limitation text.
fn lean_diagnostic_json(diagnostic: &LeanDiagnostic) -> Value {
    json!({
        "category": diagnostic.category.as_str(),
        "summary": diagnostic.summary,
        "hint": diagnostic.hint,
        "evidence": diagnostic.evidence,
    })
}

/// Fold [`diagnose_lean_error`] hints for raw Lean output into the run.
///
/// Every recognized category becomes one limitation line (category, summary,
/// repair hint and evidence) and the structured form is attached to
/// `candidate.metadata["lean_diagnostics"]`. Unrecognized output changes
/// nothing, so the existing free-text limitation stays the only record.
fn record_lean_diagnostics(
    scope: &str,
    stderr: &str,
    stdout: &str,
    candidate: &mut CandidateResult,
    limitations: &mut Vec<String>,
) {
    let diagnostics = diagnose_lean_error(stderr, stdout);
    if diagnostics.is_empty() {
        return;
    }
    for diagnostic in &diagnostics {
        let evidence = if diagnostic.evidence.is_empty() {
            String::new()
        } else {
            format!(" Evidence: {}.", diagnostic.evidence.join(" | "))
        };
        limitations.push(format!(
            "Lean diagnostic for '{scope}' [{}]: {}. Hint: {}{evidence}",
            diagnostic.category.as_str(),
            diagnostic.summary,
            diagnostic.hint,
        ));
    }
    candidate.metadata.insert(
        "lean_diagnostics".to_owned(),
        Value::Array(diagnostics.iter().map(lean_diagnostic_json).collect()),
    );
}

/// Tactics tried, in order, to complete a bare theorem-header candidate
/// (a skeleton with no proof term). Every attempt is gated by the full
/// Lean artifact contract in [`artifact_contract_violations`]; a tactic
/// "success" without a passing kernel artifact never promotes a
/// candidate. `ring` is deliberately excluded: the bundled workspace is
/// core-only and `ring` is unavailable there (verified empirically —
/// it fails elaboration and surfaces a synthetic `sorryAx`).
const PROOF_ATTEMPT_TACTICS: [&str; 3] = ["omega", "simp", "decide"];

/// Expected statement for a bare-header proof attempt, taken from the
/// candidate's own header: everything after `theorem <name>` (the
/// binder groups plus `: body`, or just `body` when there are no
/// binders). The Lean verifier's binder-header rewrite turns the
/// binder form into a `forall` for its clean-context comparison.
/// Returns `None` when no usable header follows the theorem name, in
/// which case the caller falls back to the canonical expected text.
fn bare_header_expected_statement(lean_source: &str, theorem_name: &str) -> Option<String> {
    let mut search_from = 0usize;
    while let Some(relative) = lean_source[search_from..].find("theorem") {
        let idx = search_from + relative;
        let after_keyword = lean_source[idx + "theorem".len()..].trim_start();
        if let Some(after_name) = after_keyword.strip_prefix(theorem_name) {
            let separator_ok = after_name
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || c == '(' || c == ':');
            if separator_ok {
                let tail = after_name.trim();
                let expected = tail.strip_prefix(':').map_or(tail, str::trim);
                return (!expected.is_empty()).then(|| expected.to_owned());
            }
        }
        search_from = idx + "theorem".len();
    }
    None
}

fn verify_result_candidates(
    result: &mut OperatorResult,
    verifier: &dyn CancellableLeanVerifier,
    lean_timeout_s: f64,
    remaining_s: f64,
    cancellation: Option<&CancellationToken>,
) -> Vec<VerificationArtifactDTO> {
    let mut artifacts: Vec<VerificationArtifactDTO> = Vec::new();
    let output = result.output_mut();
    let mut verified_any = false;
    let mut new_limitations: Vec<String> = Vec::new();
    let mut new_evidence: Vec<EvidenceItem> = Vec::new();
    // The remaining wall budget is a deadline: it is recomputed before every
    // candidate instead of being handed out unchanged to each one. NaN is
    // treated as an exhausted budget (Duration::from_secs_f64 would panic).
    let remaining = if remaining_s.is_nan() {
        0.0
    } else {
        remaining_s.clamp(0.0, 120.0)
    };
    let deadline = Instant::now() + Duration::from_secs_f64(remaining);

    for index in 0..output.candidates.len() {
        if let Some(token) = cancellation {
            if token.is_cancelled() {
                new_limitations
                    .push("Lean verification stopped: orchestration was cancelled.".to_owned());
                break;
            }
        }
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f64();
        if remaining <= 0.5 {
            new_limitations
                .push("Lean verification stopped: wall-time budget exhausted.".to_owned());
            break;
        }
        let candidate = &mut output.candidates[index];
        if candidate.verification_status == VerificationStatus::Verified {
            candidate.verification_status = VerificationStatus::Candidate;
            if let Some(artifact_id) = candidate.metadata.remove("artifact_id") {
                candidate
                    .metadata
                    .insert("downgraded_artifact_id".to_owned(), artifact_id);
            }
            new_limitations.push(format!(
                "Candidate '{}' claimed VERIFIED before this Lean check; downgraded to CANDIDATE (operators cannot mint VERIFIED).",
                candidate.id
            ));
        }
        if candidate.verification_status == VerificationStatus::Refuted {
            continue;
        }
        let Some(lean_source) = candidate.formalizable_lean.clone() else {
            continue;
        };
        let Some(theorem_name) = extract_theorem_name(&lean_source) else {
            new_limitations.push(format!(
                "Skipped Lean verification of candidate '{}': skeleton declares no named theorem.",
                candidate.id
            ));
            continue;
        };
        let canonical_expected = if candidate.canonical_form.trim().is_empty() {
            candidate.expression.clone()
        } else {
            candidate.canonical_form.clone()
        };
        // Proof-attempt v1: a bare theorem header (skeleton with no proof
        // term) is completed with each bounded tactic in turn; every
        // attempt must still pass the full artifact contract below
        // before a candidate is promoted. Complete proofs keep the
        // single-attempt path with the canonical expected statement.
        let bare_header = !lean_source.contains(":=");
        let attempts: Vec<(Option<&'static str>, String, String)> = if bare_header {
            match bare_header_expected_statement(&lean_source, &theorem_name) {
                Some(header_expected) => PROOF_ATTEMPT_TACTICS
                    .iter()
                    .map(|tactic| {
                        (
                            Some(*tactic),
                            format!("{lean_source} := by {tactic}"),
                            header_expected.clone(),
                        )
                    })
                    .collect(),
                None => vec![(None, lean_source.clone(), canonical_expected)],
            }
        } else {
            vec![(None, lean_source.clone(), canonical_expected)]
        };
        let mut attempt_failures: Vec<String> = Vec::new();
        let mut last_failed_artifact: Option<VerificationArtifactDTO> = None;
        for (tactic, attempt_source, expected_statement) in attempts {
            if let Some(token) = cancellation {
                if token.is_cancelled() {
                    new_limitations
                        .push("Lean verification stopped: orchestration was cancelled.".to_owned());
                    break;
                }
            }
            let attempt_remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_secs_f64();
            if attempt_remaining <= 0.5 {
                new_limitations
                    .push("Lean verification stopped: wall-time budget exhausted.".to_owned());
                break;
            }
            let request = LeanVerifyRequest {
                lean_source: attempt_source,
                theorem_name: theorem_name.clone(),
                expected_statement: expected_statement.clone(),
                knowledge_item_id: None,
                timeout_s: attempt_remaining.min(lean_timeout_s).clamp(0.5, 120.0),
            };
            match verifier.verify_with_cancellation(&request, cancellation) {
                Ok(artifact) => {
                    let violations =
                        artifact_contract_violations(&artifact, &theorem_name, &expected_statement);
                    if violations.is_empty() {
                        candidate.verification_status = VerificationStatus::Verified;
                        candidate
                            .metadata
                            .insert("artifact_id".to_owned(), json!(artifact.id));
                        candidate
                            .metadata
                            .insert("theorem_name".to_owned(), json!(theorem_name));
                        if let Some(tactic) = tactic {
                            candidate
                                .metadata
                                .insert("proof_tactic".to_owned(), json!(tactic));
                        }
                        verified_any = true;
                        let tactic_note = match tactic {
                            Some(tactic) => {
                                format!(" Proof completed by attempted tactic '{tactic}'.")
                            }
                            None => String::new(),
                        };
                        new_evidence.push(EvidenceItem {
                            kind: "lean_kernel_verification".to_owned(),
                            description: format!(
                                "Lean 4 kernel check passed for theorem '{theorem_name}' (axioms: {:?}).{tactic_note}",
                                artifact.axioms_used
                            ),
                            symbolic_check: Some(true),
                            numerical_trials: None,
                            counterexample: None,
                            data: json_map(vec![
                                ("artifact_id", json!(artifact.id)),
                                ("theorem_name", json!(theorem_name)),
                                ("axioms_used", json!(artifact.axioms_used)),
                                ("statement_matched", json!(artifact.statement_matched)),
                                ("unintended_axioms", json!(artifact.unintended_axioms)),
                            ]),
                        });
                        artifacts.push(artifact);
                        last_failed_artifact = None;
                        break;
                    }
                    if let Some(tactic) = tactic {
                        attempt_failures
                            .push(format!("{tactic} rejected: {}", violations.join(", ")));
                        last_failed_artifact = Some(artifact);
                    } else {
                        new_limitations.push(format!(
                            "Lean verification rejected '{theorem_name}': {}.",
                            violations.join(", ")
                        ));
                        // The artifact carries Lean's raw streams even when the
                        // audit rejected it, so real repair hints can be derived.
                        record_lean_diagnostics(
                            &theorem_name,
                            &artifact.stderr,
                            &artifact.stdout,
                            candidate,
                            &mut new_limitations,
                        );
                        artifacts.push(artifact);
                        break;
                    }
                }
                Err(error) => {
                    new_limitations.push(format!(
                        "Lean verification of '{theorem_name}' could not run: {error}"
                    ));
                    // The verifier error carries no raw streams; its message is
                    // the only Lean-shaped text available, so diagnose it as
                    // stderr (it recognizes e.g. timeout and workspace failures).
                    record_lean_diagnostics(
                        &theorem_name,
                        &error.to_string(),
                        "",
                        candidate,
                        &mut new_limitations,
                    );
                    break;
                }
            }
        }
        if let Some(artifact) = last_failed_artifact.take() {
            new_limitations.push(format!(
                "Proof attempts for '{theorem_name}' failed: {}",
                attempt_failures.join("; ")
            ));
            record_lean_diagnostics(
                &theorem_name,
                &artifact.stderr,
                &artifact.stdout,
                candidate,
                &mut new_limitations,
            );
            // Keep the last failed attempt's artifact for inspection,
            // matching the complete-proof rejection path.
            artifacts.push(artifact);
        }
    }

    output.known_limitations.extend(new_limitations);
    output.evidence.extend(new_evidence);
    if verified_any {
        output.verification_status = combine_verification_status(&[
            output.verification_status,
            VerificationStatus::Verified,
        ]);
    } else if output.verification_status == VerificationStatus::Verified {
        // A pre-existing aggregate VERIFIED label is an invariant violation
        // when this call produced no Lean artifact to back it.
        let remaining: Vec<VerificationStatus> = output
            .candidates
            .iter()
            .map(|candidate| candidate.verification_status)
            .collect();
        output.verification_status = if remaining.is_empty() {
            VerificationStatus::Candidate
        } else {
            combine_verification_status(&remaining)
        };
        output.reproducibility.verification_status = output.verification_status;
        output.known_limitations.push(format!(
            "Aggregate output claimed VERIFIED without a Lean artifact from this call; downgraded to {}.",
            output.verification_status.as_str()
        ));
    }
    artifacts
}

// ---------------------------------------------------------------------------
// Working context
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ProblemContext {
    problem: JsonMap,
    goal: Option<String>,
    problem_class: ProblemClass,
    expression: Option<String>,
    conjecture: Option<String>,
    target_statement: Option<String>,
    restricted_conjecture: Option<String>,
    domain_hint: String,
    assumptions: Vec<String>,
    sequence: Vec<ScalarValue>,
    matrix: Option<Vec<Vec<ScalarValue>>>,
    edges: Option<Vec<(usize, usize)>>,
    transitions: BTreeMap<String, String>,
    initial_state: JsonMap,
    current_abstraction: Option<String>,
    latest_counterexample: Option<JsonMap>,
    discovered_invariant: Option<String>,
    closed_form: Option<String>,
    refuted: bool,
    knowledge_hits: Vec<KnowledgeHit>,
    executed_signatures: BTreeSet<(String, String)>,
    executed_operators: Vec<String>,
    boosts: BTreeMap<String, f64>,
}

fn context_string(problem: &JsonMap, key: &str) -> Option<String> {
    problem
        .get(key)
        .and_then(Value::as_str)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Render a JSON value as text the way Python's `str` does for scalars: strings
/// lose their JSON quoting, everything else keeps its JSON rendering.
fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

impl ProblemContext {
    fn new(
        request: &OrchestrateRequest,
        classification: &ProblemClassification,
        knowledge_hits: Vec<KnowledgeHit>,
    ) -> Self {
        let problem = &request.problem;
        let mut context = Self {
            problem: problem.clone(),
            goal: request.goal.clone(),
            problem_class: classification.problem_class,
            expression: context_string(problem, "expression"),
            conjecture: context_string(problem, "conjecture"),
            target_statement: context_string(problem, "target_statement"),
            restricted_conjecture: None,
            domain_hint: problem
                .get("domain")
                .and_then(Value::as_str)
                .unwrap_or("auto")
                .to_owned(),
            assumptions: problem
                .get("assumptions")
                .and_then(Value::as_array)
                .map(|entries| entries.iter().map(value_text).collect())
                .unwrap_or_default(),
            sequence: problem
                .get("sequence")
                .map(scalar_sequence)
                .unwrap_or_default(),
            matrix: problem.get("matrix").and_then(scalar_matrix),
            edges: problem.get("edges").and_then(edges_from_json),
            transitions: problem
                .get("transitions")
                .map(string_map)
                .unwrap_or_default(),
            initial_state: problem
                .get("initial_state")
                .and_then(Value::as_object)
                .map(|object| {
                    object
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect()
                })
                .unwrap_or_default(),
            current_abstraction: context_string(problem, "current_abstraction"),
            latest_counterexample: None,
            discovered_invariant: None,
            closed_form: None,
            refuted: false,
            knowledge_hits,
            executed_signatures: BTreeSet::new(),
            executed_operators: Vec::new(),
            boosts: BTreeMap::new(),
        };
        match context.problem_class {
            ProblemClass::CrossDomain => {
                context.boosts.insert("transfer_analogy".to_owned(), 0.45);
            }
            ProblemClass::ConjectureVerification => {
                context.boosts.insert("attack_conjecture".to_owned(), 0.40);
                context.boosts.insert("analyze_structure".to_owned(), 0.25);
            }
            ProblemClass::DynamicalInvariant => {
                context
                    .boosts
                    .insert("discover_invariants".to_owned(), 0.45);
            }
            ProblemClass::RecurrenceSequence => {
                context
                    .boosts
                    .insert("find_recursive_structure".to_owned(), 0.40);
                context.boosts.insert("analyze_structure".to_owned(), 0.25);
            }
            ProblemClass::GraphMatrix => {
                context.boosts.insert("analyze_structure".to_owned(), 0.35);
                context
                    .boosts
                    .insert("discover_invariants".to_owned(), 0.30);
            }
            ProblemClass::PolynomialAlgebra => {
                if ["modulus", "table", "operation_table"]
                    .iter()
                    .any(|key| problem.contains_key(*key))
                {
                    context.boosts.insert("abstract_problem".to_owned(), 0.45);
                } else {
                    context.boosts.insert("analyze_structure".to_owned(), 0.35);
                    context
                        .boosts
                        .insert("search_representations".to_owned(), 0.25);
                }
            }
            ProblemClass::General => {
                context.boosts.insert("analyze_structure".to_owned(), 0.35);
            }
        }
        context
    }

    fn primary_expression(&self) -> Option<String> {
        self.conjecture
            .clone()
            .or_else(|| self.expression.clone())
            .or_else(|| self.target_statement.clone())
    }
}

fn is_abstractable_problem(problem: &JsonMap) -> bool {
    [
        "modulus",
        "table",
        "operation_table",
        "op",
        "distance_matrix",
        "distances",
        "open_sets",
        "topology",
        "pairs",
        "relation",
        "edges",
        "adjacency",
        "matrices",
        "vectors",
    ]
    .iter()
    .any(|key| problem.contains_key(*key))
}

fn normalized_structure_domain(hint: &str) -> String {
    match hint {
        "auto" | "expression" | "equation" | "sequence" | "recurrence" | "matrix" | "graph"
        | "set_relation" | "combinatorics" => hint.to_owned(),
        _ => "auto".to_owned(),
    }
}

fn conjecture_domain(name: &str) -> mathmind_core::schemas::ConjectureDomain {
    use mathmind_core::schemas::ConjectureDomain;
    match name {
        "naturals" => ConjectureDomain::Naturals,
        "reals" => ConjectureDomain::Reals,
        "algebra" => ConjectureDomain::Algebra,
        "graph" => ConjectureDomain::Graph,
        "matrix" => ConjectureDomain::Matrix,
        _ => ConjectureDomain::Integers,
    }
}

fn bounded_field(problem: &JsonMap, key: &str, default: u64, min: u64, max: u64) -> u64 {
    problem
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .clamp(min, max)
}

fn string_array(problem: &JsonMap, key: &str) -> Vec<String> {
    problem
        .get(key)
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn build_operator_input(operator: OperatorKind, context: &ProblemContext) -> Option<OperatorCall> {
    let problem = &context.problem;
    let primary = context.primary_expression();

    match operator {
        OperatorKind::AnalyzeStructure => {
            let payload_keys = [
                "matrix",
                "edges",
                "adjacency",
                "adjacency_matrix",
                "sequence",
                "coefficients",
                "elements",
                "pairs",
                "initial_conditions",
                "directed",
            ];
            let payload: JsonMap = payload_keys
                .iter()
                .filter_map(|key| {
                    problem
                        .get(*key)
                        .map(|value| ((*key).to_owned(), value.clone()))
                })
                .collect();
            if primary.is_none() && payload.is_empty() {
                return None;
            }
            Some(OperatorCall::AnalyzeStructure(AnalyzeStructureInput {
                expression: primary,
                domain: analyze_domain(&normalized_structure_domain(&context.domain_hint)),
                payload,
                compare_with: problem
                    .get("compare_with")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            }))
        }
        OperatorKind::SearchRepresentations => {
            let payload_keys = [
                "matrix",
                "edges",
                "adjacency",
                "adjacency_matrix",
                "sequence",
                "coefficients",
                "initial_conditions",
                "directed",
            ];
            let payload: JsonMap = payload_keys
                .iter()
                .filter_map(|key| {
                    problem
                        .get(*key)
                        .map(|value| ((*key).to_owned(), value.clone()))
                })
                .collect();
            if primary.is_none() && payload.is_empty() {
                return None;
            }
            Some(OperatorCall::SearchRepresentations(
                mathmind_core::schemas::SearchRepresentationsInput {
                    expression: primary,
                    domain: normalized_structure_domain(&context.domain_hint),
                    payload,
                    target_forms: Vec::new(),
                    max_depth: 2,
                },
            ))
        }
        OperatorKind::DiscoverInvariants => {
            use mathmind_core::schemas::{DiscoverInvariantsInput, InvariantSystemType};
            let max_degree = bounded_field(problem, "max_degree", 2, 1, 4) as u8;
            if !context.transitions.is_empty() {
                let system_type = if context.problem_class == ProblemClass::RecurrenceSequence {
                    InvariantSystemType::Recurrence
                } else {
                    InvariantSystemType::Transition
                };
                return Some(OperatorCall::DiscoverInvariants(DiscoverInvariantsInput {
                    system_type,
                    transitions: context.transitions.clone(),
                    initial_state: context.initial_state.clone(),
                    max_degree,
                    ..Default::default()
                }));
            }
            if let Some(matrix) = &context.matrix {
                return Some(OperatorCall::DiscoverInvariants(DiscoverInvariantsInput {
                    system_type: InvariantSystemType::Matrix,
                    matrix: Some(matrix.clone()),
                    max_degree,
                    ..Default::default()
                }));
            }
            if let Some(edges) = &context.edges {
                return Some(OperatorCall::DiscoverInvariants(DiscoverInvariantsInput {
                    system_type: InvariantSystemType::Graph,
                    edges: Some(edges.clone()),
                    max_degree,
                    ..Default::default()
                }));
            }
            primary.map(|expression| {
                OperatorCall::DiscoverInvariants(DiscoverInvariantsInput {
                    system_type: if context.problem_class == ProblemClass::RecurrenceSequence {
                        InvariantSystemType::Recurrence
                    } else {
                        InvariantSystemType::Algebraic
                    },
                    expression: Some(expression),
                    initial_state: context.initial_state.clone(),
                    max_degree,
                    ..Default::default()
                })
            })
        }
        OperatorKind::TransferAnalogy => {
            if !problem.contains_key("source") || !problem.contains_key("target") {
                return None;
            }
            let source = problem
                .get("source")
                .and_then(Value::as_object)
                .map(|object| object.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            let target = problem
                .get("target")
                .and_then(Value::as_object)
                .map(|object| object.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            let source_claim = problem
                .get("source_claim")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| context.goal.clone());
            Some(OperatorCall::TransferAnalogy(
                mathmind_core::schemas::TransferAnalogyInput {
                    source,
                    target,
                    source_claim,
                },
            ))
        }
        OperatorKind::FindRecursiveStructure => {
            if context.sequence.is_empty()
                && context.matrix.is_none()
                && !(primary.is_some() && context.problem_class == ProblemClass::RecurrenceSequence)
            {
                return None;
            }
            let max_order = bounded_field(problem, "max_order", 6, 1, 20) as u8;
            Some(OperatorCall::FindRecursiveStructure(
                mathmind_core::schemas::FindRecursiveStructureInput {
                    sequence: context.sequence.clone(),
                    expression: primary,
                    matrix: context.matrix.clone(),
                    max_order,
                },
            ))
        }
        OperatorKind::AttackConjecture => {
            use mathmind_core::schemas::AttackConjectureInput;
            let target = context
                .restricted_conjecture
                .clone()
                .or_else(|| context.conjecture.clone())
                .or_else(|| context.discovered_invariant.clone())
                .or_else(|| context.target_statement.clone())
                .or_else(|| context.expression.clone())?;
            const FORBIDDEN: [&str; 6] = [
                "const",
                "Invariant under",
                "||",
                "spec(",
                "deg_seq",
                "is_bipartite",
            ];
            if FORBIDDEN.iter().any(|bad| target.contains(bad)) {
                return None;
            }
            let relation_like = ["=", "<", ">", "=>", "->", "prime(", "even(", "odd("]
                .iter()
                .any(|operator| target.contains(operator));
            if !relation_like && context.edges.is_none() && context.matrix.is_none() {
                return None;
            }
            let domain = match context.domain_hint.as_str() {
                "integers" | "naturals" | "reals" | "algebra" | "graph" | "matrix" => {
                    conjecture_domain(&context.domain_hint)
                }
                _ if context.edges.is_some() => conjecture_domain("graph"),
                _ if context.matrix.is_some() => conjecture_domain("matrix"),
                _ if context.problem_class == ProblemClass::PolynomialAlgebra => {
                    conjecture_domain("algebra")
                }
                _ => conjecture_domain("integers"),
            };
            Some(OperatorCall::AttackConjecture(AttackConjectureInput {
                conjecture: target,
                domain,
                variables: string_array(problem, "variables"),
                assumptions: context.assumptions.clone(),
                search_bound: bounded_field(problem, "search_bound", 15, 1, 500) as u32,
                trials: bounded_field(problem, "trials", 120, 1, 50_000) as u32,
            }))
        }
        OperatorKind::AbstractProblem => {
            if !is_abstractable_problem(problem) {
                return None;
            }
            let mut targets = string_array(problem, "target_structures");
            if let Some(current) = &context.current_abstraction {
                if !targets.contains(current) {
                    targets.push(current.clone());
                }
            }
            Some(OperatorCall::AbstractProblem(
                mathmind_core::schemas::AbstractProblemInput {
                    problem: problem.clone(),
                    target_structures: targets,
                },
            ))
        }
        OperatorKind::RefineAbstraction => {
            let current = context.current_abstraction.clone()?;
            if !is_abstractable_problem(problem) {
                return None;
            }
            let mut required = string_array(problem, "required_properties");
            if required.is_empty() && context.latest_counterexample.is_none() {
                required = vec!["commutativity".to_owned(), "invertibility".to_owned()];
            }
            Some(OperatorCall::RefineAbstraction(
                mathmind_core::schemas::RefineAbstractionInput {
                    problem: problem.clone(),
                    current_abstraction: current,
                    counterexample: context.latest_counterexample.clone(),
                    required_properties: required,
                },
            ))
        }
        OperatorKind::Experiment => {
            use mathmind_core::schemas::{ExperimentInput, ExperimentType};
            let mut expression = context
                .closed_form
                .clone()
                .or_else(|| context.restricted_conjecture.clone())
                .or_else(|| context.primary_expression())?;
            if let Some((_, rhs)) = expression.split_once("=>") {
                expression = rhs.trim().to_owned();
            } else if let Some((_, rhs)) = expression.split_once("->") {
                expression = rhs.trim().to_owned();
            }
            let experiment_type = match problem
                .get("experiment_type")
                .and_then(Value::as_str)
                .unwrap_or("symbolic_sweep")
            {
                "numerical_eval" => ExperimentType::NumericalEval,
                "monte_carlo" => ExperimentType::MonteCarlo,
                "bounded_exhaustive" => ExperimentType::BoundedExhaustive,
                "asymptotic_scaling" => ExperimentType::AsymptoticScaling,
                _ => ExperimentType::SymbolicSweep,
            };
            let parameters = problem
                .get("parameters")
                .and_then(Value::as_object)
                .map(|object| {
                    object
                        .iter()
                        .filter_map(|(key, value)| {
                            serde_json::from_value::<mathmind_core::schemas::ParameterValues>(
                                value.clone(),
                            )
                            .ok()
                            .map(|parsed| (key.clone(), parsed))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(OperatorCall::Experiment(ExperimentInput {
                experiment_type,
                expression,
                parameters,
                predicate: problem
                    .get("predicate")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                trials: bounded_field(problem, "trials", 50, 1, 200) as u32,
            }))
        }
        OperatorKind::GenerateIntermediateLemmas => {
            use mathmind_core::schemas::GenerateIntermediateLemmasInput;
            let target = context
                .restricted_conjecture
                .clone()
                .or_else(|| context.target_statement.clone())
                .or_else(|| context.conjecture.clone())
                .or_else(|| context.discovered_invariant.clone())
                .or_else(|| context.expression.clone())?;
            Some(OperatorCall::GenerateIntermediateLemmas(
                GenerateIntermediateLemmasInput {
                    target_statement: target,
                    domain: if context.domain_hint == "auto" {
                        "algebra".to_owned()
                    } else {
                        context.domain_hint.clone()
                    },
                    assumptions: context.assumptions.clone(),
                    max_lemmas: bounded_field(problem, "max_lemmas", 6, 1, 20) as u8,
                },
            ))
        }
        OperatorKind::RankReasoningPaths => None,
    }
}

fn update_context_from_output(
    operator: OperatorKind,
    output: &OperatorOutput,
    context: &mut ProblemContext,
) {
    context
        .executed_operators
        .push(operator.as_str().to_owned());
    let existing = std::mem::take(&mut context.boosts);
    context.boosts = existing
        .into_iter()
        .map(|(key, value)| (key, round6(value * 0.4)))
        .collect();
    let repro_output = &output.reproducibility.output;

    let boost = |context: &mut ProblemContext, name: &str, delta: f64| {
        *context.boosts.entry(name.to_owned()).or_insert(0.0) += delta;
    };

    match operator {
        OperatorKind::AnalyzeStructure => {
            let resolved = repro_output
                .get("domain")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match resolved {
                "equation" | "combinatorics" => {
                    boost(context, "attack_conjecture", 0.40);
                    boost(context, "search_representations", 0.30);
                }
                "sequence" | "recurrence" => {
                    boost(context, "find_recursive_structure", 0.45);
                    boost(context, "search_representations", 0.25);
                }
                "matrix" | "graph" => {
                    boost(context, "discover_invariants", 0.40);
                    boost(context, "search_representations", 0.25);
                }
                "set_relation" => boost(context, "abstract_problem", 0.45),
                _ => {
                    boost(context, "search_representations", 0.40);
                    boost(context, "generate_intermediate_lemmas", 0.25);
                }
            }
        }
        OperatorKind::SearchRepresentations => {
            if !output.candidates.is_empty() {
                boost(context, "generate_intermediate_lemmas", 0.36);
                boost(context, "discover_invariants", 0.28);
                boost(context, "attack_conjecture", 0.25);
            }
        }
        OperatorKind::DiscoverInvariants => {
            if let Some(top) = output.candidates.first() {
                let lean_statement = top.formalizable_lean.clone().unwrap_or_default();
                let stripped = strip_lean_theorem_header(&lean_statement);
                let usable = !stripped.is_empty()
                    && stripped != lean_statement.trim()
                    && !stripped.contains("Matrix")
                    && !stripped.contains("trace")
                    && !stripped.contains('%');
                context.discovered_invariant = Some(if usable {
                    stripped
                } else {
                    top.expression.clone()
                });
                if context.domain_hint == "auto" {
                    context.domain_hint = "invariant".to_owned();
                }
                boost(context, "generate_intermediate_lemmas", 0.42);
                boost(context, "attack_conjecture", 0.30);
            } else {
                boost(context, "experiment", 0.35);
            }
        }
        OperatorKind::FindRecursiveStructure => {
            if let Some(linear) = repro_output.get("linear_recurrence") {
                if let Some(closed_form) = linear.get("closed_form").and_then(Value::as_str) {
                    context.closed_form = Some(closed_form.to_owned());
                }
            }
            if output.verification_status == VerificationStatus::Refuted {
                context.refuted = true;
                boost(context, "experiment", 0.30);
            } else if !output.candidates.is_empty() {
                boost(context, "search_representations", 0.35);
                boost(context, "experiment", 0.32);
                boost(context, "generate_intermediate_lemmas", 0.28);
            }
        }
        OperatorKind::AttackConjecture => {
            if output.verification_status == VerificationStatus::Refuted {
                context.refuted = true;
                let minimal = repro_output.get("minimal_counterexample");
                context.latest_counterexample = minimal
                    .and_then(|value| value.get("assignment"))
                    .and_then(Value::as_object)
                    .map(|object| {
                        object
                            .iter()
                            .map(|(key, value)| (key.clone(), value.clone()))
                            .collect()
                    })
                    .or_else(|| {
                        output
                            .evidence
                            .iter()
                            .find_map(|item| item.counterexample.clone())
                    });
                if let Some(first) = repro_output
                    .get("suggested_restrictions")
                    .and_then(Value::as_array)
                    .and_then(|entries| entries.first())
                {
                    if let Some(restricted) =
                        first.get("restricted_conjecture").and_then(Value::as_str)
                    {
                        context.restricted_conjecture = Some(restricted.to_owned());
                    }
                    if let Some(condition) = first.get("condition").and_then(Value::as_str) {
                        if !context.assumptions.iter().any(|entry| entry == condition) {
                            context.assumptions.push(condition.to_owned());
                        }
                    }
                }
                boost(context, "attack_conjecture", -0.80);
                if is_abstractable_problem(&context.problem)
                    && context.current_abstraction.is_some()
                {
                    boost(context, "refine_abstraction", 0.55);
                } else {
                    boost(context, "experiment", 0.45);
                    boost(context, "generate_intermediate_lemmas", 0.35);
                }
            } else {
                boost(context, "generate_intermediate_lemmas", 0.45);
            }
        }
        OperatorKind::AbstractProblem => {
            if let Some(chosen) = repro_output
                .get("chosen_abstraction")
                .and_then(Value::as_str)
            {
                context.current_abstraction = Some(chosen.to_owned());
            }
            boost(context, "refine_abstraction", 0.42);
            if output.verification_status == VerificationStatus::Refuted {
                context.refuted = true;
            }
        }
        OperatorKind::RefineAbstraction => {
            if let Some(refined) = repro_output
                .get("refined_abstraction")
                .and_then(Value::as_str)
            {
                context.current_abstraction = Some(refined.to_owned());
            }
            boost(context, "abstract_problem", 0.30);
            if context.expression.is_some() || context.conjecture.is_some() {
                boost(context, "generate_intermediate_lemmas", 0.32);
            }
        }
        OperatorKind::TransferAnalogy => {
            if output.verification_status == VerificationStatus::Refuted {
                context.refuted = true;
            }
            boost(context, "discover_invariants", 0.35);
            if output.verification_status != VerificationStatus::Refuted {
                boost(context, "attack_conjecture", 0.25);
            }
        }
        OperatorKind::Experiment => {
            if context.discovered_invariant.is_none() && !output.candidates.is_empty() {
                boost(context, "generate_intermediate_lemmas", 0.32);
            }
            if !context.refuted {
                boost(context, "attack_conjecture", 0.28);
            }
        }
        OperatorKind::GenerateIntermediateLemmas | OperatorKind::RankReasoningPaths => {}
    }
    let _ = boost; // the closure borrows `context` only for the duration of the match
}

fn strip_lean_theorem_header(text: &str) -> String {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("theorem") else {
        return trimmed.to_owned();
    };
    if !rest.chars().next().is_some_and(char::is_whitespace) {
        return trimmed.to_owned();
    }
    let rest = rest.trim_start();
    let mut end = 0usize;
    for (index, ch) in rest.char_indices() {
        if ch.is_whitespace() || ch == '(' || ch == ':' {
            break;
        }
        end = index + ch.len_utf8();
    }
    if end == 0 {
        return trimmed.to_owned();
    }
    let mut rest = rest[end..].trim_start();
    while rest.starts_with('(') {
        let mut depth = 0i32;
        let mut close = None;
        for (index, ch) in rest.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(index);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else {
            return trimmed.to_owned();
        };
        rest = rest[close + 1..].trim_start();
    }
    match rest.strip_prefix(':') {
        Some(body) => body.trim().to_owned(),
        None => trimmed.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use mathmind_core::schemas::{ComputationalCost, ExecutionEnvironment};
    use serde_json::json;

    use super::*;
    use crate::operators::OperatorResult;

    fn problem(value: Value) -> JsonMap {
        match value {
            Value::Object(map) => map.into_iter().collect(),
            other => panic!("expected object, got {other}"),
        }
    }

    fn request(value: Value) -> OrchestrateRequest {
        OrchestrateRequest::new(problem(value))
    }

    #[test]
    fn status_combination_follows_python_precedence() {
        use VerificationStatus::*;
        assert_eq!(combine_verification_status(&[]), Inconclusive);
        assert_eq!(combine_verification_status(&[Experimental]), Experimental);
        assert_eq!(
            combine_verification_status(&[Experimental, Candidate]),
            Candidate
        );
        assert_eq!(
            combine_verification_status(&[Candidate, Verified]),
            Verified
        );
        assert_eq!(combine_verification_status(&[Verified, Refuted]), Refuted);
        assert_eq!(combine_verification_status(&[Error]), Inconclusive);
    }

    #[test]
    fn candidate_combination_never_hides_refutations() {
        use VerificationStatus::*;
        assert_eq!(combine_candidate_status(Verified, Refuted), Refuted);
        assert_eq!(combine_candidate_status(Candidate, Verified), Verified);
        assert_eq!(combine_candidate_status(Experimental, Candidate), Candidate);
        assert_eq!(combine_candidate_status(Error, Inconclusive), Inconclusive);
        assert_eq!(combine_candidate_status(Error, Error), Error);
    }

    #[test]
    fn tier_mapping_matches_the_anti_conflation_matrix() {
        use VerificationStatus::*;
        assert_eq!(tier_for_status(Verified), KnowledgeTier::VerifiedKnowledge);
        assert_eq!(
            tier_for_status(Candidate),
            KnowledgeTier::CandidateKnowledge
        );
        assert_eq!(
            tier_for_status(Experimental),
            KnowledgeTier::ExperimentalEvidence
        );
        assert_eq!(
            tier_for_status(Inconclusive),
            KnowledgeTier::ExperimentalEvidence
        );
        assert_eq!(
            tier_for_status(Refuted),
            KnowledgeTier::RejectedOrInvalidResults
        );
        assert_eq!(
            tier_for_status(Error),
            KnowledgeTier::RejectedOrInvalidResults
        );
        for status in VerificationStatus::ALL {
            assert!(tier_for_status(*status).is_compatible_with(*status));
        }
    }

    #[test]
    fn request_validation_enforces_bounds() {
        assert!(request(json!({"expression": "x"})).validate().is_ok());
        let mut too_many_steps = request(json!({}));
        too_many_steps.max_steps = 16;
        assert!(too_many_steps.validate().is_err());
        let mut zero_steps = request(json!({}));
        zero_steps.max_steps = 0;
        assert!(zero_steps.validate().is_err());
        let mut bad_budget = request(json!({}));
        bad_budget.budget.max_wall_time_s = 0.0;
        assert!(bad_budget.validate().is_err());
        let mut huge = request(json!({}));
        huge.problem = (0..MAX_PROBLEM_KEYS + 1)
            .map(|index| (format!("k{index}"), json!(index)))
            .collect();
        assert!(huge.validate().is_err());
        let mut long_goal = request(json!({}));
        long_goal.goal = Some("x".repeat(MAX_GOAL_CHARS + 1));
        assert!(long_goal.validate().is_err());
    }

    #[test]
    fn orchestration_without_operators_is_inconclusive() {
        let mut orchestrator = ReasoningOrchestrator::new();
        let mut req = request(json!({"title": "mystery"}));
        req.max_steps = 1;
        let response = orchestrator.orchestrate(&req).unwrap();
        assert_eq!(response.problem_class, ProblemClass::General);
        assert_eq!(
            response.final_verification_status,
            VerificationStatus::Inconclusive
        );
        assert!(response.steps.is_empty());
        assert!(response.summary.contains("Classified problem as 'general'"));
        assert_eq!(response.reproducibility.random_seed, Some(DEFAULT_SEED));
    }

    #[test]
    fn algebraic_problem_executes_steps() {
        let mut orchestrator = ReasoningOrchestrator::new();
        let mut req = request(json!({"expression": "x^2 - 1"}));
        req.max_steps = 2;
        let response = orchestrator.orchestrate(&req).unwrap();
        assert_eq!(response.problem_class, ProblemClass::PolynomialAlgebra);
        assert!(!response.steps.is_empty());
        for step in &response.steps {
            assert_eq!(step.output.operator_name, step.operator_name);
            assert!(!step.rationale_breakdown.is_empty());
            assert_eq!(
                step.output.verification_status,
                step.output.verification_status
            );
        }
        assert_eq!(response.steps[0].step_index, 0);
        assert_eq!(response.steps[1].step_index, 1);
        // Operators never claim formal verification by themselves.
        assert_ne!(
            response.final_verification_status,
            VerificationStatus::Verified
        );
    }

    #[test]
    fn cancellation_is_honoured_before_any_step() {
        let mut orchestrator = ReasoningOrchestrator::new();
        let token = CancellationToken::new();
        token.cancel_with_reason("test cancellation");
        let error = orchestrator
            .orchestrate_with_cancellation(&request(json!({"expression": "x + 1"})), Some(&token))
            .unwrap_err();
        assert!(error.is_cancelled());
        assert_eq!(error.error_code(), "OPERATION_CANCELLED");
    }

    #[test]
    fn wall_budget_is_enforced() {
        let mut orchestrator = ReasoningOrchestrator::new();
        let mut req = request(json!({"expression": "x + 1"}));
        req.budget.max_wall_time_s = 0.05;
        req.max_steps = 3;
        // The loop refuses to start a step with <= 50 ms remaining.
        let error = orchestrator.orchestrate(&req).unwrap_err();
        assert!(error.is_budget_exceeded());
        assert_eq!(error.error_code(), "BUDGET_EXCEEDED");
    }

    #[test]
    fn findings_are_deduplicated_and_combined() {
        let candidate = |id: &str, status, score: f64| CandidateResult {
            id: id.to_owned(),
            title: format!("candidate {id}"),
            domain: "algebra".to_owned(),
            expression: "x^2 - 1".to_owned(),
            canonical_form: "x**2 - 1".to_owned(),
            score,
            verification_status: status,
            holding_conditions: vec![format!("cond_{id}")],
            formalizable_lean: None,
            metadata: JsonMap::new(),
        };
        let make_step = |index: u32, status, candidates: Vec<CandidateResult>| OrchestrationStep {
            step_index: index,
            operator_name: "analyze_structure".to_owned(),
            rationale_breakdown: Vec::new(),
            output: OperatorOutput {
                operation_id: format!("op-{index}"),
                operator_name: "analyze_structure".to_owned(),
                input_summary: "x^2 - 1".to_owned(),
                candidates,
                mathematical_explanations: vec!["same explanation".to_owned()],
                verification_status: status,
                evidence: vec![EvidenceItem {
                    kind: "structural".to_owned(),
                    description: "same evidence".to_owned(),
                    symbolic_check: Some(true),
                    numerical_trials: None,
                    counterexample: None,
                    data: JsonMap::new(),
                }],
                computational_cost: ComputationalCost {
                    wall_ms: 1.0,
                    cpu_ms: 0.0,
                    iterations: 1,
                    memory_peak_mb: 0.0,
                },
                known_limitations: Vec::new(),
                reproducibility: ReproducibilityMetadata {
                    input: json!({}),
                    algorithm: "test".to_owned(),
                    algorithm_version: "1".to_owned(),
                    parameters: JsonMap::new(),
                    random_seed: Some(1),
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
                    verification_status: status,
                    intermediate_artifacts: Vec::new(),
                    timestamp: "2026-12-20T00:00:00Z".to_owned(),
                    duration_ms: 1.0,
                },
                suggested_next_operations: Vec::new(),
            },
        };
        let steps = vec![
            make_step(
                0,
                VerificationStatus::Candidate,
                vec![candidate("a", VerificationStatus::Candidate, 0.5)],
            ),
            make_step(
                1,
                VerificationStatus::Experimental,
                vec![candidate("b", VerificationStatus::Experimental, 0.9)],
            ),
        ];
        let combined = combine_step_findings(&steps);
        assert_eq!(combined.candidates.len(), 1);
        let merged = &combined.candidates[0];
        assert_eq!(merged.score, 0.9);
        assert_eq!(merged.verification_status, VerificationStatus::Candidate);
        assert_eq!(merged.holding_conditions.len(), 2);
        assert_eq!(combined.evidence.len(), 1);
        assert_eq!(combined.explanations.len(), 1);
        assert_eq!(combined.status, VerificationStatus::Candidate);
    }

    #[test]
    fn empty_steps_combine_to_inconclusive() {
        let combined = combine_step_findings(&[]);
        assert_eq!(combined.status, VerificationStatus::Inconclusive);
        assert!(combined.candidates.is_empty());
    }

    #[test]
    fn rationale_is_explained_factor_by_factor() {
        let factors = vec![
            ScoreFactor {
                factor: "domain_fit".to_owned(),
                value: 0.9,
                weight: 1.0,
                explanation: "fit".to_owned(),
            },
            ScoreFactor {
                factor: "ucb_exploration".to_owned(),
                value: 0.1,
                weight: 0.35,
                explanation: "explore".to_owned(),
            },
        ];
        let text = explain_rationale(&factors);
        assert!(text.contains("domain_fit=+0.900000"));
        assert!(text.contains("ucb_exploration=+0.100000"));
        assert!(text.contains("weight 0.35"));
    }

    #[test]
    fn theorem_header_stripping_is_conservative() {
        assert_eq!(
            strip_lean_theorem_header("theorem inv (x : Int) (h : x > 0) : x^2 > 0"),
            "x^2 > 0"
        );
        assert_eq!(strip_lean_theorem_header("x + 0 = x"), "x + 0 = x");
        assert_eq!(strip_lean_theorem_header("theorem"), "theorem");
        assert_eq!(
            strip_lean_theorem_header("theorem bad (x : Int : x = x"),
            "theorem bad (x : Int : x = x"
        );
    }

    #[test]
    fn operator_inputs_adapt_to_problem_payloads() {
        let mut req = request(json!({
            "expression": "x^2 - 1",
            "sequence": [1, 1, 2, 3],
            "matrix": [[1, 0], [0, 1]],
            "edges": [[0, 1], [1, 2]],
            "transitions": {"a": "b"},
            "initial_state": {"a": 1},
            "source": {"elements": 2},
            "target": {"elements": 2},
            "modulus": 5,
            "current_abstraction": "Group",
        }));
        req.goal = Some("investigate".to_owned());
        let classification = classify_problem(&req.problem, req.goal.as_deref());
        let context = ProblemContext::new(&req, &classification, Vec::new());
        for operator in OperatorKind::ALL {
            let call = build_operator_input(operator, &context);
            if operator == OperatorKind::RankReasoningPaths {
                assert!(call.is_none());
                continue;
            }
            assert!(call.is_some(), "{operator} should adapt to a rich problem");
            let call = call.unwrap();
            assert_eq!(call.kind(), operator);
            let decoded = OperatorCall::from_json(operator, call.input_value()).expect("roundtrip");
            assert_eq!(decoded, call);
        }
    }

    #[test]
    fn context_preserves_assumption_text_without_json_quoting() {
        let req = request(json!({
            "expression": "n + 1 > n",
            "assumptions": ["n > 0", "n >= 1"],
        }));
        let classification = classify_problem(&req.problem, None);
        let context = ProblemContext::new(&req, &classification, Vec::new());
        assert_eq!(
            context.assumptions,
            vec!["n > 0".to_owned(), "n >= 1".to_owned()]
        );
    }

    #[test]
    fn operator_inputs_decline_empty_problems() {
        let req = request(json!({}));
        let classification = classify_problem(&req.problem, None);
        let context = ProblemContext::new(&req, &classification, Vec::new());
        for operator in OperatorKind::ALL {
            assert!(build_operator_input(operator, &context).is_none());
        }
    }

    #[test]
    fn context_updates_prefer_follow_up_operators() {
        let req = request(json!({"expression": "x^2"}));
        let classification = classify_problem(&req.problem, None);
        let mut context = ProblemContext::new(&req, &classification, Vec::new());
        context.boosts.insert("experiment".to_owned(), 1.0);
        let output = OperatorOutput {
            operation_id: "op".to_owned(),
            operator_name: "search_representations".to_owned(),
            input_summary: "x^2".to_owned(),
            candidates: vec![CandidateResult {
                id: "c".to_owned(),
                title: "t".to_owned(),
                domain: "algebra".to_owned(),
                expression: "x*x".to_owned(),
                canonical_form: "x*x".to_owned(),
                score: 0.5,
                verification_status: VerificationStatus::Candidate,
                holding_conditions: Vec::new(),
                formalizable_lean: None,
                metadata: JsonMap::new(),
            }],
            mathematical_explanations: Vec::new(),
            verification_status: VerificationStatus::Candidate,
            evidence: Vec::new(),
            computational_cost: ComputationalCost {
                wall_ms: 1.0,
                cpu_ms: 0.0,
                iterations: 1,
                memory_peak_mb: 0.0,
            },
            known_limitations: Vec::new(),
            reproducibility: ReproducibilityMetadata {
                input: json!({}),
                algorithm: "test".to_owned(),
                algorithm_version: "1".to_owned(),
                parameters: JsonMap::new(),
                random_seed: Some(1),
                output: json!({}),
                execution_environment: execution_environment(),
                verification_status: VerificationStatus::Candidate,
                intermediate_artifacts: Vec::new(),
                timestamp: "2026-12-20T00:00:00Z".to_owned(),
                duration_ms: 1.0,
            },
            suggested_next_operations: Vec::new(),
        };
        update_context_from_output(OperatorKind::SearchRepresentations, &output, &mut context);
        assert_eq!(context.executed_operators, vec!["search_representations"]);
        assert_eq!(context.boosts.get("experiment").copied(), Some(0.4));
        assert!(
            context
                .boosts
                .get("generate_intermediate_lemmas")
                .copied()
                .unwrap_or(0.0)
                > 0.0
        );
    }

    #[test]
    fn lean_adapter_exposes_its_configuration() {
        let config = LeanConfig::new("lean_workspace");
        let verifier = LeanBackendVerifier::new(config);
        assert_eq!(
            verifier.config().lean_workspace,
            std::path::PathBuf::from("lean_workspace")
        );
    }

    #[test]
    fn lean_adapter_forwards_memory_cap_with_clean_defaults() {
        let config = LeanConfig::new("lean_workspace");
        let default_cap = config.max_memory_mb;
        let verifier = LeanBackendVerifier::new(config);
        assert_eq!(verifier.max_memory_mb(), default_cap.max(1));

        // None keeps the configured (defaulted) value.
        let verifier = verifier.with_max_memory_mb(None);
        assert_eq!(verifier.config().max_memory_mb, default_cap);

        // A real cap is forwarded verbatim.
        let verifier = verifier.with_max_memory_mb(Some(512));
        assert_eq!(verifier.config().max_memory_mb, 512);
        assert_eq!(verifier.max_memory_mb(), 512);

        // Zero is not a usable Lean cap; it falls back to the current value.
        let verifier = verifier.with_max_memory_mb(Some(0));
        assert_eq!(verifier.config().max_memory_mb, 512);

        // A zero cap handed to the constructor defaults instead of reaching
        // Lean as an unusable `-M 1`.
        let mut zero = LeanConfig::new("lean_workspace");
        zero.max_memory_mb = 0;
        assert_eq!(
            LeanBackendVerifier::new(zero).max_memory_mb(),
            DEFAULT_MAX_MEMORY_MB
        );
    }

    #[test]
    fn lean_diagnostics_become_limitations_and_metadata() {
        let mut candidate = CandidateResult {
            id: "c1".to_owned(),
            title: "candidate".to_owned(),
            domain: "algebra".to_owned(),
            expression: "1 = 2".to_owned(),
            canonical_form: "1 = 2".to_owned(),
            score: 0.5,
            verification_status: VerificationStatus::Candidate,
            holding_conditions: Vec::new(),
            formalizable_lean: None,
            metadata: JsonMap::new(),
        };
        let mut limitations = Vec::new();
        record_lean_diagnostics(
            "demo",
            "error: unsolved goals\ncase h\n⊢ 1 = 2",
            "",
            &mut candidate,
            &mut limitations,
        );
        assert!(
            limitations
                .iter()
                .any(|line| line.contains("[unsolved_goals]") && line.contains("Hint:")),
            "{limitations:?}"
        );
        let stored = candidate.metadata.get("lean_diagnostics").unwrap();
        assert_eq!(stored[0]["category"], json!("unsolved_goals"));
        assert!(
            stored[0]["evidence"]
                .as_array()
                .is_some_and(|entries| !entries.is_empty())
        );

        // Unrecognized output changes neither the limitations nor metadata.
        let before = candidate.metadata.clone();
        let mut limitations = Vec::new();
        record_lean_diagnostics("demo", "all good", "", &mut candidate, &mut limitations);
        assert!(limitations.is_empty());
        assert_eq!(candidate.metadata, before);
    }

    #[test]
    fn configuration_validation_enforces_the_timeout() {
        assert!(OrchestratorConfig::default().validate().is_ok());
        assert!(
            OrchestratorConfig {
                lean_timeout_s: 0.1,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            OrchestratorConfig {
                lean_timeout_s: f64::NAN,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn operator_result_accessors_expose_the_contract() {
        let output = OperatorOutput {
            operation_id: "op".to_owned(),
            operator_name: "analyze_structure".to_owned(),
            input_summary: "x".to_owned(),
            candidates: Vec::new(),
            mathematical_explanations: Vec::new(),
            verification_status: VerificationStatus::Candidate,
            evidence: Vec::new(),
            computational_cost: ComputationalCost {
                wall_ms: 1.0,
                cpu_ms: 0.0,
                iterations: 1,
                memory_peak_mb: 0.0,
            },
            known_limitations: vec!["none".to_owned()],
            reproducibility: ReproducibilityMetadata {
                input: json!({}),
                algorithm: "test".to_owned(),
                algorithm_version: "1".to_owned(),
                parameters: JsonMap::new(),
                random_seed: Some(1),
                output: json!({}),
                execution_environment: execution_environment(),
                verification_status: VerificationStatus::Candidate,
                intermediate_artifacts: Vec::new(),
                timestamp: "2026-12-20T00:00:00Z".to_owned(),
                duration_ms: 1.0,
            },
            suggested_next_operations: Vec::new(),
        };
        let result = OperatorResult::new(OperatorKind::AnalyzeStructure, output.clone());
        assert_eq!(result.operator(), OperatorKind::AnalyzeStructure);
        assert_eq!(result.verification_status(), VerificationStatus::Candidate);
        assert_eq!(result.cost().wall_ms, 1.0);
        assert_eq!(result.limitations(), &["none".to_owned()]);
        assert_eq!(result.output(), &output);
        assert!(result.next_ops().is_empty());
        assert_eq!(result.into_output(), output);
    }
}
