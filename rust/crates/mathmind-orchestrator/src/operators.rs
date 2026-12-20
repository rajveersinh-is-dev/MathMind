//! The eleven standardized reasoning operators.
//!
//! Rust port of the operator registry (`backend/mathmind/operators/`) on top of
//! the native engines in [`mathmind_engines`]. Every operator returns the same
//! typed [`OperatorResult`] contract carrying the verification status, evidence,
//! measured cost, known limitations, a reproducibility record and suggested
//! next operations.
//!
//! # Honesty invariants
//!
//! - No operator promotes a result to [`VerificationStatus::Verified`]: only a
//!   passing Lean 4 kernel check (performed by the engine, never here) may do
//!   that. Experiments and bounded searches stay `EXPERIMENTAL`/`CANDIDATE`.
//! - CPU time and peak memory are not measured by this crate; they are reported
//!   as `0.0` and named in `known_limitations` rather than estimated.
//! - Every operator honours the [`ResourceBudget`] and an optional
//!   [`CancellationToken`] through [`OperatorContext`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Deref;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use mathmind_core::expr::BinaryOp;
use mathmind_core::schemas::{
    AbstractProblemInput, AnalyzeDomain, AnalyzeStructureInput, AttackConjectureInput,
    CandidateResult, ComputationalCost, ConjectureDomain, DiscoverInvariantsInput, EvidenceItem,
    ExecutionEnvironment, ExperimentInput, ExperimentType as CoreExperimentType,
    FindRecursiveStructureInput, GenerateIntermediateLemmasInput, InvariantSystemType, JsonMap,
    OperatorOutput, ParameterValues, RankReasoningPathsInput, RankingObjective,
    RefineAbstractionInput, ResourceBudget, ScalarValue, SearchRepresentationsInput,
    SuggestedOperation, TransferAnalogyInput,
};
use mathmind_core::{
    EvalContext, Expr, MathMindError, ProblemClass, ReproducibilityMetadata, VerificationStatus,
};
use mathmind_engines::counterexample::{AttackInput, SearchBounds, SearchDomain};
use mathmind_engines::experiment::ParameterSpec;
use mathmind_engines::{
    AbstractStructure, ConcreteObject, ExperimentConfig, ExperimentType as EngineExperimentType,
    Graph, RecursionInput, abstract_object, analyze_recursion, attack_conjecture,
    discover_invariants, discover_representations, parse_and_analyze, refine_abstraction,
    run_experiment, transfer_analogy,
};
use mathmind_knowledge::KnowledgeSearchMatch;
use mathmind_knowledge::time::now_iso;
use mathmind_lean::CancellationToken;
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::Zero;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::classifier::{classify_problem, compatibility, has_indexed_call};
use crate::error::{OrchestratorError, Result};
use crate::learning::LearningStatsMap;

/// Canonical operator names, in registry order (mirrors
/// [`mathmind_core::schemas::OPERATOR_NAMES`]).
pub const OPERATOR_NAMES: [&str; 11] = mathmind_core::schemas::OPERATOR_NAMES;

/// Limitation recorded on every output because this crate cannot measure
/// process CPU time or peak memory without platform-specific unsafe code.
///
/// `max_wall_time_s`, `max_iterations` and `max_output_bytes` are enforced;
/// `max_cpu_time_s` and `max_memory_mb` are therefore advisory in this backend
/// until real CPU/memory accounting exists.
pub const UNMEASURED_COST_LIMITATION: &str = "CPU time and peak memory are not measured by the Rust orchestrator (reported as 0.0); wall time is measured. max_wall_time_s, max_iterations and max_output_bytes are enforced; max_cpu_time_s and max_memory_mb are advisory in this backend.";

/// Default random seed used when a context does not override it.
pub const DEFAULT_SEED: i64 = 20_261_215;

// ---------------------------------------------------------------------------
// Operator identity
// ---------------------------------------------------------------------------

/// One of the eleven standardized reasoning operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorKind {
    /// Module A: structure analysis.
    AnalyzeStructure,
    /// Module B: representation search.
    SearchRepresentations,
    /// Module C: invariant discovery.
    DiscoverInvariants,
    /// Module D: cross-domain analogy transfer.
    TransferAnalogy,
    /// Module E: recursive structure detection.
    FindRecursiveStructure,
    /// Module F: conjecture attack.
    AttackConjecture,
    /// Module G: abstraction lifting.
    AbstractProblem,
    /// Module G: abstraction refinement.
    RefineAbstraction,
    /// Module H: reproducible experiments.
    Experiment,
    /// Deterministic lemma decomposition.
    GenerateIntermediateLemmas,
    /// Deterministic reasoning-path ranking.
    RankReasoningPaths,
}

impl OperatorKind {
    /// Every operator, in registry order.
    pub const ALL: [Self; 11] = [
        Self::AnalyzeStructure,
        Self::SearchRepresentations,
        Self::DiscoverInvariants,
        Self::TransferAnalogy,
        Self::FindRecursiveStructure,
        Self::AttackConjecture,
        Self::AbstractProblem,
        Self::RefineAbstraction,
        Self::Experiment,
        Self::GenerateIntermediateLemmas,
        Self::RankReasoningPaths,
    ];

    /// Stable snake-case name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AnalyzeStructure => "analyze_structure",
            Self::SearchRepresentations => "search_representations",
            Self::DiscoverInvariants => "discover_invariants",
            Self::TransferAnalogy => "transfer_analogy",
            Self::FindRecursiveStructure => "find_recursive_structure",
            Self::AttackConjecture => "attack_conjecture",
            Self::AbstractProblem => "abstract_problem",
            Self::RefineAbstraction => "refine_abstraction",
            Self::Experiment => "experiment",
            Self::GenerateIntermediateLemmas => "generate_intermediate_lemmas",
            Self::RankReasoningPaths => "rank_reasoning_paths",
        }
    }

    /// Parse a canonical operator name.
    pub fn from_name(name: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == name)
            .ok_or_else(|| {
                MathMindError::unsupported_notation(format!(
                    "Unknown reasoning operator {name:?}; expected one of {OPERATOR_NAMES:?}"
                ))
                .into()
            })
    }

    /// Intrinsic normalized baseline cost in `[0, 1]` (from the Python path
    /// ranker's cost table).
    pub const fn base_cost(self) -> f64 {
        match self {
            Self::AnalyzeStructure => 0.12,
            Self::SearchRepresentations => 0.22,
            Self::DiscoverInvariants => 0.28,
            Self::TransferAnalogy => 0.26,
            Self::FindRecursiveStructure => 0.24,
            Self::AttackConjecture => 0.32,
            Self::AbstractProblem => 0.20,
            Self::RefineAbstraction => 0.22,
            Self::Experiment => 0.35,
            Self::GenerateIntermediateLemmas => 0.30,
            Self::RankReasoningPaths => 0.10,
        }
    }
}

impl fmt::Display for OperatorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------------------
// Typed operator calls
// ---------------------------------------------------------------------------

/// A fully typed invocation of one operator.
#[derive(Debug, Clone, PartialEq)]
pub enum OperatorCall {
    /// `analyze_structure`.
    AnalyzeStructure(AnalyzeStructureInput),
    /// `search_representations`.
    SearchRepresentations(SearchRepresentationsInput),
    /// `discover_invariants`.
    DiscoverInvariants(DiscoverInvariantsInput),
    /// `transfer_analogy`.
    TransferAnalogy(TransferAnalogyInput),
    /// `find_recursive_structure`.
    FindRecursiveStructure(FindRecursiveStructureInput),
    /// `attack_conjecture`.
    AttackConjecture(AttackConjectureInput),
    /// `abstract_problem`.
    AbstractProblem(AbstractProblemInput),
    /// `refine_abstraction`.
    RefineAbstraction(RefineAbstractionInput),
    /// `experiment`.
    Experiment(ExperimentInput),
    /// `generate_intermediate_lemmas`.
    GenerateIntermediateLemmas(GenerateIntermediateLemmasInput),
    /// `rank_reasoning_paths`.
    RankReasoningPaths(RankReasoningPathsInput),
}

impl OperatorCall {
    /// Operator identity.
    pub fn kind(&self) -> OperatorKind {
        match self {
            Self::AnalyzeStructure(_) => OperatorKind::AnalyzeStructure,
            Self::SearchRepresentations(_) => OperatorKind::SearchRepresentations,
            Self::DiscoverInvariants(_) => OperatorKind::DiscoverInvariants,
            Self::TransferAnalogy(_) => OperatorKind::TransferAnalogy,
            Self::FindRecursiveStructure(_) => OperatorKind::FindRecursiveStructure,
            Self::AttackConjecture(_) => OperatorKind::AttackConjecture,
            Self::AbstractProblem(_) => OperatorKind::AbstractProblem,
            Self::RefineAbstraction(_) => OperatorKind::RefineAbstraction,
            Self::Experiment(_) => OperatorKind::Experiment,
            Self::GenerateIntermediateLemmas(_) => OperatorKind::GenerateIntermediateLemmas,
            Self::RankReasoningPaths(_) => OperatorKind::RankReasoningPaths,
        }
    }

    /// JSON form of the input DTO.
    pub fn input_value(&self) -> Value {
        match self {
            Self::AnalyzeStructure(input) => json!(input),
            Self::SearchRepresentations(input) => json!(input),
            Self::DiscoverInvariants(input) => json!(input),
            Self::TransferAnalogy(input) => json!(input),
            Self::FindRecursiveStructure(input) => json!(input),
            Self::AttackConjecture(input) => json!(input),
            Self::AbstractProblem(input) => json!(input),
            Self::RefineAbstraction(input) => json!(input),
            Self::Experiment(input) => json!(input),
            Self::GenerateIntermediateLemmas(input) => json!(input),
            Self::RankReasoningPaths(input) => json!(input),
        }
    }

    /// Canonical JSON signature used for de-duplication.
    pub fn signature(&self) -> String {
        serde_json::to_string(&self.input_value()).unwrap_or_default()
    }

    /// Decode a call from its JSON input.
    pub fn from_json(kind: OperatorKind, value: Value) -> Result<Self> {
        let call = match kind {
            OperatorKind::AnalyzeStructure => {
                Self::AnalyzeStructure(serde_json::from_value(value)?)
            }
            OperatorKind::SearchRepresentations => {
                Self::SearchRepresentations(serde_json::from_value(value)?)
            }
            OperatorKind::DiscoverInvariants => {
                Self::DiscoverInvariants(serde_json::from_value(value)?)
            }
            OperatorKind::TransferAnalogy => Self::TransferAnalogy(serde_json::from_value(value)?),
            OperatorKind::FindRecursiveStructure => {
                Self::FindRecursiveStructure(serde_json::from_value(value)?)
            }
            OperatorKind::AttackConjecture => {
                Self::AttackConjecture(serde_json::from_value(value)?)
            }
            OperatorKind::AbstractProblem => Self::AbstractProblem(serde_json::from_value(value)?),
            OperatorKind::RefineAbstraction => {
                Self::RefineAbstraction(serde_json::from_value(value)?)
            }
            OperatorKind::Experiment => Self::Experiment(serde_json::from_value(value)?),
            OperatorKind::GenerateIntermediateLemmas => {
                Self::GenerateIntermediateLemmas(serde_json::from_value(value)?)
            }
            OperatorKind::RankReasoningPaths => {
                Self::RankReasoningPaths(serde_json::from_value(value)?)
            }
        };
        Ok(call)
    }
}

// ---------------------------------------------------------------------------
// Execution context
// ---------------------------------------------------------------------------

/// Budget, cancellation, seed and knowledge inputs for one operator run.
#[derive(Debug, Clone)]
pub struct OperatorContext {
    /// Resource limits enforced around the run.
    pub budget: ResourceBudget,
    /// Deterministic random seed.
    pub seed: i64,
    /// Optional cooperative cancellation token.
    pub cancellation: Option<CancellationToken>,
    /// Knowledge-memory hits available to lemma generation.
    pub knowledge_hits: Vec<KnowledgeHit>,
    /// Recorded learning statistics available to path ranking.
    pub learning_stats: Option<LearningStatsMap>,
}

impl Default for OperatorContext {
    fn default() -> Self {
        Self {
            budget: ResourceBudget::default(),
            seed: DEFAULT_SEED,
            cancellation: None,
            knowledge_hits: Vec::new(),
            learning_stats: None,
        }
    }
}

impl OperatorContext {
    /// Default context (15 s wall budget, default seed, no cancellation).
    pub fn new() -> Self {
        Self::default()
    }

    /// Override the resource budget.
    pub fn with_budget(mut self, budget: ResourceBudget) -> Self {
        self.budget = budget;
        self
    }

    /// Override the random seed.
    pub fn with_seed(mut self, seed: i64) -> Self {
        self.seed = seed;
        self
    }

    /// Attach a cancellation token.
    pub fn with_cancellation(mut self, token: CancellationToken) -> Self {
        self.cancellation = Some(token);
        self
    }

    /// Attach knowledge-memory hits.
    pub fn with_knowledge_hits(mut self, hits: Vec<KnowledgeHit>) -> Self {
        self.knowledge_hits = hits;
        self
    }

    /// Attach learning statistics for path ranking.
    pub fn with_learning_stats(mut self, stats: LearningStatsMap) -> Self {
        self.learning_stats = Some(stats);
        self
    }

    /// Validate the budget bounds.
    pub fn validate(&self) -> Result<()> {
        self.budget.validate()?;
        Ok(())
    }

    /// Fail with a cancellation error when the token is already cancelled.
    pub fn check_cancellation(&self) -> Result<()> {
        if let Some(token) = &self.cancellation {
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

    /// Remaining wall-clock seconds (never negative).
    pub fn remaining_wall_time(&self, started: Instant) -> f64 {
        (self.budget.max_wall_time_s - started.elapsed().as_secs_f64()).max(0.0)
    }

    /// Fail when the run exceeded its wall-time budget.
    pub fn ensure_within_budget(&self, started: Instant) -> Result<()> {
        let elapsed = started.elapsed().as_secs_f64();
        if elapsed > self.budget.max_wall_time_s {
            return Err(OrchestratorError::budget_exceeded(
                self.budget.max_wall_time_s,
                elapsed,
            ));
        }
        Ok(())
    }

    /// Fail when an operator output exceeds the iteration or serialized-output
    /// limits of the budget.
    ///
    /// CPU time and peak memory cannot be measured without platform-specific
    /// unsafe code; they are documented as advisory in
    /// [`UNMEASURED_COST_LIMITATION`] instead of being silently ignored.
    pub fn ensure_within_resource_limits(
        &self,
        output: &OperatorOutput,
        started: Instant,
    ) -> Result<()> {
        if output.computational_cost.iterations > self.budget.max_iterations {
            return Err(OrchestratorError::resource_budget_exceeded(
                "iterations",
                self.budget.max_iterations,
                output.computational_cost.iterations,
            ));
        }
        let serialized = serde_json::to_vec(output).map_err(|error| {
            MathMindError::validation(format!("operator output is not serializable: {error}"))
        })?;
        let bytes = u64::try_from(serialized.len()).unwrap_or(u64::MAX);
        if bytes > self.budget.max_output_bytes {
            return Err(OrchestratorError::resource_budget_exceeded(
                "output_bytes",
                self.budget.max_output_bytes,
                bytes,
            ));
        }
        self.ensure_within_budget(started)
    }
}

/// Summary of a knowledge-memory match used as a prerequisite lemma.
#[derive(Debug, Clone, PartialEq)]
pub struct KnowledgeHit {
    /// Knowledge item identifier.
    pub id: String,
    /// Item title.
    pub title: String,
    /// Mathematical domain.
    pub domain: String,
    /// Epistemic tier wire name.
    pub tier: String,
    /// Verification status recorded for the source item.
    pub verification_status: VerificationStatus,
    /// Statement text.
    pub statement_text: String,
    /// Canonical form.
    pub canonical_form: String,
    /// Hybrid retrieval score.
    pub score: f64,
}

impl KnowledgeHit {
    /// Project a repository search match into the compact hit form.
    pub fn from_search_match(search_match: &KnowledgeSearchMatch) -> Self {
        Self {
            id: search_match.item.id.clone(),
            title: search_match.item.title.clone(),
            domain: search_match.item.domain.clone(),
            tier: search_match.item.tier.as_str().to_owned(),
            verification_status: search_match.item.verification_status,
            statement_text: search_match.item.statement_text.clone(),
            canonical_form: search_match.item.canonical_form.clone(),
            score: search_match.score,
        }
    }

    /// JSON form.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "domain": self.domain,
            "tier": self.tier,
            "verification_status": self.verification_status,
            "statement_text": self.statement_text,
            "canonical_form": self.canonical_form,
            "score": self.score,
        })
    }
}

/// Whether knowledge from `tier` may be used as a supporting premise.
///
/// `REJECTED_OR_INVALID_RESULTS` stores refuted claims and failed runs; using
/// one as a prerequisite would invert its meaning, so it is never a premise.
pub(crate) fn is_supporting_knowledge_tier(tier: &str) -> bool {
    matches!(
        tier,
        "VERIFIED_KNOWLEDGE" | "CANDIDATE_KNOWLEDGE" | "EXPERIMENTAL_EVIDENCE"
    )
}

/// Status a knowledge hit keeps when converted into a lemma premise.
///
/// A source `VERIFIED` item cannot make the generated lemma `VERIFIED` (only
/// the Lean gate can), but every weaker source status is preserved verbatim
/// instead of being upgraded to `CANDIDATE`.
fn premise_status(source: VerificationStatus) -> VerificationStatus {
    match source {
        VerificationStatus::Verified => VerificationStatus::Candidate,
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Operator result contract
// ---------------------------------------------------------------------------

/// Standardized, typed result of one operator execution.
///
/// Wraps the wire-level [`OperatorOutput`] while exposing the fields the
/// orchestrator consumes: verification status, evidence, cost, limitations,
/// reproducibility and next operations.
#[derive(Debug, Clone, PartialEq)]
pub struct OperatorResult {
    operator: OperatorKind,
    output: OperatorOutput,
}

impl OperatorResult {
    /// Wrap an output produced for `operator`.
    pub fn new(operator: OperatorKind, output: OperatorOutput) -> Self {
        Self { operator, output }
    }

    /// Operator identity.
    pub fn operator(&self) -> OperatorKind {
        self.operator
    }

    /// Borrow the wire-level output.
    pub fn output(&self) -> &OperatorOutput {
        &self.output
    }

    /// Mutably borrow the wire-level output (used by the engine to attach Lean
    /// verification evidence).
    pub fn output_mut(&mut self) -> &mut OperatorOutput {
        &mut self.output
    }

    /// Consume into the wire-level output.
    pub fn into_output(self) -> OperatorOutput {
        self.output
    }

    /// Aggregate verification status.
    pub fn verification_status(&self) -> VerificationStatus {
        self.output.verification_status
    }

    /// Candidate findings.
    pub fn candidates(&self) -> &[CandidateResult] {
        &self.output.candidates
    }

    /// Supporting evidence.
    pub fn evidence(&self) -> &[EvidenceItem] {
        &self.output.evidence
    }

    /// Measured computational cost.
    pub fn cost(&self) -> &ComputationalCost {
        &self.output.computational_cost
    }

    /// Known limitations of this run.
    pub fn limitations(&self) -> &[String] {
        &self.output.known_limitations
    }

    /// Reproducibility record.
    pub fn reproducibility(&self) -> &ReproducibilityMetadata {
        &self.output.reproducibility
    }

    /// Suggested follow-up operations.
    pub fn next_ops(&self) -> &[SuggestedOperation] {
        &self.output.suggested_next_operations
    }
}

impl Deref for OperatorResult {
    type Target = OperatorOutput;

    fn deref(&self) -> &Self::Target {
        &self.output
    }
}

impl From<OperatorResult> for OperatorOutput {
    fn from(result: OperatorResult) -> Self {
        result.output
    }
}

// ---------------------------------------------------------------------------
// Support helpers
// ---------------------------------------------------------------------------

pub(crate) fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn operation_id(operator: OperatorKind, input: &Value) -> String {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!(
        "op_{}_{}",
        operator.as_str(),
        &sha256_hex(&format!("{}::{input}::{stamp}", operator.as_str()))[..16]
    )
}

pub(crate) fn json_map(entries: Vec<(&str, Value)>) -> JsonMap {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

pub(crate) fn execution_environment() -> ExecutionEnvironment {
    ExecutionEnvironment {
        python_version: "rust".to_owned(),
        platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        sympy_version: "n/a (native Rust port)".to_owned(),
        numpy_version: "n/a".to_owned(),
        scipy_version: "n/a".to_owned(),
        networkx_version: "n/a".to_owned(),
        lean_version: None,
        mathlib_available: false,
        sandboxed: true,
    }
}

/// Mutable draft assembled by each operator before the common finalization.
struct OutputDraft {
    operator: OperatorKind,
    input: Value,
    input_summary: String,
    status: VerificationStatus,
    candidates: Vec<CandidateResult>,
    explanations: Vec<String>,
    evidence: Vec<EvidenceItem>,
    limitations: Vec<String>,
    next_ops: Vec<SuggestedOperation>,
    iterations: u64,
    output_data: Value,
    parameters: JsonMap,
}

impl OutputDraft {
    fn new(operator: OperatorKind, input: &Value, input_summary: String) -> Self {
        Self {
            operator,
            input: input.clone(),
            input_summary,
            status: VerificationStatus::Inconclusive,
            candidates: Vec::new(),
            explanations: Vec::new(),
            evidence: Vec::new(),
            limitations: Vec::new(),
            next_ops: Vec::new(),
            iterations: 0,
            output_data: json!({}),
            parameters: JsonMap::new(),
        }
    }

    fn finish(self, started: Instant, seed: i64) -> OperatorOutput {
        let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
        let mut limitations = self.limitations;
        limitations.push(UNMEASURED_COST_LIMITATION.to_owned());
        let reproducibility = ReproducibilityMetadata {
            input: self.input.clone(),
            algorithm: format!("operator_{}", self.operator.as_str()),
            algorithm_version: "1.0.0".to_owned(),
            parameters: self.parameters,
            random_seed: Some(seed),
            output: self.output_data,
            execution_environment: execution_environment(),
            verification_status: self.status,
            intermediate_artifacts: Vec::new(),
            timestamp: now_iso(),
            duration_ms: wall_ms,
        };
        let mut output = OperatorOutput {
            operation_id: operation_id(self.operator, &self.input),
            operator_name: self.operator.as_str().to_owned(),
            input_summary: self.input_summary,
            candidates: self.candidates,
            mathematical_explanations: self.explanations,
            verification_status: self.status,
            evidence: self.evidence,
            computational_cost: ComputationalCost {
                wall_ms,
                cpu_ms: 0.0,
                iterations: self.iterations,
                memory_peak_mb: 0.0,
            },
            known_limitations: limitations,
            reproducibility,
            suggested_next_operations: self.next_ops,
        };
        downgrade_unbacked_verified_claims(&mut output);
        output
    }
}

/// Strongest status among `statuses` using the engine's precedence
/// (`REFUTED` > `VERIFIED` > `CANDIDATE` > `EXPERIMENTAL` > `INCONCLUSIVE`).
fn strongest_status(statuses: &[VerificationStatus]) -> VerificationStatus {
    fn rank(status: VerificationStatus) -> u8 {
        match status {
            VerificationStatus::Refuted => 5,
            VerificationStatus::Verified => 4,
            VerificationStatus::Candidate => 3,
            VerificationStatus::Experimental => 2,
            VerificationStatus::Inconclusive => 1,
            VerificationStatus::Error => 0,
        }
    }
    statuses
        .iter()
        .copied()
        .max_by_key(|status| rank(*status))
        .unwrap_or(VerificationStatus::Inconclusive)
}

/// Central honesty invariant: no operator output may claim `VERIFIED`.
///
/// Only the engine's Lean-backed verification gate can promote a result, so a
/// `VERIFIED` label produced inside an operator is an invariant violation. It
/// is downgraded to the strongest remaining status and recorded as a
/// limitation instead of being trusted.
fn downgrade_unbacked_verified_claims(output: &mut OperatorOutput) {
    let mut violations: Vec<String> = Vec::new();
    for candidate in &mut output.candidates {
        if candidate.verification_status == VerificationStatus::Verified {
            candidate.verification_status = VerificationStatus::Candidate;
            if let Some(artifact_id) = candidate.metadata.remove("artifact_id") {
                candidate
                    .metadata
                    .insert("downgraded_artifact_id".to_owned(), artifact_id);
            }
            violations.push(format!("candidate '{}'", candidate.id));
        }
    }
    if output.verification_status == VerificationStatus::Verified {
        let remaining: Vec<VerificationStatus> = output
            .candidates
            .iter()
            .map(|candidate| candidate.verification_status)
            .collect();
        output.verification_status = if remaining.is_empty() {
            VerificationStatus::Candidate
        } else {
            strongest_status(&remaining)
        };
        violations.push("aggregate output".to_owned());
    }
    if !violations.is_empty() {
        output.known_limitations.push(format!(
            "Downgraded unbacked VERIFIED claim(s) from {}: operators cannot mint VERIFIED without a Lean kernel artifact.",
            violations.join(", ")
        ));
        output.reproducibility.verification_status = output.verification_status;
    }
}

// ---------------------------------------------------------------------------
// Exact scalar conversion
// ---------------------------------------------------------------------------

/// Parse a decimal literal such as `-2.5` into an exact rational.
pub fn decimal_to_rational(text: &str) -> Option<BigRational> {
    let text = text.trim();
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if unsigned.is_empty() || unsigned.contains(['e', 'E']) {
        return None;
    }
    let (integer_part, fraction_part) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    if !integer_part.chars().all(|ch| ch.is_ascii_digit())
        || !fraction_part.chars().all(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    let integer_digits = if integer_part.is_empty() {
        "0"
    } else {
        integer_part
    };
    let mut numerator: BigInt = integer_digits.parse().ok()?;
    for _ in 0..fraction_part.len() {
        numerator *= 10;
    }
    if !fraction_part.is_empty() {
        numerator += fraction_part.parse::<BigInt>().ok()?;
    }
    let mut denominator = BigInt::from(1);
    for _ in 0..fraction_part.len() {
        denominator *= 10;
    }
    let value = BigRational::new(numerator, denominator);
    Some(if negative { -value } else { value })
}

fn json_number_to_rational(value: &Value) -> Option<BigRational> {
    match value {
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                Some(BigRational::from_integer(BigInt::from(integer)))
            } else if let Some(unsigned) = number.as_u64() {
                Some(BigRational::from_integer(BigInt::from(unsigned)))
            } else {
                decimal_to_rational(&number.to_string())
            }
        }
        Value::String(text) => text
            .trim()
            .parse::<BigRational>()
            .ok()
            .or_else(|| decimal_to_rational(text)),
        _ => None,
    }
}

fn scalar_to_rational(value: &ScalarValue) -> Option<BigRational> {
    match value {
        ScalarValue::Integer(integer) => Some(BigRational::from_integer(BigInt::from(*integer))),
        ScalarValue::Float(float) => {
            if float.is_finite() {
                decimal_to_rational(&float.to_string())
            } else {
                None
            }
        }
        ScalarValue::Text(text) => text
            .trim()
            .parse::<BigRational>()
            .ok()
            .or_else(|| decimal_to_rational(text)),
    }
}

fn json_to_scalar(value: &Value) -> Option<ScalarValue> {
    match value {
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                Some(ScalarValue::Integer(integer))
            } else {
                number.as_f64().map(ScalarValue::Float)
            }
        }
        Value::String(text) => Some(ScalarValue::Text(text.clone())),
        _ => None,
    }
}

pub(crate) fn scalar_sequence(value: &Value) -> Vec<ScalarValue> {
    match value {
        Value::Array(items) => items.iter().filter_map(json_to_scalar).collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn scalar_matrix(value: &Value) -> Option<Vec<Vec<ScalarValue>>> {
    let Value::Array(rows) = value else {
        return None;
    };
    let mut matrix = Vec::with_capacity(rows.len());
    for row in rows {
        let Value::Array(entries) = row else {
            return None;
        };
        matrix.push(
            entries
                .iter()
                .filter_map(json_to_scalar)
                .collect::<Vec<_>>(),
        );
    }
    Some(matrix)
}

fn rational_matrix(value: &Value) -> Result<Vec<Vec<BigRational>>> {
    let Value::Array(rows) = value else {
        return Err(MathMindError::unsupported_notation(
            "Expected a JSON matrix (array of arrays).",
        )
        .into());
    };
    let mut matrix = Vec::with_capacity(rows.len());
    for row in rows {
        let Value::Array(entries) = row else {
            return Err(
                MathMindError::unsupported_notation("Matrix rows must be JSON arrays.").into(),
            );
        };
        let mut parsed_row = Vec::with_capacity(entries.len());
        for entry in entries {
            let rational = json_number_to_rational(entry).ok_or_else(|| {
                MathMindError::unsupported_notation(format!(
                    "Matrix entry {entry} is not an exact scalar."
                ))
            })?;
            parsed_row.push(rational);
        }
        matrix.push(parsed_row);
    }
    Ok(matrix)
}

pub(crate) fn edges_from_json(value: &Value) -> Option<Vec<(usize, usize)>> {
    let Value::Array(edges) = value else {
        return None;
    };
    let mut parsed = Vec::new();
    for edge in edges {
        let Value::Array(pair) = edge else {
            continue;
        };
        if pair.len() < 2 {
            continue;
        }
        let to_index = |value: &Value| -> Option<usize> {
            match value {
                Value::Number(number) => number.as_u64().map(|number| number as usize),
                Value::String(text) => text.parse().ok(),
                _ => None,
            }
        };
        if let (Some(source), Some(target)) = (to_index(&pair[0]), to_index(&pair[1])) {
            parsed.push((source, target));
        }
    }
    Some(parsed)
}

pub(crate) fn string_map(value: &Value) -> BTreeMap<String, String> {
    match value {
        Value::Object(map) => map
            .iter()
            .filter_map(|(key, value)| value.as_str().map(|text| (key.clone(), text.to_owned())))
            .collect(),
        _ => BTreeMap::new(),
    }
}

pub(crate) fn analyze_domain(name: &str) -> AnalyzeDomain {
    match name.trim().to_lowercase().as_str() {
        "expression" => AnalyzeDomain::Expression,
        "equation" => AnalyzeDomain::Equation,
        "sequence" => AnalyzeDomain::Sequence,
        "recurrence" => AnalyzeDomain::Recurrence,
        "matrix" => AnalyzeDomain::Matrix,
        "graph" => AnalyzeDomain::Graph,
        "set_relation" => AnalyzeDomain::SetRelation,
        "combinatorics" => AnalyzeDomain::Combinatorics,
        _ => AnalyzeDomain::Auto,
    }
}

fn seed_u64(seed: i64) -> u64 {
    // Deterministic two's-complement reinterpretation of the signed seed.
    seed as u64
}

// ---------------------------------------------------------------------------
// Public entrypoint
// ---------------------------------------------------------------------------

/// Execute one typed operator call under `context`.
///
/// The budget is checked before and after the run (wall time at both
/// boundaries, iterations and serialized output size after it) and the
/// cancellation token (when present) is honoured at both boundaries. Engine
/// failures surface as [`OrchestratorError`] without being converted into a
/// successful empty output.
///
/// The returned output never claims [`VerificationStatus::Verified`]: only the
/// engine's Lean-backed gate may promote a result.
///
/// Cancellation is cooperative at operator boundaries: the underlying engines
/// are deterministic, bounded computations that do not accept a token, so a
/// token cancelled mid-run is observed when the operator returns.
pub fn execute_operator(call: &OperatorCall, context: &OperatorContext) -> Result<OperatorResult> {
    context.validate()?;
    context.check_cancellation()?;
    let started = Instant::now();
    context.ensure_within_budget(started)?;

    let output = match call {
        OperatorCall::AnalyzeStructure(input) => run_analyze_structure(input, started, context)?,
        OperatorCall::SearchRepresentations(input) => {
            run_search_representations(input, started, context)?
        }
        OperatorCall::DiscoverInvariants(input) => {
            run_discover_invariants(input, started, context)?
        }
        OperatorCall::TransferAnalogy(input) => run_transfer_analogy(input, started, context)?,
        OperatorCall::FindRecursiveStructure(input) => {
            run_find_recursive_structure(input, started, context)?
        }
        OperatorCall::AttackConjecture(input) => run_attack_conjecture(input, started, context)?,
        OperatorCall::AbstractProblem(input) => run_abstract_problem(input, started, context)?,
        OperatorCall::RefineAbstraction(input) => run_refine_abstraction(input, started, context)?,
        OperatorCall::Experiment(input) => run_experiment_operator(input, started, context)?,
        OperatorCall::GenerateIntermediateLemmas(input) => {
            run_generate_intermediate_lemmas(input, started, context)?
        }
        OperatorCall::RankReasoningPaths(input) => {
            run_rank_reasoning_paths(input, started, context)?
        }
    };

    context.ensure_within_budget(started)?;
    context.ensure_within_resource_limits(&output, started)?;
    context.check_cancellation()?;
    Ok(OperatorResult::new(call.kind(), output))
}

// ---------------------------------------------------------------------------
// Module A: analyze_structure
// ---------------------------------------------------------------------------

fn run_analyze_structure(
    input: &AnalyzeStructureInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);
    let result = parse_and_analyze(input)?;
    let dag_json = json!({
        "node_count": result.dependency_dag.nodes.len(),
        "edge_count": result.dependency_dag.edges.len(),
        "nodes": result.dependency_dag.nodes.iter().map(|node| json!({
            "id": node.id,
            "op": node.op,
            "expr": node.expr,
            "depth": node.depth,
        })).collect::<Vec<_>>(),
        "edges": result.dependency_dag.edges.iter().map(|edge| json!({
            "from": edge.from,
            "to": edge.to,
            "relation": edge.relation,
        })).collect::<Vec<_>>(),
    });
    let ast_json = json!({
        "id": result.ast_tree.id,
        "op": result.ast_tree.op,
        "value": result.ast_tree.value,
        "node_count": count_ast_nodes(&result.ast_tree),
    });

    let mut draft = OutputDraft::new(
        OperatorKind::AnalyzeStructure,
        &input_value,
        format!(
            "structure analysis ({}): {}",
            result.domain, result.canonical_form
        ),
    );
    draft.status = result.verification_status;
    draft.candidates = result.candidates;
    draft.explanations = result.mathematical_explanations;
    draft.evidence = result.evidence;
    draft.limitations = result.known_limitations;
    draft.next_ops = result.suggested_next_operations;
    draft.iterations = result.dependency_dag.nodes.len() as u64;
    draft.output_data = json!({
        "domain": result.domain,
        "canonical_form": result.canonical_form,
        "structural_fingerprint": result.structural_fingerprint,
        "variables": result.variables,
        "operation_histogram": result.operation_histogram,
        "symmetry_group_generators": result.symmetry_group_generators,
        "ast_tree": ast_json,
        "dependency_dag": dag_json,
        "ast_tokens": result.ast_tokens,
    });
    Ok(draft.finish(started, context.seed))
}

fn count_ast_nodes(node: &mathmind_engines::ASTNode) -> usize {
    1 + node.children.iter().map(count_ast_nodes).sum::<usize>()
}

// ---------------------------------------------------------------------------
// Module B: search_representations
// ---------------------------------------------------------------------------

fn run_search_representations(
    input: &SearchRepresentationsInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);
    let result = discover_representations(input)?;
    let graph_json = result.representation_graph.to_json();

    let mut draft = OutputDraft::new(
        OperatorKind::SearchRepresentations,
        &input_value,
        format!(
            "representation search ({}) from {}",
            result.domain, result.root_fingerprint
        ),
    );
    draft.status = result.verification_status;
    draft.candidates = result.candidates;
    draft.explanations = result.mathematical_explanations;
    draft.evidence = result.evidence;
    draft.limitations = result.known_limitations;
    draft.next_ops = result.suggested_next_operations;
    draft.iterations = result.representation_graph.node_count() as u64;
    draft.output_data = json!({
        "root_fingerprint": result.root_fingerprint,
        "domain": result.domain,
        "representation_graph": graph_json,
    });
    Ok(draft.finish(started, context.seed))
}

// ---------------------------------------------------------------------------
// Module C: discover_invariants
// ---------------------------------------------------------------------------

fn run_discover_invariants(
    input: &DiscoverInvariantsInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);
    let result = discover_invariants(input)?;
    let mut draft = OutputDraft::new(
        OperatorKind::DiscoverInvariants,
        &input_value,
        format!(
            "invariant discovery ({}): {} candidate(s)",
            result.system_type,
            result.candidates.len()
        ),
    );
    draft.status = result.verification_status;
    draft.candidates = result.candidates;
    draft.explanations = result.mathematical_explanations;
    draft.evidence = result.evidence;
    draft.limitations = result.known_limitations;
    draft.next_ops = result.suggested_next_operations;
    draft.iterations = draft.candidates.len() as u64;
    draft.output_data = json!({
        "system_type": result.system_type,
        "metadata": result.metadata,
    });
    Ok(draft.finish(started, context.seed))
}

// ---------------------------------------------------------------------------
// Module D: transfer_analogy
// ---------------------------------------------------------------------------

fn run_transfer_analogy(
    input: &TransferAnalogyInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);
    let result = transfer_analogy(input)?;
    let mapping: Vec<Value> = result
        .mapping
        .iter()
        .map(|(key, value)| json!([key, value]))
        .collect();

    let mut draft = OutputDraft::new(
        OperatorKind::TransferAnalogy,
        &input_value,
        format!(
            "cross-domain analogy: {} (similarity {:.4})",
            result.classification.as_str(),
            result.similarity_score
        ),
    );
    draft.status = result.verification_status;
    draft.candidates = result.candidates;
    draft.explanations = result.mathematical_explanations;
    draft.evidence = result.evidence;
    draft.limitations = result.known_limitations;
    draft.next_ops = result.suggested_next_operations;
    draft.iterations = 1;
    draft.output_data = json!({
        "classification": result.classification.as_str(),
        "similarity_score": result.similarity_score,
        "mapping": mapping,
        "claim_transfer_status": result.claim_transfer_status.map(|status| status.as_str()),
    });
    Ok(draft.finish(started, context.seed))
}

// ---------------------------------------------------------------------------
// Module E: find_recursive_structure
// ---------------------------------------------------------------------------

fn run_find_recursive_structure(
    input: &FindRecursiveStructureInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);
    let mut skipped = 0usize;

    let mut sequence: Vec<BigRational> = Vec::with_capacity(input.sequence.len());
    for value in &input.sequence {
        match scalar_to_rational(value) {
            Some(rational) => sequence.push(rational),
            None => skipped += 1,
        }
    }
    let matrix: Option<Vec<Vec<BigRational>>> = match &input.matrix {
        Some(matrix) => {
            let mut parsed = Vec::with_capacity(matrix.len());
            for row in matrix {
                let mut parsed_row = Vec::with_capacity(row.len());
                for value in row {
                    match scalar_to_rational(value) {
                        Some(rational) => parsed_row.push(rational),
                        None => skipped += 1,
                    }
                }
                parsed.push(parsed_row);
            }
            Some(parsed)
        }
        None => None,
    };

    let result = analyze_recursion(&RecursionInput {
        sequence: if sequence.is_empty() {
            None
        } else {
            Some(sequence)
        },
        expression: input.expression.clone(),
        matrix,
        graph: None,
        max_order: Some(usize::from(input.max_order)),
    });

    let mut limitations = result.limitations.clone();
    limitations.push(
        "Discovered recurrences and closed forms are CANDIDATE/REFUTED (never VERIFIED without Lean 4)."
            .to_owned(),
    );
    if skipped > 0 {
        limitations.push(format!(
            "{skipped} sequence/matrix entr(ies) were not exact rationals and were skipped."
        ));
    }

    let mut next_ops: Vec<SuggestedOperation> = Vec::new();
    if let Some(linear) = &result.linear_recurrence {
        next_ops.push(SuggestedOperation {
            operator_name: "search_representations".to_owned(),
            reason: "Derive companion matrix and rational generating function representation"
                .to_owned(),
            suggested_parameters: json_map(vec![(
                "domain",
                Value::String("recurrence".to_owned()),
            )]),
        });
        if linear.generating_function_denominator.is_some()
            || result
                .finite_differences
                .as_ref()
                .is_some_and(|differences| differences.polynomial_closed_form.is_some())
        {
            next_ops.push(SuggestedOperation {
                operator_name: "experiment".to_owned(),
                reason: "Numerically cross-check closed form against extended sequence terms"
                    .to_owned(),
                suggested_parameters: json_map(vec![(
                    "experiment_type",
                    Value::String("symbolic_sweep".to_owned()),
                )]),
            });
        }
    } else if result.circular_detected {
        next_ops.push(SuggestedOperation {
            operator_name: "analyze_structure".to_owned(),
            reason: "Inspect base cases and recursive structure for missing grounding".to_owned(),
            suggested_parameters: json_map(vec![(
                "domain",
                Value::String("recurrence".to_owned()),
            )]),
        });
    }

    let linear_json = result.linear_recurrence.as_ref().map(|linear| {
        let closed_form = result
            .finite_differences
            .as_ref()
            .and_then(|differences| differences.polynomial_closed_form.clone())
            .or_else(|| {
                match (
                    &linear.generating_function_numerator,
                    &linear.generating_function_denominator,
                ) {
                    (Some(numerator), Some(denominator)) => {
                        Some(format!("({numerator}) / ({denominator})"))
                    }
                    _ => None,
                }
            });
        json!({
            "order": linear.order,
            "coefficients": linear.coefficients.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "characteristic_polynomial": linear.characteristic_polynomial,
            "hankel_rank": linear.hankel_rank,
            "recurrence_equation": linear.recurrence_equation,
            "generating_function_numerator": linear.generating_function_numerator,
            "generating_function_denominator": linear.generating_function_denominator,
            "base_cases": linear.base_cases,
            "verified_terms": linear.verified_terms,
            "total_terms": linear.total_terms,
            "closed_form": closed_form,
        })
    });

    let mut draft = OutputDraft::new(
        OperatorKind::FindRecursiveStructure,
        &input_value,
        format!(
            "recursion analysis: {} candidate(s), circular={}",
            result.candidates.len(),
            result.circular_detected
        ),
    );
    let candidate_count = result.candidates.len();
    draft.status = result.verification_status;
    draft.candidates = result.candidates;
    draft.explanations = result.explanations;
    draft.evidence = result.evidence;
    draft.limitations = limitations;
    draft.next_ops = next_ops;
    draft.iterations = result.iterations as u64;
    draft.output_data = json!({
        "circular_detected": result.circular_detected,
        "well_founded": result.well_founded,
        "base_cases_verified": result.base_cases_verified,
        "candidate_count": candidate_count,
        "linear_recurrence": linear_json,
        "finite_differences": result.finite_differences.as_ref().map(|differences| json!({
            "degree": differences.degree,
            "polynomial_closed_form": differences.polynomial_closed_form,
            "verified_terms": differences.verified_terms,
        })),
    });
    Ok(draft.finish(started, context.seed))
}

// ---------------------------------------------------------------------------
// Module F: attack_conjecture
// ---------------------------------------------------------------------------

fn search_domain(domain: ConjectureDomain) -> SearchDomain {
    match domain {
        ConjectureDomain::Integers => SearchDomain::Integers,
        ConjectureDomain::Naturals => SearchDomain::Naturals,
        ConjectureDomain::Reals => SearchDomain::Reals,
        ConjectureDomain::Algebra => SearchDomain::Algebra,
        ConjectureDomain::Graph => SearchDomain::Graph,
        ConjectureDomain::Matrix => SearchDomain::Matrix,
    }
}

fn run_attack_conjecture(
    input: &AttackConjectureInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);
    let trials = usize::try_from(input.trials)
        .unwrap_or(usize::MAX)
        .min(usize::try_from(context.budget.max_iterations).unwrap_or(usize::MAX))
        .clamp(1, 50_000);
    let result = attack_conjecture(&AttackInput {
        conjecture: input.conjecture.clone(),
        domain: search_domain(input.domain),
        variables: input.variables.clone(),
        assumptions: input.assumptions.clone(),
        bounds: SearchBounds {
            bound: i64::from(input.search_bound),
            trials,
            seed: seed_u64(context.seed),
        },
    });

    let mut next_ops: Vec<SuggestedOperation> = Vec::new();
    if result.refuted {
        if let Some(restriction) = result.suggested_restrictions.first() {
            next_ops.push(SuggestedOperation {
                operator_name: "experiment".to_owned(),
                reason: format!(
                    "Probe restricted conjecture under weakest condition '{}'",
                    restriction.condition
                ),
                suggested_parameters: json_map(vec![
                    (
                        "experiment_type",
                        Value::String("bounded_exhaustive".to_owned()),
                    ),
                    ("expression", Value::String(input.conjecture.clone())),
                ]),
            });
        }
        next_ops.push(SuggestedOperation {
            operator_name: "generate_intermediate_lemmas".to_owned(),
            reason: "Inspect structural decomposition or refined lemma obligations".to_owned(),
            suggested_parameters: json_map(vec![(
                "target_statement",
                Value::String(result.suggested_restrictions.first().map_or_else(
                    || input.conjecture.clone(),
                    |restriction| restriction.restricted_conjecture.clone(),
                )),
            )]),
        });
    } else {
        next_ops.push(SuggestedOperation {
            operator_name: "generate_intermediate_lemmas".to_owned(),
            reason: "Decompose unrefuted conjecture into Lean-4-exportable proof obligations"
                .to_owned(),
            suggested_parameters: json_map(vec![
                ("target_statement", Value::String(input.conjecture.clone())),
                ("assumptions", json!(input.assumptions)),
            ]),
        });
    }

    let mut limitations = result.limitations.clone();
    limitations.push(
        "Bounded search and symbolic simplification never emit VERIFIED; formal proof requires Lean 4."
            .to_owned(),
    );

    let minimal = result.minimal_counterexample.as_ref().map(|witness| {
        json!({
            "assignment": witness.assignment_map(),
            "violation_detail": witness.violation_detail,
            "strategy": witness.strategy,
            "lhs_value": witness.lhs_value,
            "rhs_value": witness.rhs_value,
        })
    });
    let restrictions: Vec<Value> = result
        .suggested_restrictions
        .iter()
        .map(|restriction| {
            json!({
                "condition": restriction.condition,
                "restricted_conjecture": restriction.restricted_conjecture,
                "eliminated_counterexamples": restriction.eliminated_counterexamples,
                "total_counterexamples": restriction.total_counterexamples,
                "retention_ratio": restriction.retention_ratio(),
            })
        })
        .collect();

    let mut draft = OutputDraft::new(
        OperatorKind::AttackConjecture,
        &input_value,
        format!(
            "conjecture attack ({}): {}",
            input.domain_name(),
            truncate(&input.conjecture, 120)
        ),
    );
    draft.status = result.verification_status;
    draft.candidates = result.candidates;
    draft.explanations = result.explanations;
    draft.evidence = result.evidence;
    draft.limitations = limitations;
    draft.next_ops = next_ops;
    draft.iterations = result.tested_instances as u64;
    draft.parameters = json_map(vec![
        ("domain", json!(input.domain)),
        ("search_bound", json!(input.search_bound)),
        ("trials", json!(trials)),
    ]);
    draft.output_data = json!({
        "verdict": result.verdict.as_str(),
        "refuted": result.refuted,
        "symbolic_identity": result.symbolic_identity,
        "exhaustive_checked": result.exhaustive_checked,
        "tested_instances": result.tested_instances,
        "valid_instances": result.valid_instances,
        "undetermined_instances": result.undetermined_instances,
        "counterexamples_found": result.counterexamples_found,
        "minimal_counterexample": minimal,
        "suggested_restrictions": restrictions,
        "strategies_executed": result.strategies_executed,
        "variables": result.variables,
    });
    Ok(draft.finish(started, context.seed))
}

/// Small helper so the input summary can name the conjecture domain.
trait ConjectureDomainName {
    fn domain_name(&self) -> &'static str;
}

impl ConjectureDomainName for AttackConjectureInput {
    fn domain_name(&self) -> &'static str {
        match self.domain {
            ConjectureDomain::Integers => "integers",
            ConjectureDomain::Naturals => "naturals",
            ConjectureDomain::Reals => "reals",
            ConjectureDomain::Algebra => "algebra",
            ConjectureDomain::Graph => "graph",
            ConjectureDomain::Matrix => "matrix",
        }
    }
}

pub(crate) fn truncate(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

// ---------------------------------------------------------------------------
// Concrete-object extraction for Modules G
// ---------------------------------------------------------------------------

fn json_label(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(flag) => if *flag { "True" } else { "False" }.to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn string_list(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items.iter().map(json_label).collect(),
        other => vec![json_label(other)],
    }
}

fn table_rows(value: &Value, elements: &[String]) -> Result<Vec<Vec<String>>> {
    let Value::Array(rows) = value else {
        return Err(MathMindError::unsupported_notation(
            "Operation table must be a JSON array of rows.",
        )
        .into());
    };
    let mut parsed = Vec::with_capacity(rows.len());
    for row in rows {
        let Value::Array(entries) = row else {
            return Err(MathMindError::unsupported_notation(
                "Operation table rows must be JSON arrays.",
            )
            .into());
        };
        parsed.push(
            entries
                .iter()
                .map(|entry| match entry {
                    Value::Number(number) => number
                        .as_u64()
                        .and_then(|index| elements.get(index as usize))
                        .cloned()
                        .unwrap_or_else(|| number.to_string()),
                    other => json_label(other),
                })
                .collect(),
        );
    }
    Ok(parsed)
}

fn parse_modulus(value: &Value) -> Result<u32> {
    let modulus = match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    }
    .ok_or_else(|| MathMindError::unsupported_notation("'modulus' must be a positive integer."))?;
    u32::try_from(modulus).map_err(|_| {
        MathMindError::unsupported_notation(format!("Modulus {modulus} exceeds the u32 range."))
            .into()
    })
}

/// Build a concrete object from an open-ended problem dictionary.
///
/// Supported payloads (first match wins): `modulus`, algebraic tables
/// (`elements` + `table`/`operation_table`/`op`, optionally `mul_table`),
/// relations (`pairs`/`relation`), distance matrices, topologies, matrix sets,
/// vector spaces, and graphs (`edges`/`adjacency_matrix`).
pub fn concrete_object_from_problem(problem: &JsonMap) -> Result<ConcreteObject> {
    let get = |key: &str| problem.get(key);

    // Vector and matrix sets are recognized before `modulus`: a finite vector
    // space over GF(p) carries both `vectors` and `modulus`.
    if let Some(vectors_value) = get("vectors") {
        let vectors = rational_matrix(vectors_value)?;
        let modulus = match get("modulus") {
            Some(value) => Some(parse_modulus(value)?),
            None => None,
        };
        return Ok(ConcreteObject::vector_space(vectors, modulus));
    }

    if let Some(matrices_value) = get("matrices") {
        let Value::Array(entries) = matrices_value else {
            return Err(
                MathMindError::unsupported_notation("'matrices' must be a JSON array.").into(),
            );
        };
        let matrices = entries
            .iter()
            .map(rational_matrix)
            .collect::<Result<Vec<_>>>()?;
        return Ok(ConcreteObject::matrix_set(matrices));
    }

    if let Some(modulus_value) = get("modulus") {
        let modulus = parse_modulus(modulus_value)?;
        let two_operations = match get("operations") {
            Some(Value::Array(operations)) => {
                let has = |name: &str| operations.iter().any(|value| value == name);
                has("add") && has("mul")
            }
            Some(Value::String(operation)) => operation == "both",
            _ => !matches!(
                get("operation").and_then(Value::as_str),
                Some("add") | Some("mul")
            ),
        };
        return ConcreteObject::mod_arithmetic(modulus, two_operations).map_err(Into::into);
    }

    if let Some(elements_value) = get("elements") {
        let elements = string_list(elements_value);
        if let Some(table_value) = get("table")
            .or_else(|| get("operation_table"))
            .or_else(|| get("op"))
        {
            let addition = table_rows(table_value, &elements)?;
            if let Some(multiplication_value) = get("mul_table").or_else(|| get("mul")) {
                let multiplication = table_rows(multiplication_value, &elements)?;
                return Ok(ConcreteObject::two_operation_table(
                    elements,
                    addition,
                    multiplication,
                ));
            }
            return Ok(ConcreteObject::cayley_table(elements, addition));
        }
    }

    if let Some(pairs_value) = get("pairs").or_else(|| get("relation")) {
        let mut pairs: Vec<(String, String)> = Vec::new();
        if let Value::Array(entries) = pairs_value {
            for entry in entries {
                if let Value::Array(pair) = entry {
                    if pair.len() >= 2 {
                        pairs.push((json_label(&pair[0]), json_label(&pair[1])));
                    }
                }
            }
        }
        let elements = get("elements")
            .or_else(|| get("carrier"))
            .map(string_list)
            .unwrap_or_else(|| {
                let mut labels: BTreeSet<String> = BTreeSet::new();
                for (left, right) in &pairs {
                    labels.insert(left.clone());
                    labels.insert(right.clone());
                }
                labels.into_iter().collect()
            });
        return Ok(ConcreteObject::relation(elements, pairs));
    }

    if let Some(distance_value) = get("distance_matrix").or_else(|| get("distances")) {
        return Ok(ConcreteObject::distance_matrix(rational_matrix(
            distance_value,
        )?));
    }

    if let Some(open_sets_value) = get("open_sets").or_else(|| get("topology")) {
        let carrier = get("carrier")
            .or_else(|| get("universe"))
            .map(string_list)
            .unwrap_or_default();
        let open_sets: Vec<Vec<String>> = match open_sets_value {
            Value::Array(sets) => sets.iter().map(string_list).collect(),
            other => vec![string_list(other)],
        };
        return Ok(ConcreteObject::topology(carrier, open_sets));
    }

    if get("edges").is_some() || get("adjacency_matrix").is_some() || get("adjacency").is_some() {
        return Ok(ConcreteObject::Graph(graph_from_problem(problem)?));
    }

    Err(MathMindError::unsupported_notation(
        "Unsupported concrete object representation in problem dictionary.",
    )
    .into())
}

fn graph_from_problem(problem: &JsonMap) -> Result<Graph> {
    let directed = problem
        .get("directed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut graph = Graph::new(directed);
    if let Some(Value::Array(edges)) = problem.get("edges") {
        for edge in edges {
            if let Value::Array(pair) = edge {
                if pair.len() >= 2 {
                    let source = json_label(&pair[0]);
                    let target = json_label(&pair[1]);
                    graph.add_node(source.clone());
                    graph.add_node(target.clone());
                    graph.add_unweighted_edge(source, target);
                }
            }
        }
    }
    if let Some(adjacency) = problem
        .get("adjacency_matrix")
        .or_else(|| problem.get("adjacency"))
    {
        let matrix = rational_matrix(adjacency)?;
        for (row_index, row) in matrix.iter().enumerate() {
            for (column_index, value) in row.iter().enumerate() {
                if !value.is_zero() && (directed || row_index <= column_index) {
                    let source = row_index.to_string();
                    let target = column_index.to_string();
                    graph.add_node(source.clone());
                    graph.add_node(target.clone());
                    graph.add_unweighted_edge(source, target);
                }
            }
        }
    }
    Ok(graph)
}

fn normalize_structure_name(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

/// Parse an abstract structure name (`Group`, `abelian_group`, ...).
pub fn parse_abstract_structure(name: &str) -> Result<AbstractStructure> {
    let normalized = normalize_structure_name(name);
    AbstractStructure::ALL
        .into_iter()
        .find(|structure| normalize_structure_name(structure.as_str()) == normalized)
        .ok_or_else(|| {
            MathMindError::unsupported_notation(format!("Unknown abstract structure {name:?}"))
                .into()
        })
}

// ---------------------------------------------------------------------------
// Module G: abstract_problem
// ---------------------------------------------------------------------------

fn run_abstract_problem(
    input: &AbstractProblemInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);
    let object = concrete_object_from_problem(&input.problem)?;

    let mut targets = Vec::new();
    let mut unknown = Vec::new();
    for name in &input.target_structures {
        match parse_abstract_structure(name) {
            Ok(structure) => targets.push(structure),
            Err(_) => unknown.push(name.clone()),
        }
    }

    let result = abstract_object(&object, &targets);
    let mut limitations = result.limitations.clone();
    if !unknown.is_empty() {
        limitations.push(format!("Ignored unknown target structures: {unknown:?}."));
    }
    limitations.push(
        "Finite axiom checking classifies concrete structures as CANDIDATE/REFUTED (not formal Lean VERIFIED)."
            .to_owned(),
    );

    let next_ops = vec![SuggestedOperation {
        operator_name: "refine_abstraction".to_owned(),
        reason: format!(
            "Tighten or repair abstraction '{}' if additional axioms are needed",
            result.chosen_abstraction.as_str()
        ),
        suggested_parameters: json_map(vec![
            ("problem", json!(input.problem)),
            (
                "current_abstraction",
                Value::String(result.chosen_abstraction.as_str().to_owned()),
            ),
        ]),
    }];

    let mut draft = OutputDraft::new(
        OperatorKind::AbstractProblem,
        &input_value,
        format!(
            "abstraction ({}) -> {}",
            result.detected_kind,
            result.chosen_abstraction.as_str()
        ),
    );
    draft.status = result.verification_status;
    draft.candidates = result.candidates;
    draft.explanations = result.explanations;
    draft.evidence = result.evidence;
    draft.limitations = limitations;
    draft.next_ops = next_ops;
    draft.iterations = result.classifications.len() as u64;
    draft.output_data = json!({
        "detected_kind": result.detected_kind,
        "chosen_abstraction": result.chosen_abstraction.as_str(),
        "matching_structures": result.matching_structures.iter().map(|structure| structure.as_str()).collect::<Vec<_>>(),
        "preserved_properties": result.preserved_properties,
        "lost_properties": result.lost_properties,
        "element_map": result.mapping.element_map,
    });
    Ok(draft.finish(started, context.seed))
}

// ---------------------------------------------------------------------------
// Module G: refine_abstraction
// ---------------------------------------------------------------------------

fn run_refine_abstraction(
    input: &RefineAbstractionInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);
    let object = concrete_object_from_problem(&input.problem)?;
    let current = parse_abstract_structure(&input.current_abstraction)?;
    let counterexample_text = match &input.counterexample {
        Some(counterexample) => Some(serde_json::to_string(counterexample)?),
        None => None,
    };
    let result = refine_abstraction(
        &object,
        current,
        counterexample_text.as_deref(),
        &input.required_properties,
    );

    let digest = sha256_hex(&format!(
        "{}->{}",
        result.previous_abstraction.as_str(),
        result.refined_abstraction.as_str()
    ));
    let candidate = CandidateResult {
        id: format!("refined_{}", &digest[..16]),
        title: format!(
            "Refined Abstraction: {}",
            result.refined_abstraction.as_str()
        ),
        domain: "abstraction".to_owned(),
        expression: format!(
            "{} -> {}",
            result.previous_abstraction.as_str(),
            result.refined_abstraction.as_str()
        ),
        canonical_form: result.refined_abstraction.as_str().to_owned(),
        score: if result.satisfied_in_concrete {
            0.95
        } else {
            0.35
        },
        verification_status: result.verification_status,
        holding_conditions: result.added_axioms.clone(),
        formalizable_lean: None,
        metadata: json_map(vec![
            (
                "previous_abstraction",
                json!(result.previous_abstraction.as_str()),
            ),
            (
                "refined_abstraction",
                json!(result.refined_abstraction.as_str()),
            ),
            ("missing_axioms", json!(result.missing_axioms)),
            ("added_axioms", json!(result.added_axioms)),
            ("satisfied_in_concrete", json!(result.satisfied_in_concrete)),
            (
                "counterexample_eliminated",
                json!(result.counterexample_eliminated),
            ),
            (
                "newly_preserved_properties",
                json!(result.newly_preserved_properties),
            ),
        ]),
    };

    let mut limitations = vec![
        "Refinement checks finite axiom hierarchy chains; infinite structures require symbolic or Lean 4 proofs."
            .to_owned(),
    ];
    if !result.missing_axioms.is_empty() {
        limitations.push(format!(
            "Missing axioms after refinement: {:?}.",
            result.missing_axioms
        ));
    }

    let next_ops = vec![SuggestedOperation {
        operator_name: "abstract_problem".to_owned(),
        reason: format!(
            "Verify full axiom profile of refined target '{}'",
            result.refined_abstraction.as_str()
        ),
        suggested_parameters: json_map(vec![
            ("problem", json!(input.problem)),
            (
                "target_structures",
                json!([result.refined_abstraction.as_str()]),
            ),
        ]),
    }];

    let mut draft = OutputDraft::new(
        OperatorKind::RefineAbstraction,
        &input_value,
        format!(
            "refine {} -> {}",
            result.previous_abstraction.as_str(),
            result.refined_abstraction.as_str()
        ),
    );
    draft.status = result.verification_status;
    draft.candidates = vec![candidate];
    draft.explanations = result.explanations;
    draft.evidence = result.evidence;
    draft.limitations = limitations;
    draft.next_ops = next_ops;
    draft.iterations = result.added_axioms.len().max(1) as u64;
    draft.parameters = json_map(vec![(
        "current_abstraction",
        Value::String(input.current_abstraction.clone()),
    )]);
    draft.output_data = json!({
        "previous_abstraction": result.previous_abstraction.as_str(),
        "refined_abstraction": result.refined_abstraction.as_str(),
        "added_axioms": result.added_axioms,
        "missing_axioms": result.missing_axioms,
        "satisfied_in_concrete": result.satisfied_in_concrete,
        "counterexample_eliminated": result.counterexample_eliminated,
        "newly_preserved_properties": result.newly_preserved_properties,
    });
    Ok(draft.finish(started, context.seed))
}

// ---------------------------------------------------------------------------
// Module H: experiment
// ---------------------------------------------------------------------------

fn engine_experiment_type(value: CoreExperimentType) -> EngineExperimentType {
    match value {
        CoreExperimentType::SymbolicSweep => EngineExperimentType::SymbolicSweep,
        CoreExperimentType::NumericalEval => EngineExperimentType::NumericalEval,
        CoreExperimentType::MonteCarlo => EngineExperimentType::MonteCarlo,
        CoreExperimentType::BoundedExhaustive => EngineExperimentType::BoundedExhaustive,
        CoreExperimentType::AsymptoticScaling => EngineExperimentType::AsymptoticScaling,
    }
}

fn parameter_spec(value: &ParameterValues) -> Option<ParameterSpec> {
    match value {
        ParameterValues::List(values) => {
            let parsed: Vec<BigRational> =
                values.iter().filter_map(json_number_to_rational).collect();
            (!parsed.is_empty()).then_some(ParameterSpec::List(parsed))
        }
        ParameterValues::Map(map) => {
            if let Some(Value::Array(values)) = map.get("values") {
                let parsed: Vec<BigRational> =
                    values.iter().filter_map(json_number_to_rational).collect();
                return (!parsed.is_empty()).then_some(ParameterSpec::List(parsed));
            }
            let min = map.get("min").and_then(json_number_to_rational);
            let max = map.get("max").and_then(json_number_to_rational);
            match (min, max) {
                (Some(min), Some(max)) => {
                    if let Some(points) = map.get("points").and_then(Value::as_u64) {
                        Some(ParameterSpec::RationalRange {
                            min,
                            max,
                            points: usize::try_from(points.max(1)).unwrap_or(1),
                        })
                    } else if min.is_integer() && max.is_integer() {
                        let step = map.get("step").and_then(Value::as_u64).unwrap_or(1).max(1);
                        Some(ParameterSpec::IntegerRange {
                            min: min.to_integer().try_into().ok()?,
                            max: max.to_integer().try_into().ok()?,
                            step,
                        })
                    } else {
                        Some(ParameterSpec::RationalRange {
                            min,
                            max,
                            points: 11,
                        })
                    }
                }
                _ => {
                    let parsed: Vec<BigRational> =
                        map.values().filter_map(json_number_to_rational).collect();
                    (!parsed.is_empty()).then_some(ParameterSpec::List(parsed))
                }
            }
        }
    }
}

fn experiment_summary_json(result: &mathmind_engines::ExperimentResult) -> Value {
    let summary = &result.summary;
    json!({
        "experiment_type": summary.experiment_type.as_str(),
        "seed": summary.seed,
        "total_evaluations": summary.total_evaluations,
        "successful_evaluations": summary.successful_evaluations,
        "failed_evaluations": summary.failed_evaluations,
        "undefined_evaluations": summary.undefined_evaluations,
        "exhaustive_completed": summary.exhaustive_completed,
        "numeric_mean": summary.numeric_mean.as_ref().map(ToString::to_string),
        "numeric_min": summary.numeric_min.as_ref().map(ToString::to_string),
        "numeric_max": summary.numeric_max.as_ref().map(ToString::to_string),
        "numeric_std": summary.numeric_std,
        "equation_hold_count": summary.equation_hold_count,
        "predicate_pass_count": summary.predicate_pass_count,
        "predicate_fail_count": summary.predicate_fail_count,
        "predicate_pass_rate": summary.predicate_pass_rate,
        "detected_patterns": summary.detected_patterns.iter().map(|pattern| pattern.label()).collect::<Vec<_>>(),
        "fingerprint": result.fingerprint,
    })
}

fn run_experiment_operator(
    input: &ExperimentInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);

    let engine_type = engine_experiment_type(input.experiment_type);
    let trial_cap = usize::try_from(context.budget.max_iterations)
        .unwrap_or(usize::MAX)
        .max(1);
    let mut config = ExperimentConfig::new(engine_type, input.expression.clone())
        .with_seed(seed_u64(context.seed))
        .with_trials(
            usize::try_from(input.trials)
                .unwrap_or(usize::MAX)
                .clamp(1, trial_cap),
        )
        .with_max_iterations(trial_cap);
    let mut dropped_parameters: Vec<String> = Vec::new();
    for (name, values) in &input.parameters {
        match parameter_spec(values) {
            Some(spec) => {
                config = config.with_parameter(name, spec);
            }
            None => dropped_parameters.push(name.clone()),
        }
    }
    if let Some(predicate) = &input.predicate {
        config = config.with_predicate(predicate.clone());
    }

    let result = run_experiment(&config)?;
    // Defensive cap: the engine has no VERIFIED variant, but the orchestrator
    // contract must never let an experiment claim formal verification.
    let status = if result.verification_status == VerificationStatus::Verified {
        VerificationStatus::Candidate
    } else {
        result.verification_status
    };

    let mut limitations = result.limitations.clone();
    limitations.push("Experiments produce evidence, never proofs.".to_owned());
    if !dropped_parameters.is_empty() {
        limitations.push(format!(
            "Ignored parameter specifications that could not be parsed: {dropped_parameters:?}."
        ));
    }

    let next_ops = vec![SuggestedOperation {
        operator_name: "attack_conjecture".to_owned(),
        reason: "Test empirical hypothesis against boundary and adversarial counterexamples"
            .to_owned(),
        suggested_parameters: json_map(vec![(
            "conjecture",
            Value::String(input.expression.clone()),
        )]),
    }];

    let summary_json = experiment_summary_json(&result);
    let fingerprint = result.fingerprint.clone();
    let mut draft = OutputDraft::new(
        OperatorKind::Experiment,
        &input_value,
        format!(
            "experiment ({}): {}",
            engine_type.as_str(),
            truncate(&input.expression, 120)
        ),
    );
    draft.status = status;
    draft.candidates = result.candidates();
    draft.explanations = result.explanations;
    draft.evidence = result.evidence;
    draft.limitations = limitations;
    draft.next_ops = next_ops;
    draft.iterations = result.summary.total_evaluations as u64;
    draft.parameters = json_map(vec![
        ("experiment_type", json!(input.experiment_type)),
        ("trials", json!(input.trials)),
    ]);
    draft.output_data = json!({
        "experiment_summary": summary_json,
        "fingerprint": fingerprint,
    });
    Ok(draft.finish(started, context.seed))
}

// ---------------------------------------------------------------------------
// Operator 10: generate_intermediate_lemmas
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct LemmaDraft {
    id: String,
    title: String,
    domain: String,
    expression: String,
    canonical_form: String,
    score: f64,
    status: VerificationStatus,
    holding_conditions: Vec<String>,
    formalizable_lean: Option<String>,
    depends_on: Vec<String>,
    role: String,
    metadata: JsonMap,
}

fn to_lean_ident(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let prefixed =
        if cleaned.is_empty() || cleaned.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
            format!("l_{cleaned}")
        } else {
            cleaned
        };
    prefixed.chars().take(48).collect()
}

fn expr_to_lean(expr: &str) -> String {
    expr.replace("**", "^")
        .replace("==", "=")
        .replace("!=", "≠")
}

fn is_lean_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {
            chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        }
        _ => false,
    }
}

fn lean_skeleton(
    lemma_name: &str,
    variables: &[String],
    statement: &str,
    domain: &str,
    assumptions: &[String],
) -> String {
    let lean_type = if matches!(
        domain,
        "naturals" | "combinatorics" | "sequence" | "recurrence"
    ) {
        "Nat"
    } else {
        "Int"
    };
    let variables: Vec<&String> = variables
        .iter()
        .filter(|variable| is_lean_identifier(variable))
        .take(6)
        .collect();
    let binders = variables
        .iter()
        .map(|variable| format!("({variable} : {lean_type})"))
        .collect::<Vec<_>>()
        .join(" ");
    let assumption_binders = assumptions
        .iter()
        .filter(|assumption| !assumption.trim().is_empty())
        .take(3)
        .enumerate()
        .map(|(index, assumption)| {
            format!("(h_{} : {})", index + 1, expr_to_lean(assumption.trim()))
        })
        .collect::<Vec<_>>()
        .join(" ");
    let mut header = format!("theorem {}", to_lean_ident(lemma_name));
    if !binders.is_empty() {
        header.push(' ');
        header.push_str(&binders);
    }
    if !assumption_binders.is_empty() {
        header.push(' ');
        header.push_str(&assumption_binders);
    }
    format!("{header} : {}", expr_to_lean(statement))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn make_lemma_id(title: &str, expression: &str, index: usize) -> String {
    let digest = sha256_hex(&format!("{index}::{title}::{expression}"));
    format!("lemma_{}_{}", index + 1, &digest[..10])
}

fn topological_sort_lemmas(items: Vec<LemmaDraft>) -> Vec<LemmaDraft> {
    let insertion_order: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
    let mut by_id: BTreeMap<String, LemmaDraft> = items
        .into_iter()
        .map(|item| (item.id.clone(), item))
        .collect();
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut ordered: Vec<LemmaDraft> = Vec::new();

    fn visit(
        id: &str,
        by_id: &mut BTreeMap<String, LemmaDraft>,
        visited: &mut BTreeSet<String>,
        stack: &mut BTreeSet<String>,
        ordered: &mut Vec<LemmaDraft>,
    ) {
        if visited.contains(id) || stack.contains(id) {
            return;
        }
        stack.insert(id.to_owned());
        let dependencies = by_id
            .get(id)
            .map(|node| node.depends_on.clone())
            .unwrap_or_default();
        let mut valid_dependencies = Vec::new();
        for dependency in dependencies {
            if dependency != id && by_id.contains_key(&dependency) {
                visit(&dependency, by_id, visited, stack, ordered);
                valid_dependencies.push(dependency);
            }
        }
        if let Some(node) = by_id.get_mut(id) {
            node.depends_on = valid_dependencies;
        }
        stack.remove(id);
        visited.insert(id.to_owned());
        if let Some(node) = by_id.remove(id) {
            ordered.push(node);
        }
    }

    for id in insertion_order {
        visit(
            &id,
            &mut by_id,
            &mut visited,
            &mut BTreeSet::new(),
            &mut ordered,
        );
    }
    ordered
}

fn collect_symbols(expr: &Expr, out: &mut BTreeSet<String>) {
    match expr {
        Expr::Number(_) => {}
        Expr::Symbol(name) => {
            out.insert(name.clone());
        }
        Expr::Unary { operand, .. } => collect_symbols(operand, out),
        Expr::Binary { lhs, rhs, .. } => {
            collect_symbols(lhs, out);
            collect_symbols(rhs, out);
        }
        Expr::Call { args, .. } => {
            for arg in args {
                collect_symbols(arg, out);
            }
        }
    }
}

fn expression_variables(expr: &Expr) -> Vec<String> {
    let mut symbols = BTreeSet::new();
    collect_symbols(expr, &mut symbols);
    symbols.into_iter().collect()
}

fn evaluate_at(expr: &Expr, variables: &[String], value: i64) -> Option<BigRational> {
    let mut context = EvalContext::new();
    for variable in variables {
        context = context.bind(variable, BigRational::from_integer(BigInt::from(value)));
    }
    expr.evaluate_with(&context).ok()
}

fn lemma_metadata(entries: Vec<(&str, Value)>) -> JsonMap {
    json_map(entries)
}

fn representation_form_name(candidate: &CandidateResult) -> Option<String> {
    candidate
        .metadata
        .get("form_name")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn has_implication_hint(text: &str) -> bool {
    text.contains("=>") || text.contains("->") || {
        let lower = text.to_lowercase();
        lower.contains("if ") && lower.contains(" then")
    }
}

fn candidate_domain_from_name(domain: &str) -> ConjectureDomain {
    match domain {
        "naturals" => ConjectureDomain::Naturals,
        "reals" => ConjectureDomain::Reals,
        "algebra" => ConjectureDomain::Algebra,
        "graph" => ConjectureDomain::Graph,
        "matrix" => ConjectureDomain::Matrix,
        _ => ConjectureDomain::Integers,
    }
}

fn identifier_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn exact_equivalence_status(
    lhs: &Expr,
    rhs: &Expr,
) -> (VerificationStatus, Option<String>, Option<EvidenceItem>) {
    use mathmind_engines::polynomial::Poly;

    let mut symbols = BTreeSet::new();
    collect_symbols(lhs, &mut symbols);
    collect_symbols(rhs, &mut symbols);
    let variables: Vec<String> = symbols.into_iter().collect();
    if let (Some(lhs_poly), Some(rhs_poly)) = (
        Poly::from_expr(lhs, &variables),
        Poly::from_expr(rhs, &variables),
    ) {
        let difference = lhs_poly.sub(&rhs_poly);
        if difference.is_zero() {
            return (
                VerificationStatus::Candidate,
                Some("0".to_owned()),
                Some(EvidenceItem {
                    kind: "polynomial_normal_form".to_owned(),
                    description: "Exact multivariate polynomial normal form of lhs - rhs is zero (pending Lean 4 check for formal VERIFIED)."
                        .to_owned(),
                    symbolic_check: Some(true),
                    numerical_trials: None,
                    counterexample: None,
                    data: json_map(vec![
                        ("normal_form", json!("0")),
                        ("variables", json!(variables)),
                    ]),
                }),
            );
        }
        let normal_form = difference.to_canonical_string();
        return (
            VerificationStatus::Inconclusive,
            Some(normal_form.clone()),
            Some(EvidenceItem {
                kind: "polynomial_normal_form".to_owned(),
                description: format!(
                    "Exact polynomial normal form of lhs - rhs is {normal_form}; a non-zero normal form is not by itself a counterexample."
                ),
                symbolic_check: None,
                numerical_trials: None,
                counterexample: None,
                data: json_map(vec![("normal_form", json!(normal_form))]),
            }),
        );
    }
    let (status, evidence) = mathmind_engines::check_symbolic_equivalence(lhs, rhs);
    let simplified = evidence
        .data
        .get("simplified_diff")
        .and_then(Value::as_str)
        .map(str::to_owned);
    (status, simplified, Some(evidence))
}

fn run_generate_intermediate_lemmas(
    input: &GenerateIntermediateLemmasInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);
    let target = input.target_statement.trim().to_owned();
    if target.is_empty() {
        return Err(MathMindError::unsupported_notation("target_statement cannot be empty").into());
    }
    let domain = {
        let trimmed = input.domain.trim().to_lowercase();
        if trimmed.is_empty() {
            "algebra".to_owned()
        } else {
            trimmed
        }
    };
    let assumptions: Vec<String> = input
        .assumptions
        .iter()
        .map(|assumption| assumption.trim().to_owned())
        .filter(|assumption| !assumption.is_empty())
        .collect();
    let max_lemmas = usize::from(input.max_lemmas).max(1);
    let hits = &context.knowledge_hits;

    let mut raw_lemmas: Vec<LemmaDraft> = Vec::new();
    let mut evidence: Vec<EvidenceItem> = Vec::new();
    let mut explanations: Vec<String> = Vec::new();
    let mut limitations = vec![
        "Generated sub-lemmas are structural decompositions tagged CANDIDATE until formally proven in Lean 4."
            .to_owned(),
    ];
    let mut overall_status = VerificationStatus::Candidate;

    // 1. Knowledge-memory matches become foundational supporting lemmas.
    //
    // Only supporting tiers may be premises: a REFUTED item from
    // REJECTED_OR_INVALID_RESULTS must never be presented as a prerequisite,
    // and the source status is preserved instead of being upgraded.
    let supporting_hits: Vec<&KnowledgeHit> = hits
        .iter()
        .filter(|hit| is_supporting_knowledge_tier(&hit.tier))
        .collect();
    let excluded_hits = hits.len() - supporting_hits.len();
    if excluded_hits > 0 {
        limitations.push(format!(
            "Excluded {excluded_hits} knowledge hit(s) from unsupported tiers (including REJECTED_OR_INVALID_RESULTS) as supporting premises."
        ));
    }
    let mut prior_ids: Vec<String> = Vec::new();
    let mut prior_hit_ids: Vec<String> = Vec::new();
    for hit in supporting_hits.iter().take(2) {
        let statement = if hit.statement_text.trim().is_empty() {
            hit.canonical_form.clone()
        } else {
            hit.statement_text.clone()
        };
        if statement.trim().is_empty() {
            continue;
        }
        let id = make_lemma_id(
            &format!("prior_{}", hit.title),
            &statement,
            raw_lemmas.len(),
        );
        let status = premise_status(hit.verification_status);
        prior_ids.push(id.clone());
        prior_hit_ids.push(hit.id.clone());
        raw_lemmas.push(LemmaDraft {
            id,
            title: format!("Prior Knowledge Lemma: {}", hit.title),
            domain: if hit.domain.is_empty() {
                domain.clone()
            } else {
                hit.domain.clone()
            },
            expression: statement.clone(),
            canonical_form: if hit.canonical_form.is_empty() {
                statement.clone()
            } else {
                hit.canonical_form.clone()
            },
            score: (0.75 + 0.2 * hit.score).min(0.99),
            status,
            holding_conditions: vec![
                format!("tier={}", hit.tier),
                format!("source_status={}", hit.verification_status.as_str()),
            ],
            formalizable_lean: Some(lean_skeleton(
                &format!("prior_lemma_{}", raw_lemmas.len() + 1),
                &[],
                &statement,
                &domain,
                &[],
            )),
            depends_on: Vec::new(),
            role: "knowledge_memory_premise".to_owned(),
            metadata: lemma_metadata(vec![
                ("knowledge_item_id", json!(hit.id)),
                ("similarity_score", json!(hit.score)),
                ("source_tier", json!(hit.tier)),
                (
                    "source_verification_status",
                    json!(hit.verification_status.as_str()),
                ),
            ]),
        });
    }
    if !prior_ids.is_empty() {
        evidence.push(EvidenceItem {
            kind: "knowledge_memory_match".to_owned(),
            description: format!(
                "Retrieved {} related item(s) from Knowledge Memory as prerequisite lemmas.",
                prior_ids.len()
            ),
            symbolic_check: None,
            numerical_trials: None,
            counterexample: None,
            data: lemma_metadata(vec![("matched_ids", json!(prior_hit_ids))]),
        });
    }

    let is_recurrence = has_indexed_call(&target) || domain == "recurrence" || domain == "sequence";
    let is_invariant_goal = matches!(domain.as_str(), "invariant" | "transition" | "dynamical")
        || target.to_lowercase().contains("invariant");
    let has_implication = has_implication_hint(&target)
        || ["<=", ">=", "<", ">", "!="]
            .iter()
            .any(|operator| target.contains(operator));

    if is_recurrence {
        // 2. Recurrence decomposition (Modules A, B, E).
        let variables = match parse_and_analyze(&AnalyzeStructureInput {
            expression: Some(target.clone()),
            ..Default::default()
        }) {
            Ok(structure) => {
                explanations.push(format!(
                    "Module A parsed recurrence statement '{}'.",
                    structure.canonical_form
                ));
                if structure.variables.is_empty() {
                    vec!["n".to_owned()]
                } else {
                    structure.variables
                }
            }
            Err(_) => vec!["n".to_owned()],
        };

        let base_id = make_lemma_id("recurrence_base_case", &target, raw_lemmas.len());
        raw_lemmas.push(LemmaDraft {
            id: base_id.clone(),
            title: "Recurrence Base-Case Grounding".to_owned(),
            domain: "recurrence".to_owned(),
            expression: format!("Base cases of '{target}' satisfy well-founded initialization"),
            canonical_form: "base_cases_grounded".to_owned(),
            score: 0.88,
            status: VerificationStatus::Candidate,
            holding_conditions: if assumptions.is_empty() {
                vec!["n >= 0".to_owned()]
            } else {
                assumptions.clone()
            },
            formalizable_lean: Some(lean_skeleton(
                "recurrence_base_case",
                &variables,
                &target,
                "recurrence",
                &assumptions,
            )),
            depends_on: prior_ids.clone(),
            role: "base_case".to_owned(),
            metadata: JsonMap::new(),
        });

        if let Ok(representations) = discover_representations(&SearchRepresentationsInput {
            expression: Some(target.clone()),
            domain: "recurrence".to_owned(),
            max_depth: 2,
            ..Default::default()
        }) {
            for candidate in representations.candidates {
                let Some(form_name) = representation_form_name(&candidate) else {
                    continue;
                };
                if form_name != "recurrence_companion_matrix"
                    && form_name != "generating_function_rational"
                {
                    continue;
                }
                let id = make_lemma_id(&form_name, &candidate.expression, raw_lemmas.len());
                let lean = lean_skeleton(
                    &form_name,
                    &variables,
                    &candidate.canonical_form,
                    "recurrence",
                    &[],
                );
                raw_lemmas.push(LemmaDraft {
                    id,
                    title: format!("Structural Reformulation ({form_name})"),
                    domain: candidate.domain,
                    expression: candidate.expression,
                    canonical_form: candidate.canonical_form,
                    score: candidate.score,
                    status: VerificationStatus::Candidate,
                    holding_conditions: if candidate.holding_conditions.is_empty() {
                        assumptions.clone()
                    } else {
                        candidate.holding_conditions
                    },
                    formalizable_lean: Some(lean),
                    depends_on: vec![base_id.clone()],
                    role: "representation_bridge".to_owned(),
                    metadata: lemma_metadata(vec![("form_name", json!(form_name))]),
                });
            }
        }

        let recursion = analyze_recursion(&RecursionInput {
            expression: Some(target.clone()),
            ..Default::default()
        });
        if recursion.circular_detected {
            overall_status = VerificationStatus::Refuted;
            limitations.push("Module E detected circular or ungrounded recurrence.".to_owned());
        }
        let mut previous = raw_lemmas
            .last()
            .map(|lemma| lemma.id.clone())
            .unwrap_or_else(|| base_id.clone());
        for candidate in recursion.candidates.into_iter().take(2) {
            let id = make_lemma_id(&candidate.title, &candidate.expression, raw_lemmas.len());
            let lean = lean_skeleton(
                "recurrence_inductive_step",
                &variables,
                &candidate.canonical_form,
                "recurrence",
                &[],
            );
            raw_lemmas.push(LemmaDraft {
                id: id.clone(),
                title: candidate.title,
                domain: "recurrence".to_owned(),
                expression: candidate.expression,
                canonical_form: candidate.canonical_form,
                score: candidate.score,
                status: candidate.verification_status,
                holding_conditions: candidate.holding_conditions,
                formalizable_lean: Some(lean),
                depends_on: vec![previous.clone()],
                role: "inductive_step".to_owned(),
                metadata: candidate.metadata,
            });
            previous = id;
        }
    } else if is_invariant_goal && target.contains('=') {
        // 3. Invariant decomposition (Module C).
        let invariant_result = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Algebraic,
            expression: Some(target.clone()),
            ..Default::default()
        });
        let (variables, invariant_candidates) = match invariant_result {
            Ok(result) => {
                let variables = result
                    .metadata
                    .get("variables")
                    .and_then(Value::as_array)
                    .map(|entries| {
                        entries
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    })
                    .filter(|variables: &Vec<String>| !variables.is_empty())
                    .unwrap_or_else(|| vec!["x".to_owned(), "y".to_owned()]);
                (variables, result.candidates)
            }
            Err(_) => (vec!["x".to_owned(), "y".to_owned()], Vec::new()),
        };

        let base_id = make_lemma_id("invariant_base", &target, raw_lemmas.len());
        raw_lemmas.push(LemmaDraft {
            id: base_id.clone(),
            title: "Invariant Base-State Verification".to_owned(),
            domain: domain.clone(),
            expression: format!("Initial state satisfies: {target}"),
            canonical_form: target.clone(),
            score: 0.88,
            status: VerificationStatus::Candidate,
            holding_conditions: if assumptions.is_empty() {
                vec!["step = 0".to_owned()]
            } else {
                assumptions.clone()
            },
            formalizable_lean: Some(lean_skeleton(
                "inv_base",
                &variables,
                &target,
                &domain,
                &assumptions,
            )),
            depends_on: prior_ids.clone(),
            role: "base_case".to_owned(),
            metadata: JsonMap::new(),
        });

        let preservation_id = make_lemma_id("invariant_preservation", &target, raw_lemmas.len());
        raw_lemmas.push(LemmaDraft {
            id: preservation_id.clone(),
            title: "Single-Step Preservation Lemma I(next) - I(curr) = 0".to_owned(),
            domain: domain.clone(),
            expression: format!("Step preservation of ({target})"),
            canonical_form: format!("delta({target}) = 0"),
            score: 0.91,
            status: VerificationStatus::Candidate,
            holding_conditions: if assumptions.is_empty() {
                vec!["step >= 0".to_owned()]
            } else {
                assumptions.clone()
            },
            formalizable_lean: Some(lean_skeleton(
                "inv_step",
                &variables,
                &target,
                &domain,
                &assumptions,
            )),
            depends_on: vec![base_id],
            role: "preservation_step".to_owned(),
            metadata: JsonMap::new(),
        });
        for candidate in invariant_candidates.into_iter().take(2) {
            let id = make_lemma_id(&candidate.title, &candidate.expression, raw_lemmas.len());
            raw_lemmas.push(LemmaDraft {
                id,
                title: candidate.title,
                domain: domain.clone(),
                expression: candidate.expression,
                canonical_form: candidate.canonical_form,
                score: candidate.score,
                status: candidate.verification_status,
                holding_conditions: candidate.holding_conditions,
                formalizable_lean: Some(candidate.formalizable_lean.unwrap_or_else(|| {
                    lean_skeleton("inv_prop", &variables, &target, &domain, &[])
                })),
                depends_on: vec![preservation_id.clone()],
                role: "auxiliary_symmetry".to_owned(),
                metadata: candidate.metadata,
            });
        }
    } else {
        // 4. Algebraic / equation / implication decomposition (Modules A, B, F).
        let attack_domain = candidate_domain_from_name(&domain);
        let attack = attack_conjecture(&AttackInput {
            conjecture: target.clone(),
            domain: search_domain(attack_domain),
            variables: Vec::new(),
            assumptions: assumptions.clone(),
            bounds: SearchBounds {
                bound: 8,
                trials: 60,
                seed: seed_u64(context.seed),
            },
        });
        evidence.extend(attack.evidence.iter().take(2).cloned());
        if attack.refuted {
            overall_status = VerificationStatus::Refuted;
            let witness = attack.minimal_counterexample.as_ref().map_or_else(
                || "witness".to_owned(),
                |witness| format!("{:?}", witness.assignment_map()),
            );
            explanations.push(format!(
                "Boundary/counterexample check (Module F) REFUTED '{target}' at {witness}."
            ));
        }

        if !has_implication {
            let prepared = mathmind_engines::structure::rewrite_combinatorics_notation(&target)
                .unwrap_or_else(|_| target.clone());
            let (lhs_text, rhs_text) =
                mathmind_core::expr::split_equation(&prepared).map_err(OrchestratorError::from)?;
            let lhs_expr = mathmind_core::parse_expression(&lhs_text)?;
            let rhs_expr = match &rhs_text {
                Some(text) => Some(mathmind_core::parse_expression(text)?),
                None => None,
            };
            let difference = match &rhs_expr {
                Some(rhs) => Expr::binary(BinaryOp::Sub, lhs_expr.clone(), rhs.clone()),
                None => lhs_expr.clone(),
            };
            let variables = expression_variables(&difference);
            if let Ok(structure) = parse_and_analyze(&AnalyzeStructureInput {
                expression: Some(target.clone()),
                ..Default::default()
            }) {
                explanations.push(format!(
                    "Module A extracted {} subexpression DAG node(s) across {} variable(s).",
                    structure.dependency_dag.nodes.len(),
                    variables.len()
                ));
            }

            let boundary_status = if attack.refuted {
                VerificationStatus::Refuted
            } else {
                VerificationStatus::Candidate
            };
            let boundary_expression = if variables.is_empty() {
                format!("Ground evaluation of {target}")
            } else {
                format!(
                    "Boundary specialization ({}) of {target}",
                    variables
                        .iter()
                        .take(3)
                        .map(|variable| format!("{variable} in {{0, 1}}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            let boundary_canonical = if variables.is_empty() {
                target.clone()
            } else {
                evaluate_at(&difference, &variables, 0)
                    .map_or_else(|| "undefined".to_owned(), |value| value.to_string())
            };
            let boundary_id =
                make_lemma_id("boundary_cases", &boundary_expression, raw_lemmas.len());
            raw_lemmas.push(LemmaDraft {
                id: boundary_id.clone(),
                title: "Boundary Case Specialization (0, 1)".to_owned(),
                domain: domain.clone(),
                expression: boundary_expression,
                canonical_form: boundary_canonical,
                score: if boundary_status == VerificationStatus::Candidate {
                    0.9
                } else {
                    0.1
                },
                status: boundary_status,
                holding_conditions: if assumptions.is_empty() {
                    vec!["Boundary values 0, 1".to_owned()]
                } else {
                    assumptions.clone()
                },
                formalizable_lean: Some(lean_skeleton(
                    "boundary_check",
                    &variables,
                    &target,
                    &domain,
                    &assumptions,
                )),
                depends_on: prior_ids.clone(),
                role: "boundary_case".to_owned(),
                metadata: lemma_metadata(vec![(
                    "counterexample",
                    attack
                        .minimal_counterexample
                        .as_ref()
                        .map_or(Value::Null, |witness| json!(witness.assignment_map())),
                )]),
            });

            let mut previous = boundary_id;
            if let Some(rhs) = &rhs_expr {
                if let Ok(lhs_representations) =
                    discover_representations(&SearchRepresentationsInput {
                        expression: Some(lhs_expr.to_string()),
                        domain: "expression".to_owned(),
                        max_depth: 2,
                        ..Default::default()
                    })
                {
                    for candidate in lhs_representations.candidates {
                        let Some(form_name) = representation_form_name(&candidate) else {
                            continue;
                        };
                        if !matches!(
                            form_name.as_str(),
                            "expanded"
                                | "factored"
                                | "symmetric_elementary_basis"
                                | "variable_change_sum_product"
                        ) {
                            continue;
                        }
                        let step_statement = format!("{lhs_expr} = {}", candidate.expression);
                        let id = make_lemma_id(
                            &format!("lhs_{form_name}"),
                            &step_statement,
                            raw_lemmas.len(),
                        );
                        raw_lemmas.push(LemmaDraft {
                            id: id.clone(),
                            title: format!("LHS Reformulation ({form_name})"),
                            domain: domain.clone(),
                            expression: step_statement,
                            canonical_form: candidate.canonical_form,
                            score: candidate.score,
                            status: VerificationStatus::Candidate,
                            holding_conditions: if candidate.holding_conditions.is_empty() {
                                assumptions.clone()
                            } else {
                                candidate.holding_conditions
                            },
                            formalizable_lean: Some(lean_skeleton(
                                &format!("lhs_{form_name}"),
                                &variables,
                                &target,
                                &domain,
                                &assumptions,
                            )),
                            depends_on: vec![previous.clone()],
                            role: "algebraic_rewrite".to_owned(),
                            metadata: lemma_metadata(vec![
                                ("form_name", json!(form_name)),
                                ("side", json!("lhs")),
                            ]),
                        });
                        previous = id;
                        if raw_lemmas.len() >= max_lemmas.saturating_sub(1) {
                            break;
                        }
                    }
                }
                if raw_lemmas.len() < max_lemmas {
                    let (diff_status, exact_difference, equivalence_evidence) =
                        exact_equivalence_status(&lhs_expr, rhs);
                    let simplified = exact_difference
                        .unwrap_or_else(|| difference.expand().simplify().to_string());
                    let diff_statement = format!("({lhs_expr}) - ({rhs}) = {simplified}");
                    if diff_status == VerificationStatus::Refuted {
                        overall_status = VerificationStatus::Refuted;
                    }
                    if let Some(equivalence) = equivalence_evidence {
                        evidence.push(equivalence);
                    }
                    let score = match diff_status {
                        VerificationStatus::Candidate => 0.96,
                        VerificationStatus::Refuted => 0.15,
                        _ => 0.40,
                    };
                    let id =
                        make_lemma_id("residual_difference", &diff_statement, raw_lemmas.len());
                    raw_lemmas.push(LemmaDraft {
                        id: id.clone(),
                        title: "Residual Difference Reduction (LHS - RHS)".to_owned(),
                        domain: domain.clone(),
                        expression: diff_statement,
                        canonical_form: simplified.clone(),
                        score,
                        status: diff_status,
                        holding_conditions: assumptions.clone(),
                        formalizable_lean: Some(lean_skeleton(
                            "residual_zero",
                            &variables,
                            &target,
                            &domain,
                            &assumptions,
                        )),
                        depends_on: vec![previous.clone()],
                        role: "residual_reduction".to_owned(),
                        metadata: lemma_metadata(vec![(
                            "simplified_difference",
                            Value::String(simplified),
                        )]),
                    });
                    previous = id;
                }

                if raw_lemmas.len() < max_lemmas {
                    let id = make_lemma_id("target_assembly", &target, raw_lemmas.len());
                    raw_lemmas.push(LemmaDraft {
                        id,
                        title: "Target Goal Assembly".to_owned(),
                        domain: domain.clone(),
                        expression: target.clone(),
                        canonical_form: difference.expand().to_string(),
                        score: if overall_status == VerificationStatus::Candidate {
                            0.95
                        } else {
                            0.1
                        },
                        status: overall_status,
                        holding_conditions: assumptions.clone(),
                        formalizable_lean: Some(lean_skeleton(
                            "target_theorem",
                            &variables,
                            &target,
                            &domain,
                            &assumptions,
                        )),
                        depends_on: vec![previous],
                        role: "target_conclusion".to_owned(),
                        metadata: JsonMap::new(),
                    });
                }
            }
        } else {
            // Implication / inequality decomposition.
            let excluded = ["if", "then", "and", "or", "prime", "even", "odd"];
            let mut variables: Vec<String> = identifier_tokens(&target)
                .into_iter()
                .filter(|token| !excluded.contains(&token.as_str()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .take(6)
                .collect();
            variables.sort();

            let premise_id = make_lemma_id("premise_normalization", &target, raw_lemmas.len());
            raw_lemmas.push(LemmaDraft {
                id: premise_id.clone(),
                title: "Premise & Hypothesis Normalization".to_owned(),
                domain: domain.clone(),
                expression: if assumptions.is_empty() {
                    format!("Hypotheses of ({target})")
                } else {
                    assumptions.join(" and ")
                },
                canonical_form: "normalized_premises".to_owned(),
                score: 0.85,
                status: VerificationStatus::Candidate,
                holding_conditions: assumptions.clone(),
                formalizable_lean: Some(lean_skeleton(
                    "premise_norm",
                    &variables,
                    &target,
                    &domain,
                    &assumptions,
                )),
                depends_on: prior_ids.clone(),
                role: "premise_setup".to_owned(),
                metadata: JsonMap::new(),
            });

            let boundary_id = make_lemma_id("boundary_probe", &target, raw_lemmas.len());
            raw_lemmas.push(LemmaDraft {
                id: boundary_id.clone(),
                title: "Boundary & Critical-Point Lemma".to_owned(),
                domain: domain.clone(),
                expression: format!("Boundary verification of '{target}'"),
                canonical_form: target.clone(),
                score: if overall_status == VerificationStatus::Refuted {
                    0.1
                } else {
                    0.86
                },
                status: if overall_status == VerificationStatus::Refuted {
                    VerificationStatus::Refuted
                } else {
                    VerificationStatus::Candidate
                },
                holding_conditions: assumptions.clone(),
                formalizable_lean: Some(lean_skeleton(
                    "boundary_probe",
                    &variables,
                    &target,
                    &domain,
                    &assumptions,
                )),
                depends_on: vec![premise_id],
                role: "boundary_case".to_owned(),
                metadata: lemma_metadata(vec![
                    ("refuted", json!(attack.refuted)),
                    (
                        "counterexample",
                        attack
                            .minimal_counterexample
                            .as_ref()
                            .map_or(Value::Null, |witness| json!(witness.assignment_map())),
                    ),
                ]),
            });

            if let Some(restriction) = attack.suggested_restrictions.first() {
                if raw_lemmas.len() < max_lemmas {
                    let id = make_lemma_id(
                        "suggested_restriction",
                        &restriction.restricted_conjecture,
                        raw_lemmas.len(),
                    );
                    raw_lemmas.push(LemmaDraft {
                        id,
                        title: format!("Restricted Domain Lemma ({})", restriction.condition),
                        domain: domain.clone(),
                        expression: restriction.restricted_conjecture.clone(),
                        canonical_form: restriction.restricted_conjecture.clone(),
                        score: 0.82,
                        status: VerificationStatus::Candidate,
                        holding_conditions: vec![restriction.condition.clone()],
                        formalizable_lean: Some(lean_skeleton(
                            "restricted_goal",
                            &variables,
                            &restriction.restricted_conjecture,
                            &domain,
                            std::slice::from_ref(&restriction.condition),
                        )),
                        depends_on: vec![boundary_id],
                        role: "domain_refinement".to_owned(),
                        metadata: lemma_metadata(vec![
                            ("condition", json!(restriction.condition)),
                            (
                                "eliminated_counterexamples",
                                json!(restriction.eliminated_counterexamples),
                            ),
                        ]),
                    });
                }
            }
        }
    }

    // Trim to max_lemmas preserving the topological prefix.
    let ordered = topological_sort_lemmas(raw_lemmas);
    let ordered: Vec<LemmaDraft> = ordered.into_iter().take(max_lemmas).collect();
    let kept_ids: BTreeSet<String> = ordered.iter().map(|lemma| lemma.id.clone()).collect();

    let candidates: Vec<CandidateResult> = ordered
        .into_iter()
        .enumerate()
        .map(|(index, lemma)| CandidateResult {
            id: lemma.id,
            title: lemma.title,
            domain: lemma.domain,
            expression: lemma.expression,
            canonical_form: lemma.canonical_form,
            score: lemma.score,
            verification_status: lemma.status,
            holding_conditions: lemma.holding_conditions,
            formalizable_lean: lemma.formalizable_lean,
            metadata: {
                let mut metadata = lemma.metadata;
                metadata.insert("topo_order".to_owned(), json!(index));
                metadata.insert(
                    "depends_on".to_owned(),
                    json!(
                        lemma
                            .depends_on
                            .into_iter()
                            .filter(|dependency| kept_ids.contains(dependency))
                            .collect::<Vec<_>>()
                    ),
                );
                metadata.insert("role".to_owned(), json!(lemma.role));
                metadata
            },
        })
        .collect();

    evidence.push(EvidenceItem {
        kind: "structural_lemma_decomposition".to_owned(),
        description: format!(
            "Decomposed target statement into {} topologically ordered sub-lemma(s).",
            candidates.len()
        ),
        symbolic_check: Some(overall_status == VerificationStatus::Candidate),
        numerical_trials: None,
        counterexample: None,
        data: lemma_metadata(vec![
            ("lemma_count", json!(candidates.len())),
            (
                "topological_ids",
                json!(
                    candidates
                        .iter()
                        .map(|candidate| candidate.id.clone())
                        .collect::<Vec<_>>()
                ),
            ),
        ]),
    });
    explanations.push(format!(
        "Produced {} topologically ordered sub-lemmas for '{}'.",
        candidates.len(),
        truncate(&target, 80)
    ));

    let next_ops = if overall_status == VerificationStatus::Refuted {
        vec![SuggestedOperation {
            operator_name: "experiment".to_owned(),
            reason: "Explore counterexample structure and empirical holding domain".to_owned(),
            suggested_parameters: json_map(vec![
                ("expression", Value::String(target.clone())),
                (
                    "experiment_type",
                    Value::String("symbolic_sweep".to_owned()),
                ),
            ]),
        }]
    } else {
        vec![SuggestedOperation {
            operator_name: "attack_conjecture".to_owned(),
            reason:
                "Stress-test generated sub-lemmas against boundary and randomized counterexamples"
                    .to_owned(),
            suggested_parameters: json_map(vec![("conjecture", Value::String(target.clone()))]),
        }]
    };

    let mut draft = OutputDraft::new(
        OperatorKind::GenerateIntermediateLemmas,
        &input_value,
        format!("lemma decomposition ({domain}): {}", truncate(&target, 120)),
    );
    draft.status = overall_status;
    draft.candidates = candidates;
    draft.explanations = explanations;
    draft.evidence = evidence;
    draft.limitations = limitations;
    draft.next_ops = next_ops;
    draft.iterations = draft.candidates.len() as u64;
    draft.parameters = json_map(vec![
        ("domain", json!(domain)),
        ("max_lemmas", json!(max_lemmas)),
    ]);
    draft.output_data = json!({
        "lemma_count": draft.candidates.len(),
        "topological_ids": draft.candidates.iter().map(|candidate| candidate.id.clone()).collect::<Vec<_>>(),
    });
    Ok(draft.finish(started, context.seed))
}

// ---------------------------------------------------------------------------
// Operator 11: rank_reasoning_paths
// ---------------------------------------------------------------------------

/// Producer -> consumer synergy weights in `[0.0, 0.35]`.
pub const PRODUCER_CONSUMER_SYNERGY: [((&str, &str), f64); 27] = [
    (("analyze_structure", "search_representations"), 0.28),
    (("analyze_structure", "attack_conjecture"), 0.26),
    (("analyze_structure", "find_recursive_structure"), 0.28),
    (("analyze_structure", "discover_invariants"), 0.25),
    (("analyze_structure", "abstract_problem"), 0.24),
    (("analyze_structure", "generate_intermediate_lemmas"), 0.22),
    (("search_representations", "discover_invariants"), 0.26),
    (("search_representations", "attack_conjecture"), 0.24),
    (
        ("search_representations", "generate_intermediate_lemmas"),
        0.27,
    ),
    (("discover_invariants", "attack_conjecture"), 0.30),
    (
        ("discover_invariants", "generate_intermediate_lemmas"),
        0.28,
    ),
    (("discover_invariants", "experiment"), 0.20),
    (("find_recursive_structure", "search_representations"), 0.26),
    (("find_recursive_structure", "attack_conjecture"), 0.24),
    (("find_recursive_structure", "experiment"), 0.22),
    (("abstract_problem", "attack_conjecture"), 0.25),
    (("abstract_problem", "refine_abstraction"), 0.30),
    (("abstract_problem", "transfer_analogy"), 0.24),
    (("attack_conjecture", "refine_abstraction"), 0.32),
    (("attack_conjecture", "experiment"), 0.24),
    (("attack_conjecture", "generate_intermediate_lemmas"), 0.26),
    (("transfer_analogy", "discover_invariants"), 0.25),
    (("transfer_analogy", "attack_conjecture"), 0.26),
    (("experiment", "discover_invariants"), 0.24),
    (("experiment", "attack_conjecture"), 0.25),
    (("experiment", "generate_intermediate_lemmas"), 0.22),
    (("generate_intermediate_lemmas", "attack_conjecture"), 0.28),
];

/// Synergy of a consecutive pair (small positive default for distinct
/// operators, a penalty for repeats).
pub fn producer_consumer_synergy(producer: &str, consumer: &str) -> f64 {
    if producer == consumer {
        return -0.15;
    }
    PRODUCER_CONSUMER_SYNERGY
        .iter()
        .find(|((source, target), _)| *source == producer && *target == consumer)
        .map_or(0.05, |(_, value)| *value)
}

fn objective_name(objective: RankingObjective) -> &'static str {
    match objective {
        RankingObjective::Accuracy => "accuracy",
        RankingObjective::VerificationYield => "verification_yield",
        RankingObjective::LowCost => "low_cost",
        RankingObjective::Balanced => "balanced",
    }
}

const POLYNOMIAL_PATHS: &[&[&str]] = &[
    &[
        "analyze_structure",
        "search_representations",
        "generate_intermediate_lemmas",
    ],
    &[
        "analyze_structure",
        "attack_conjecture",
        "generate_intermediate_lemmas",
    ],
    &["search_representations", "generate_intermediate_lemmas"],
    &[
        "analyze_structure",
        "abstract_problem",
        "refine_abstraction",
    ],
    &["analyze_structure", "experiment"],
];

const RECURRENCE_PATHS: &[&[&str]] = &[
    &[
        "analyze_structure",
        "find_recursive_structure",
        "search_representations",
    ],
    &["find_recursive_structure", "attack_conjecture"],
    &[
        "find_recursive_structure",
        "discover_invariants",
        "generate_intermediate_lemmas",
    ],
    &[
        "analyze_structure",
        "experiment",
        "find_recursive_structure",
    ],
    &["find_recursive_structure"],
];

const DYNAMICAL_PATHS: &[&[&str]] = &[
    &[
        "discover_invariants",
        "attack_conjecture",
        "generate_intermediate_lemmas",
    ],
    &["discover_invariants", "generate_intermediate_lemmas"],
    &["analyze_structure", "discover_invariants", "experiment"],
    &["discover_invariants", "attack_conjecture"],
    &["discover_invariants"],
];

const GRAPH_PATHS: &[&[&str]] = &[
    &[
        "analyze_structure",
        "discover_invariants",
        "attack_conjecture",
    ],
    &[
        "analyze_structure",
        "search_representations",
        "discover_invariants",
    ],
    &[
        "analyze_structure",
        "abstract_problem",
        "refine_abstraction",
    ],
    &["analyze_structure", "find_recursive_structure"],
    &["discover_invariants", "transfer_analogy"],
];

const CONJECTURE_PATHS: &[&[&str]] = &[
    &[
        "analyze_structure",
        "attack_conjecture",
        "generate_intermediate_lemmas",
    ],
    &["attack_conjecture", "refine_abstraction"],
    &[
        "attack_conjecture",
        "experiment",
        "generate_intermediate_lemmas",
    ],
    &["generate_intermediate_lemmas", "attack_conjecture"],
    &["attack_conjecture"],
];

const CROSS_DOMAIN_PATHS: &[&[&str]] = &[
    &[
        "transfer_analogy",
        "discover_invariants",
        "attack_conjecture",
    ],
    &["transfer_analogy", "attack_conjecture"],
    &["abstract_problem", "transfer_analogy"],
    &["analyze_structure", "transfer_analogy"],
    &["transfer_analogy"],
];

const GENERAL_PATHS: &[&[&str]] = &[
    &[
        "analyze_structure",
        "search_representations",
        "attack_conjecture",
    ],
    &["analyze_structure", "experiment", "discover_invariants"],
    &["analyze_structure", "generate_intermediate_lemmas"],
    &["analyze_structure", "attack_conjecture"],
    &["analyze_structure"],
];

/// Default candidate reasoning paths for a problem class.
pub fn default_paths(problem_class: ProblemClass) -> &'static [&'static [&'static str]] {
    match problem_class {
        ProblemClass::PolynomialAlgebra => POLYNOMIAL_PATHS,
        ProblemClass::RecurrenceSequence => RECURRENCE_PATHS,
        ProblemClass::DynamicalInvariant => DYNAMICAL_PATHS,
        ProblemClass::GraphMatrix => GRAPH_PATHS,
        ProblemClass::ConjectureVerification => CONJECTURE_PATHS,
        ProblemClass::CrossDomain => CROSS_DOMAIN_PATHS,
        ProblemClass::General => GENERAL_PATHS,
    }
}

fn module_a_features(problem: &JsonMap) -> JsonMap {
    let expression = crate::classifier::primary_expression(problem);
    let domain = problem
        .get("domain")
        .and_then(Value::as_str)
        .unwrap_or("auto")
        .to_owned();
    let payload_keys = [
        "matrix",
        "edges",
        "adjacency",
        "adjacency_matrix",
        "sequence",
        "coefficients",
        "elements",
        "pairs",
    ];
    let payload: JsonMap = payload_keys
        .iter()
        .filter_map(|key| {
            problem
                .get(*key)
                .map(|value| ((*key).to_owned(), value.clone()))
        })
        .collect();
    if expression.is_none() && payload.is_empty() {
        return JsonMap::new();
    }
    match parse_and_analyze(&AnalyzeStructureInput {
        expression,
        domain: analyze_domain(&domain),
        payload,
        compare_with: None,
    }) {
        Ok(result) => json_map(vec![
            ("resolved_domain", json!(result.domain)),
            ("variable_count", json!(result.variables.len())),
            (
                "symmetry_count",
                json!(result.symmetry_group_generators.len()),
            ),
            ("operation_histogram", json!(result.operation_histogram)),
            (
                "structural_fingerprint",
                json!(result.structural_fingerprint),
            ),
        ]),
        Err(_) => JsonMap::new(),
    }
}

fn score_single_path(
    path: &[String],
    problem_class: ProblemClass,
    objective: RankingObjective,
    module_a: &JsonMap,
    learning_stats: &LearningStatsMap,
) -> (f64, Vec<mathmind_core::schemas::ScoreFactor>) {
    use mathmind_core::schemas::ScoreFactor;

    let (weight_compat, weight_empirical, weight_synergy, weight_cost) = match objective {
        RankingObjective::Accuracy => (1.15, 1.0, 0.9, 0.20),
        RankingObjective::VerificationYield => (1.0, 1.1, 1.0, 0.25),
        RankingObjective::LowCost => (0.85, 0.8, 0.6, 0.85),
        RankingObjective::Balanced => (1.0, 1.0, 0.85, 0.40),
    };

    // 1. Domain compatibility, with a symmetry bonus for structure-aware
    // operators.
    let compatibility_values: Vec<f64> = path
        .iter()
        .map(|operator| compatibility(problem_class, operator))
        .collect();
    let mut domain_compatibility =
        compatibility_values.iter().sum::<f64>() / compatibility_values.len().max(1) as f64;
    let symmetry_count = module_a
        .get("symmetry_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if symmetry_count > 0
        && path.iter().any(|operator| {
            operator == "search_representations" || operator == "discover_invariants"
        })
    {
        domain_compatibility = (domain_compatibility + 0.05).min(1.0);
    }

    // 2. Empirical score from real recorded runs only.
    let mut empirical_terms: Vec<f64> = Vec::new();
    for operator in path {
        match learning_stats.operator(operator) {
            Some(stats) if stats.trials > 0 => {
                let trials = stats.trials as f64;
                let verified_rate = stats.verified_yields as f64 / trials;
                let ucb = if learning_stats.total_runs > 0 {
                    0.25 * ((learning_stats.total_runs as f64 + 1.0).ln() / (trials + 1.0)).sqrt()
                } else {
                    0.0
                };
                let verification_bonus = if objective == RankingObjective::VerificationYield {
                    0.3 * verified_rate
                } else {
                    0.0
                };
                empirical_terms.push(stats.success_rate + verification_bonus + ucb);
            }
            _ => empirical_terms.push(0.0),
        }
    }
    let empirical_score = empirical_terms.iter().sum::<f64>() / empirical_terms.len().max(1) as f64;

    // 3. Producer-consumer synergy across consecutive steps.
    let mut synergy_sum = 0.0;
    let mut synergy_pairs: Vec<String> = Vec::new();
    for window in path.windows(2) {
        let pair = (window[0].as_str(), window[1].as_str());
        let synergy = producer_consumer_synergy(pair.0, pair.1);
        synergy_sum += synergy;
        synergy_pairs.push(format!("{}->{}:{synergy:+.2}", pair.0, pair.1));
    }
    if objective == RankingObjective::VerificationYield {
        if let Some(last) = path.last() {
            if last == "generate_intermediate_lemmas" || last == "attack_conjecture" {
                synergy_sum += 0.12;
            }
        }
    }

    // 4. Normalized cost penalty.
    let step_costs: Vec<f64> = path
        .iter()
        .map(|operator| {
            let base = OperatorKind::from_name(operator)
                .map(OperatorKind::base_cost)
                .unwrap_or(0.25);
            match learning_stats.operator(operator) {
                Some(stats) if stats.trials > 0 => {
                    0.5 * base + 0.5 * (stats.avg_duration_ms / 5000.0).min(1.0)
                }
                _ => base,
            }
        })
        .collect();
    let normalized_cost = step_costs.iter().sum::<f64>() / 3.0;

    let unique: BTreeSet<&String> = path.iter().collect();
    let duplicate_penalty = 0.15 * (path.len() - unique.len()) as f64;

    let total = (weight_compat * domain_compatibility
        + weight_empirical * empirical_score
        + weight_synergy * synergy_sum
        - weight_cost * normalized_cost
        - duplicate_penalty)
        * 1_000_000.0;
    let total = total.round() / 1_000_000.0;

    let mut breakdown = vec![
        ScoreFactor {
            factor: "domain_compatibility".to_owned(),
            value: (domain_compatibility * 1_000_000.0).round() / 1_000_000.0,
            weight: weight_compat,
            explanation: format!(
                "Mean structural compatibility of {path:?} for '{}'.",
                problem_class.as_str()
            ),
        },
        ScoreFactor {
            factor: "empirical_path_score".to_owned(),
            value: (empirical_score * 1_000_000.0).round() / 1_000_000.0,
            weight: weight_empirical,
            explanation: if learning_stats.total_runs > 0 {
                format!(
                    "Mean LearningLayer empirical score across {} recorded class run(s).",
                    learning_stats.total_runs
                )
            } else {
                "No recorded class executions yet (neutral 0.0 empirical score).".to_owned()
            },
        },
        ScoreFactor {
            factor: "producer_consumer_synergy".to_owned(),
            value: (synergy_sum * 1_000_000.0).round() / 1_000_000.0,
            weight: weight_synergy,
            explanation: if synergy_pairs.is_empty() {
                "Single-step path (no sequential handoff).".to_owned()
            } else {
                format!("Sequential handoff synergy: {}", synergy_pairs.join(", "))
            },
        },
        ScoreFactor {
            factor: "normalized_cost_penalty".to_owned(),
            value: ((-normalized_cost) * 1_000_000.0).round() / 1_000_000.0,
            weight: weight_cost,
            explanation: format!(
                "Normalized cost across {} step(s) under '{}' objective.",
                path.len(),
                objective_name(objective)
            ),
        },
    ];
    if duplicate_penalty > 0.0 {
        breakdown.push(ScoreFactor {
            factor: "redundancy_penalty".to_owned(),
            value: ((-duplicate_penalty) * 1_000_000.0).round() / 1_000_000.0,
            weight: 1.0,
            explanation: "Penalty for repeating identical operators consecutively.".to_owned(),
        });
    }
    (total, breakdown)
}

fn run_rank_reasoning_paths(
    input: &RankReasoningPathsInput,
    started: Instant,
    context: &OperatorContext,
) -> Result<OperatorOutput> {
    let input_value = json!(input);
    let classification = classify_problem(&input.problem, None);
    let problem_class = classification.problem_class;
    let module_a = module_a_features(&input.problem);

    let paths_to_evaluate: Vec<Vec<String>> = match &input.candidate_paths {
        Some(paths) => {
            if paths.is_empty() {
                return Err(MathMindError::unsupported_notation(
                    "candidate_paths cannot be an empty list when provided",
                )
                .into());
            }
            let mut validated = Vec::with_capacity(paths.len());
            for path in paths {
                if path.is_empty() || path.len() > 3 {
                    return Err(MathMindError::unsupported_notation(format!(
                        "Each reasoning path must contain 1 to 3 operators, got {}",
                        path.len()
                    ))
                    .into());
                }
                for operator in path {
                    OperatorKind::from_name(operator)?;
                }
                validated.push(path.clone());
            }
            validated
        }
        None => default_paths(problem_class)
            .iter()
            .map(|path| path.iter().map(|operator| (*operator).to_owned()).collect())
            .collect(),
    };

    let learning_stats = context
        .learning_stats
        .clone()
        .unwrap_or_else(|| LearningStatsMap::empty(problem_class));

    let mut scored: Vec<(f64, Vec<String>, Vec<mathmind_core::schemas::ScoreFactor>)> =
        paths_to_evaluate
            .into_iter()
            .map(|path| {
                let (score, breakdown) = score_single_path(
                    &path,
                    problem_class,
                    input.objective,
                    &module_a,
                    &learning_stats,
                );
                (score, path, breakdown)
            })
            .collect();
    scored.sort_by(|left, right| {
        right
            .0
            .total_cmp(&left.0)
            .then_with(|| left.1.len().cmp(&right.1.len()))
            .then_with(|| left.1.cmp(&right.1))
    });

    let max_paths = usize::from(input.max_paths).max(1);
    let top_items: Vec<_> = scored.iter().take(max_paths).collect();
    let candidates: Vec<CandidateResult> = top_items
        .iter()
        .enumerate()
        .map(
            |(index, (score, path, breakdown))| -> std::result::Result<_, serde_json::Error> {
                let path_string = path.join(" -> ");
                let digest = sha256_hex(&format!(
                    "{}::{}::{}",
                    problem_class.as_str(),
                    objective_name(input.objective),
                    path_string
                ));
                Ok(CandidateResult {
                    id: format!("path_{}_{}", index + 1, &digest[..12]),
                    title: format!("Rank #{}: {}", index + 1, path_string),
                    domain: problem_class.as_str().to_owned(),
                    expression: path_string.clone(),
                    canonical_form: path_string,
                    score: *score,
                    verification_status: VerificationStatus::Candidate,
                    holding_conditions: vec![
                        format!("problem_class={}", problem_class.as_str()),
                        format!("objective={}", objective_name(input.objective)),
                    ],
                    formalizable_lean: None,
                    metadata: json_map(vec![
                        ("rank", json!(index + 1)),
                        ("path", json!(path)),
                        ("step_count", json!(path.len())),
                        ("problem_class", json!(problem_class.as_str())),
                        ("objective", json!(objective_name(input.objective))),
                        ("score_breakdown", serde_json::to_value(breakdown)?),
                    ]),
                })
            },
        )
        .collect::<std::result::Result<Vec<_>, serde_json::Error>>()?;

    let top_path = top_items
        .first()
        .map(|(_, path, _)| path.clone())
        .unwrap_or_default();
    let explanations = vec![
        format!(
            "Classified problem into '{}' ({}).",
            problem_class.as_str(),
            classification.rationale
        ),
        format!(
            "Evaluated {} candidate 1-3 step path(s) under objective '{}'; top path is {} (score={:.4}).",
            scored.len(),
            objective_name(input.objective),
            if top_path.is_empty() {
                "none".to_owned()
            } else {
                top_path.join(" -> ")
            },
            top_items.first().map_or(0.0, |(score, _, _)| *score)
        ),
    ];

    let evidence = vec![EvidenceItem {
        kind: "reasoning_path_ranking".to_owned(),
        description: format!(
            "Scored {} paths deterministically with LearningLayer stats (total_runs={}).",
            scored.len(),
            learning_stats.total_runs
        ),
        symbolic_check: Some(true),
        numerical_trials: None,
        counterexample: None,
        data: json_map(vec![
            ("problem_class", json!(problem_class.as_str())),
            (
                "module_a_features",
                Value::Object(module_a.into_iter().collect()),
            ),
            ("top_path", json!(top_path)),
            ("total_learning_runs", json!(learning_stats.total_runs)),
        ]),
    }];

    let next_ops = top_path
        .first()
        .map(|first| {
            vec![SuggestedOperation {
                operator_name: first.clone(),
                reason: format!(
                    "Execute first step of top-ranked reasoning path ({})",
                    top_path.join(" -> ")
                ),
                suggested_parameters: JsonMap::new(),
            }]
        })
        .unwrap_or_default();

    let mut draft = OutputDraft::new(
        OperatorKind::RankReasoningPaths,
        &input_value,
        format!(
            "path ranking ({}, objective={})",
            problem_class.as_str(),
            objective_name(input.objective)
        ),
    );
    draft.status = VerificationStatus::Candidate;
    draft.candidates = candidates;
    draft.explanations = explanations;
    draft.evidence = evidence;
    draft.limitations = vec![
        "Path ranking scores heuristic compatibility, empirical telemetry, and cost; it does not verify mathematical truth until operators execute."
            .to_owned(),
    ];
    draft.next_ops = next_ops;
    draft.iterations = scored.len() as u64;
    draft.parameters = json_map(vec![
        ("problem_class", json!(problem_class.as_str())),
        ("objective", json!(objective_name(input.objective))),
        ("max_paths", json!(max_paths)),
    ]);
    draft.output_data = json!({
        "top_path": top_path,
        "ranked_count": draft.candidates.len(),
        "problem_class": problem_class.as_str(),
    });
    Ok(draft.finish(started, context.seed))
}

#[cfg(test)]
mod tests {
    use mathmind_core::schemas::{
        AbstractProblemInput, AnalyzeStructureInput, AttackConjectureInput, ConjectureDomain,
        DiscoverInvariantsInput, ExperimentInput, ExperimentType, FindRecursiveStructureInput,
        GenerateIntermediateLemmasInput, InvariantSystemType, ParameterValues,
        RankReasoningPathsInput, RefineAbstractionInput, ScalarValue, SearchRepresentationsInput,
        TransferAnalogyInput,
    };
    use serde_json::json;

    use super::*;
    use crate::learning::OperatorStats;

    fn context() -> OperatorContext {
        OperatorContext::new()
    }

    fn run(call: OperatorCall) -> OperatorOutput {
        execute_operator(&call, &context())
            .expect("operator should succeed")
            .into_output()
    }

    fn problem_map(value: Value) -> JsonMap {
        serde_json::from_value(value).expect("object literal")
    }

    fn rational(numerator: i64, denominator: i64) -> BigRational {
        BigRational::new(BigInt::from(numerator), BigInt::from(denominator))
    }

    #[test]
    fn operator_registry_matches_core_contract() {
        assert_eq!(OPERATOR_NAMES, mathmind_core::schemas::OPERATOR_NAMES);
        assert_eq!(OperatorKind::ALL.len(), 11);
        for (index, name) in OPERATOR_NAMES.iter().enumerate() {
            assert_eq!(OperatorKind::ALL[index].as_str(), *name);
            assert_eq!(
                OperatorKind::from_name(name).unwrap(),
                OperatorKind::ALL[index]
            );
            assert_eq!(OperatorKind::ALL[index].to_string(), *name);
        }
        assert!(OperatorKind::from_name("bogus").is_err());
        assert!(OperatorKind::from_name("AnalyzeStructure").is_err());
    }

    #[test]
    fn operator_calls_roundtrip_through_json() {
        let calls = vec![
            OperatorCall::AnalyzeStructure(AnalyzeStructureInput::default()),
            OperatorCall::SearchRepresentations(SearchRepresentationsInput::default()),
            OperatorCall::DiscoverInvariants(DiscoverInvariantsInput::default()),
            OperatorCall::TransferAnalogy(TransferAnalogyInput::default()),
            OperatorCall::FindRecursiveStructure(FindRecursiveStructureInput::default()),
            OperatorCall::AttackConjecture(AttackConjectureInput::default()),
            OperatorCall::AbstractProblem(AbstractProblemInput::default()),
            OperatorCall::RefineAbstraction(RefineAbstractionInput::default()),
            OperatorCall::Experiment(ExperimentInput::default()),
            OperatorCall::GenerateIntermediateLemmas(GenerateIntermediateLemmasInput::default()),
            OperatorCall::RankReasoningPaths(RankReasoningPathsInput::default()),
        ];
        assert_eq!(calls.len(), OperatorKind::ALL.len());
        let mut seen = BTreeSet::new();
        for call in calls {
            assert!(seen.insert(call.kind()));
            let decoded = OperatorCall::from_json(call.kind(), call.input_value()).unwrap();
            assert_eq!(decoded, call);
            assert_eq!(decoded.signature(), call.signature());
        }
        assert_eq!(seen.len(), 11);
    }

    #[test]
    fn analyze_structure_reports_the_dag_and_never_claims_verification() {
        let output = run(OperatorCall::AnalyzeStructure(AnalyzeStructureInput {
            expression: Some("x^2 + 2*x + 1".to_owned()),
            ..Default::default()
        }));
        assert_eq!(output.operator_name, "analyze_structure");
        assert_eq!(output.verification_status, VerificationStatus::Candidate);
        assert!(!output.candidates.is_empty());
        assert_eq!(output.reproducibility.output["domain"], json!("expression"));
        assert!(
            output.reproducibility.output["dependency_dag"]["node_count"]
                .as_u64()
                .unwrap()
                >= 1
        );
        assert!(
            output
                .known_limitations
                .iter()
                .any(|limitation| limitation.contains("CPU time"))
        );
        assert!(!output.operation_id.is_empty());
    }

    #[test]
    fn search_representations_records_the_graph() {
        let output = run(OperatorCall::SearchRepresentations(
            SearchRepresentationsInput {
                expression: Some("(x + 1)^2".to_owned()),
                ..Default::default()
            },
        ));
        assert_eq!(output.operator_name, "search_representations");
        assert!(!output.candidates.is_empty());
        let graph = &output.reproducibility.output["representation_graph"];
        assert!(graph["nodes"].is_array());
        assert!(!graph["nodes"].as_array().unwrap().is_empty());
        assert!(graph["edges"].is_array());
    }

    #[test]
    fn discover_invariants_handles_a_matrix_system() {
        let output = run(OperatorCall::DiscoverInvariants(DiscoverInvariantsInput {
            system_type: InvariantSystemType::Matrix,
            matrix: Some(vec![
                vec![ScalarValue::Integer(1), ScalarValue::Integer(0)],
                vec![ScalarValue::Integer(0), ScalarValue::Integer(1)],
            ]),
            ..Default::default()
        }));
        assert_eq!(output.operator_name, "discover_invariants");
        assert_eq!(
            output.reproducibility.output["system_type"],
            json!("matrix")
        );
        assert!(!output.candidates.is_empty());
        assert_ne!(output.verification_status, VerificationStatus::Verified);
    }

    #[test]
    fn transfer_analogy_classifies_identical_matrices() {
        let output = run(OperatorCall::TransferAnalogy(TransferAnalogyInput {
            source: problem_map(json!({"matrix": [[1, 0], [0, 1]]})),
            target: problem_map(json!({"matrix": [[1, 0], [0, 1]]})),
            source_claim: Some("the determinant is one".to_owned()),
        }));
        assert_eq!(output.operator_name, "transfer_analogy");
        assert_eq!(
            output.reproducibility.output["classification"],
            json!("EXACT_ISOMORPHISM")
        );
        assert!(output.reproducibility.output["similarity_score"].is_number());
        assert!(output.reproducibility.output["mapping"].is_array());
    }

    #[test]
    fn find_recursive_structure_detects_fibonacci() {
        let output = run(OperatorCall::FindRecursiveStructure(
            FindRecursiveStructureInput {
                sequence: vec![
                    ScalarValue::Integer(1),
                    ScalarValue::Integer(1),
                    ScalarValue::Integer(2),
                    ScalarValue::Integer(3),
                    ScalarValue::Integer(5),
                    ScalarValue::Integer(8),
                    ScalarValue::Integer(13),
                    ScalarValue::Integer(21),
                ],
                ..Default::default()
            },
        ));
        assert_eq!(output.operator_name, "find_recursive_structure");
        let recurrence = &output.reproducibility.output["linear_recurrence"];
        assert!(recurrence.is_object(), "recurrence should be detected");
        assert_eq!(recurrence["order"], json!(2));
        assert_eq!(
            output.reproducibility.output["circular_detected"],
            json!(false)
        );
        assert!(!output.candidates.is_empty());
    }

    #[test]
    fn attack_conjecture_reports_a_real_counterexample() {
        let output = run(OperatorCall::AttackConjecture(AttackConjectureInput {
            conjecture: "n^2 > n".to_owned(),
            domain: ConjectureDomain::Integers,
            search_bound: 5,
            trials: 20,
            ..Default::default()
        }));
        assert_eq!(output.verification_status, VerificationStatus::Refuted);
        assert_eq!(output.reproducibility.output["refuted"], json!(true));
        let minimal = &output.reproducibility.output["minimal_counterexample"];
        assert!(minimal["assignment"].is_object());
        assert!(minimal["violation_detail"].is_string());
        assert!(output.reproducibility.output["suggested_restrictions"].is_array());
        assert!(
            output
                .known_limitations
                .iter()
                .any(|limitation| limitation.contains("never emit VERIFIED"))
        );
    }

    #[test]
    fn attack_conjecture_without_witness_stays_unverified() {
        let output = run(OperatorCall::AttackConjecture(AttackConjectureInput {
            conjecture: "n + 1 > n".to_owned(),
            domain: ConjectureDomain::Integers,
            search_bound: 5,
            trials: 20,
            ..Default::default()
        }));
        assert_eq!(output.reproducibility.output["refuted"], json!(false));
        assert!(matches!(
            output.verification_status,
            VerificationStatus::Experimental | VerificationStatus::Candidate
        ));
        assert_ne!(output.verification_status, VerificationStatus::Verified);
    }

    #[test]
    fn abstract_problem_recognizes_a_finite_field() {
        let output = run(OperatorCall::AbstractProblem(AbstractProblemInput {
            problem: problem_map(json!({"modulus": 5})),
            target_structures: Vec::new(),
        }));
        assert_eq!(output.operator_name, "abstract_problem");
        assert_eq!(
            output.reproducibility.output["chosen_abstraction"],
            json!("Field")
        );
        assert_eq!(output.verification_status, VerificationStatus::Candidate);
        assert!(!output.candidates.is_empty());
        assert_eq!(
            output.suggested_next_operations[0].operator_name,
            "refine_abstraction"
        );
    }

    #[test]
    fn refine_abstraction_is_honest_about_unsatisfied_targets() {
        let output = run(OperatorCall::RefineAbstraction(RefineAbstractionInput {
            problem: problem_map(json!({"modulus": 6})),
            current_abstraction: "IntegralDomain".to_owned(),
            counterexample: Some(problem_map(json!({"violated": "multiplicative_inverses"}))),
            required_properties: vec!["invertibility".to_owned()],
        }));
        assert_eq!(output.operator_name, "refine_abstraction");
        assert_eq!(output.candidates.len(), 1);
        assert_eq!(output.candidates[0].canonical_form, "Field");
        assert_eq!(
            output.reproducibility.output["satisfied_in_concrete"],
            json!(false)
        );
        assert_eq!(output.verification_status, VerificationStatus::Refuted);
    }

    #[test]
    fn experiment_records_exact_summary() {
        let mut parameters = BTreeMap::new();
        parameters.insert(
            "x".to_owned(),
            ParameterValues::List(vec![json!(1), json!(2), json!(3)]),
        );
        let output = run(OperatorCall::Experiment(ExperimentInput {
            experiment_type: ExperimentType::SymbolicSweep,
            expression: "x^2 - 1".to_owned(),
            parameters,
            predicate: None,
            trials: 10,
        }));
        assert_eq!(output.operator_name, "experiment");
        assert_ne!(output.verification_status, VerificationStatus::Verified);
        let summary = &output.reproducibility.output["experiment_summary"];
        assert_eq!(summary["total_evaluations"], json!(3));
        assert_eq!(summary["experiment_type"], json!("symbolic_sweep"));
        assert!(output.reproducibility.output["fingerprint"].is_string());
    }

    #[test]
    fn lemma_generation_orders_dependencies_topologically() {
        let output = run(OperatorCall::GenerateIntermediateLemmas(
            GenerateIntermediateLemmasInput {
                target_statement: "x^2 - 1 = (x - 1)*(x + 1)".to_owned(),
                domain: "algebra".to_owned(),
                assumptions: Vec::new(),
                max_lemmas: 6,
            },
        ));
        assert_eq!(output.operator_name, "generate_intermediate_lemmas");
        assert!(!output.candidates.is_empty());
        let mut positions: BTreeMap<String, u64> = BTreeMap::new();
        for candidate in &output.candidates {
            let order = candidate.metadata["topo_order"].as_u64().unwrap();
            positions.insert(candidate.id.clone(), order);
        }
        let orders: Vec<u64> = output
            .candidates
            .iter()
            .map(|candidate| candidate.metadata["topo_order"].as_u64().unwrap())
            .collect();
        let mut sorted = orders.clone();
        sorted.sort_unstable();
        assert_eq!(orders, sorted);
        for candidate in &output.candidates {
            let own = positions[&candidate.id];
            for dependency in candidate.metadata["depends_on"].as_array().unwrap() {
                let dependency = dependency.as_str().unwrap();
                assert!(positions[dependency] < own, "{dependency} must precede");
            }
            assert_ne!(candidate.verification_status, VerificationStatus::Verified);
        }
        assert!(output.candidates.iter().any(|candidate| {
            candidate.metadata["role"] == json!("residual_reduction")
                && candidate.verification_status == VerificationStatus::Candidate
        }));
        assert_eq!(
            output.reproducibility.output["lemma_count"],
            json!(output.candidates.len())
        );
    }

    #[test]
    fn lemma_generation_uses_knowledge_hits_as_premises() {
        let hit = KnowledgeHit {
            id: "ki-1".to_owned(),
            title: "Difference of squares".to_owned(),
            domain: "algebra".to_owned(),
            tier: "CANDIDATE_KNOWLEDGE".to_owned(),
            verification_status: VerificationStatus::Candidate,
            statement_text: "a^2 - b^2 = (a - b)*(a + b)".to_owned(),
            canonical_form: "a^2 - b^2".to_owned(),
            score: 0.8,
        };
        let context = OperatorContext::new().with_knowledge_hits(vec![hit]);
        let result = execute_operator(
            &OperatorCall::GenerateIntermediateLemmas(GenerateIntermediateLemmasInput {
                target_statement: "x^2 - 1 = (x - 1)*(x + 1)".to_owned(),
                domain: "algebra".to_owned(),
                assumptions: Vec::new(),
                max_lemmas: 8,
            }),
            &context,
        )
        .unwrap();
        assert_eq!(
            result.candidates()[0].metadata["role"],
            json!("knowledge_memory_premise")
        );
        assert_eq!(
            result.candidates()[0].holding_conditions[0],
            "tier=CANDIDATE_KNOWLEDGE"
        );
        assert!(
            result
                .evidence()
                .iter()
                .any(|item| item.kind == "knowledge_memory_match")
        );
    }

    #[test]
    fn lemma_generation_handles_implication_targets() {
        let output = run(OperatorCall::GenerateIntermediateLemmas(
            GenerateIntermediateLemmasInput {
                target_statement: "if n > 0 then n^2 > 0".to_owned(),
                domain: "naturals".to_owned(),
                assumptions: vec!["n > 0".to_owned()],
                max_lemmas: 6,
            },
        ));
        assert!(
            output
                .candidates
                .iter()
                .any(|candidate| { candidate.metadata["role"] == json!("premise_setup") })
        );
        assert!(
            output
                .candidates
                .iter()
                .any(|candidate| { candidate.metadata["role"] == json!("boundary_case") })
        );
        assert!(
            output
                .candidates
                .iter()
                .all(|candidate| !candidate.canonical_form.is_empty())
        );
    }

    #[test]
    fn lemma_generation_rejects_an_empty_target() {
        let error = execute_operator(
            &OperatorCall::GenerateIntermediateLemmas(GenerateIntermediateLemmasInput {
                target_statement: "   ".to_owned(),
                ..Default::default()
            }),
            &context(),
        )
        .unwrap_err();
        assert_eq!(error.error_code(), "UNSUPPORTED_NOTATION");
    }

    #[test]
    fn rank_reasoning_paths_orders_default_paths() {
        let output = run(OperatorCall::RankReasoningPaths(RankReasoningPathsInput {
            problem: problem_map(json!({"expression": "x^2 - 1"})),
            ..Default::default()
        }));
        assert_eq!(output.operator_name, "rank_reasoning_paths");
        assert_eq!(output.candidates.len(), 5);
        let scores: Vec<f64> = output
            .candidates
            .iter()
            .map(|candidate| candidate.score)
            .collect();
        assert!(scores.windows(2).all(|pair| pair[0] >= pair[1]));
        for (index, candidate) in output.candidates.iter().enumerate() {
            assert_eq!(candidate.metadata["rank"], json!(index + 1));
            assert!(candidate.metadata["score_breakdown"].is_array());
            assert_eq!(candidate.verification_status, VerificationStatus::Candidate);
        }
        assert_eq!(
            output.reproducibility.output["problem_class"],
            json!("polynomial_algebra")
        );
        assert_eq!(output.suggested_next_operations.len(), 1);
    }

    #[test]
    fn rank_reasoning_paths_uses_learning_statistics() {
        let mut stats = LearningStatsMap::empty(ProblemClass::PolynomialAlgebra);
        stats.total_runs = 10;
        stats.by_operator.insert(
            "analyze_structure".to_owned(),
            OperatorStats {
                trials: 10,
                successes: 8,
                verified_yields: 2,
                refutations: 1,
                success_rate: 0.8,
                avg_duration_ms: 100.0,
                avg_cost_score: 0.1,
                ucb_preview_score: 0.9,
            },
        );
        let context = OperatorContext::new().with_learning_stats(stats);
        let result = execute_operator(
            &OperatorCall::RankReasoningPaths(RankReasoningPathsInput {
                problem: problem_map(json!({"expression": "x^2 - 1"})),
                ..Default::default()
            }),
            &context,
        )
        .unwrap();
        assert_eq!(result.evidence()[0].data["total_learning_runs"], json!(10));
        let first = &result.candidates()[0];
        let breakdown = first.metadata["score_breakdown"].as_array().unwrap();
        assert!(breakdown.iter().any(|factor| {
            factor["factor"] == json!("empirical_path_score")
                && factor["explanation"]
                    .as_str()
                    .unwrap()
                    .contains("recorded class run")
        }));
    }

    #[test]
    fn rank_reasoning_paths_validates_explicit_paths() {
        let output = run(OperatorCall::RankReasoningPaths(RankReasoningPathsInput {
            problem: problem_map(json!({"expression": "x"})),
            candidate_paths: Some(vec![vec![
                "analyze_structure".to_owned(),
                "experiment".to_owned(),
            ]]),
            objective: RankingObjective::LowCost,
            max_paths: 3,
        }));
        assert_eq!(output.candidates.len(), 1);
        assert_eq!(
            output.candidates[0].metadata["path"],
            json!(["analyze_structure", "experiment"])
        );

        let error = execute_operator(
            &OperatorCall::RankReasoningPaths(RankReasoningPathsInput {
                problem: problem_map(json!({"expression": "x"})),
                candidate_paths: Some(vec![vec!["not_an_operator".to_owned()]]),
                ..Default::default()
            }),
            &context(),
        )
        .unwrap_err();
        assert_eq!(error.error_code(), "UNSUPPORTED_NOTATION");

        let too_long = execute_operator(
            &OperatorCall::RankReasoningPaths(RankReasoningPathsInput {
                problem: problem_map(json!({"expression": "x"})),
                candidate_paths: Some(vec![vec![
                    "analyze_structure".to_owned(),
                    "experiment".to_owned(),
                    "discover_invariants".to_owned(),
                    "attack_conjecture".to_owned(),
                ]]),
                ..Default::default()
            }),
            &context(),
        );
        assert!(too_long.is_err());
    }

    #[test]
    fn execution_honours_cancellation() {
        let token = CancellationToken::new();
        token.cancel_with_reason("unit test");
        let context = OperatorContext::new().with_cancellation(token);
        let error = execute_operator(
            &OperatorCall::AnalyzeStructure(AnalyzeStructureInput {
                expression: Some("x".to_owned()),
                ..Default::default()
            }),
            &context,
        )
        .unwrap_err();
        assert!(error.is_cancelled());
        assert_eq!(error.error_code(), "OPERATION_CANCELLED");
    }

    #[test]
    fn execution_rejects_an_invalid_budget() {
        let context = OperatorContext::new().with_budget(ResourceBudget {
            max_memory_mb: 0,
            ..Default::default()
        });
        let error = execute_operator(
            &OperatorCall::AnalyzeStructure(AnalyzeStructureInput {
                expression: Some("x".to_owned()),
                ..Default::default()
            }),
            &context,
        )
        .unwrap_err();
        assert_eq!(error.error_code(), "VALIDATION_ERROR");
    }

    #[test]
    fn budget_checks_measure_elapsed_time() {
        let context = OperatorContext::new().with_budget(ResourceBudget {
            max_wall_time_s: 1.0,
            ..Default::default()
        });
        let past = Instant::now() - std::time::Duration::from_secs(5);
        let error = context.ensure_within_budget(past).unwrap_err();
        assert!(error.is_budget_exceeded());
        assert_eq!(context.remaining_wall_time(past), 0.0);
        assert!(context.ensure_within_budget(Instant::now()).is_ok());
    }

    #[test]
    fn concrete_objects_are_extracted_from_problem_dictionaries() {
        assert!(matches!(
            concrete_object_from_problem(&problem_map(json!({"modulus": 5}))).unwrap(),
            ConcreteObject::ModArithmetic {
                modulus: 5,
                two_operations: true
            }
        ));
        assert!(matches!(
            concrete_object_from_problem(&problem_map(
                json!({"elements": ["e", "a"], "table": [["e", "a"], ["a", "e"]]})
            ))
            .unwrap(),
            ConcreteObject::CayleyTable { elements, table }
                if elements == vec!["e".to_owned(), "a".to_owned()]
                    && table[0][1] == Some(1)
        ));
        assert!(matches!(
            concrete_object_from_problem(&problem_map(
                json!({"elements": ["e", "a"], "table": [["e", "a"], ["a", "e"]], "mul_table": [["e", "e"], ["e", "a"]]})
            ))
            .unwrap(),
            ConcreteObject::TwoOperationTable { .. }
        ));
        assert!(matches!(
            concrete_object_from_problem(&problem_map(json!({"pairs": [[0, 1], [1, 1]]}))).unwrap(),
            ConcreteObject::Relation { elements, pairs }
                if elements == vec!["0".to_owned(), "1".to_owned()]
                    && pairs.len() == 2
        ));
        assert!(matches!(
            concrete_object_from_problem(&problem_map(
                json!({"distance_matrix": [[0, 1], [1, 0]]})
            ))
            .unwrap(),
            ConcreteObject::DistanceMatrix(matrix) if matrix.len() == 2
        ));
        assert!(matches!(
            concrete_object_from_problem(&problem_map(
                json!({"carrier": ["a", "b"], "open_sets": [["a", "b"], []]})
            ))
            .unwrap(),
            ConcreteObject::Topology { carrier, .. } if carrier.len() == 2
        ));
        assert!(matches!(
            concrete_object_from_problem(&problem_map(
                json!({"matrices": [[[1, 0], [0, 1]]]})
            ))
            .unwrap(),
            ConcreteObject::MatrixSet(matrices) if matrices.len() == 1
        ));
        assert!(matches!(
            concrete_object_from_problem(&problem_map(
                json!({"vectors": [[1, 0], [0, 1]], "modulus": 2})
            ))
            .unwrap(),
            ConcreteObject::VectorSpace {
                modulus: Some(2),
                ..
            }
        ));
        assert!(matches!(
            concrete_object_from_problem(&problem_map(json!({"edges": [[0, 1], [1, 2]]}))).unwrap(),
            ConcreteObject::Graph(graph) if graph.node_count() == 3
        ));

        let error =
            concrete_object_from_problem(&problem_map(json!({"title": "mystery"}))).unwrap_err();
        assert_eq!(error.error_code(), "UNSUPPORTED_NOTATION");
    }

    #[test]
    fn abstract_structures_parse_from_conventional_names() {
        assert_eq!(
            parse_abstract_structure("Group").unwrap(),
            AbstractStructure::Group
        );
        assert_eq!(
            parse_abstract_structure("abelian_group").unwrap(),
            AbstractStructure::AbelianGroup
        );
        assert_eq!(
            parse_abstract_structure("FiniteTopologicalSpace").unwrap(),
            AbstractStructure::FiniteTopologicalSpace
        );
        assert!(parse_abstract_structure("bogus").is_err());
    }

    #[test]
    fn decimal_conversion_is_exact() {
        assert_eq!(decimal_to_rational("2.5"), Some(rational(5, 2)));
        assert_eq!(decimal_to_rational("-0.25"), Some(rational(-1, 4)));
        assert_eq!(decimal_to_rational("10"), Some(rational(10, 1)));
        assert_eq!(decimal_to_rational(".5"), Some(rational(1, 2)));
        assert_eq!(decimal_to_rational("1e3"), None);
        assert_eq!(decimal_to_rational("abc"), None);
        assert_eq!(decimal_to_rational(""), None);
    }

    #[test]
    fn synergy_and_default_paths_match_the_reference_tables() {
        assert_eq!(
            producer_consumer_synergy("analyze_structure", "search_representations"),
            0.28
        );
        assert_eq!(
            producer_consumer_synergy("analyze_structure", "transfer_analogy"),
            0.05
        );
        assert_eq!(producer_consumer_synergy("experiment", "experiment"), -0.15);
        for problem_class in crate::classifier::PROBLEM_CLASSES {
            let paths = default_paths(problem_class);
            assert_eq!(paths.len(), 5, "{problem_class:?}");
            for path in paths {
                assert!((1..=3).contains(&path.len()));
                for operator in *path {
                    OperatorKind::from_name(operator).unwrap();
                }
            }
        }
    }

    #[test]
    fn operator_result_contract_is_typed() {
        let output = run(OperatorCall::AnalyzeStructure(AnalyzeStructureInput {
            expression: Some("x + 1".to_owned()),
            ..Default::default()
        }));
        let expected = output.clone();
        let result = OperatorResult::new(OperatorKind::AnalyzeStructure, output);
        assert_eq!(result.operator(), OperatorKind::AnalyzeStructure);
        assert_eq!(result.verification_status(), expected.verification_status);
        assert_eq!(result.candidates(), expected.candidates.as_slice());
        assert_eq!(result.evidence(), expected.evidence.as_slice());
        assert_eq!(result.cost(), &expected.computational_cost);
        assert_eq!(result.limitations(), expected.known_limitations.as_slice());
        assert_eq!(result.reproducibility(), &expected.reproducibility);
        assert_eq!(
            result.next_ops(),
            expected.suggested_next_operations.as_slice()
        );
        assert_eq!(result.output().operation_id, expected.operation_id);
        assert_eq!(result.clone().into_output(), expected);
    }

    #[test]
    fn knowledge_premises_exclude_rejected_tiers() {
        let supporting = KnowledgeHit {
            id: "ki-supporting".to_owned(),
            title: "Supporting identity".to_owned(),
            domain: "algebra".to_owned(),
            tier: "CANDIDATE_KNOWLEDGE".to_owned(),
            verification_status: VerificationStatus::Candidate,
            statement_text: "a + 0 = a".to_owned(),
            canonical_form: "a".to_owned(),
            score: 0.9,
        };
        let rejected = KnowledgeHit {
            id: "ki-rejected".to_owned(),
            title: "Refuted identity".to_owned(),
            domain: "algebra".to_owned(),
            tier: "REJECTED_OR_INVALID_RESULTS".to_owned(),
            verification_status: VerificationStatus::Refuted,
            statement_text: "a + 1 = a".to_owned(),
            canonical_form: "1 = 0".to_owned(),
            score: 0.95,
        };
        let context = OperatorContext::new().with_knowledge_hits(vec![rejected, supporting]);
        let result = execute_operator(
            &OperatorCall::GenerateIntermediateLemmas(GenerateIntermediateLemmasInput {
                target_statement: "x^2 - 1 = (x - 1)*(x + 1)".to_owned(),
                domain: "algebra".to_owned(),
                assumptions: Vec::new(),
                max_lemmas: 8,
            }),
            &context,
        )
        .unwrap();
        assert!(
            result.candidates().iter().all(|candidate| {
                candidate
                    .metadata
                    .get("knowledge_item_id")
                    .and_then(Value::as_str)
                    != Some("ki-rejected")
            }),
            "a refuted knowledge item must never become a premise"
        );
        assert!(
            result
                .limitations()
                .iter()
                .any(|limitation| limitation.contains("Excluded 1 knowledge hit")),
            "{:?}",
            result.limitations()
        );
        assert!(
            result
                .candidates()
                .iter()
                .any(|candidate| candidate.metadata.get("knowledge_item_id")
                    == Some(&json!("ki-supporting")))
        );
    }

    #[test]
    fn knowledge_premises_preserve_the_source_status() {
        let experimental = KnowledgeHit {
            id: "ki-experimental".to_owned(),
            title: "Experimental identity".to_owned(),
            domain: "algebra".to_owned(),
            tier: "EXPERIMENTAL_EVIDENCE".to_owned(),
            verification_status: VerificationStatus::Experimental,
            statement_text: "a^2 - b^2 = (a - b)*(a + b)".to_owned(),
            canonical_form: "a^2 - b^2".to_owned(),
            score: 0.8,
        };
        let context = OperatorContext::new().with_knowledge_hits(vec![experimental]);
        let result = execute_operator(
            &OperatorCall::GenerateIntermediateLemmas(GenerateIntermediateLemmasInput {
                target_statement: "x^2 - 1 = (x - 1)*(x + 1)".to_owned(),
                domain: "algebra".to_owned(),
                assumptions: Vec::new(),
                max_lemmas: 8,
            }),
            &context,
        )
        .unwrap();
        let premise = result
            .candidates()
            .iter()
            .find(|candidate| {
                candidate.metadata.get("role") == Some(&json!("knowledge_memory_premise"))
            })
            .expect("knowledge premise");
        assert_eq!(
            premise.verification_status,
            VerificationStatus::Experimental,
            "the source status must not be upgraded to CANDIDATE"
        );
        assert_eq!(
            premise.metadata.get("source_tier"),
            Some(&json!("EXPERIMENTAL_EVIDENCE"))
        );
        assert_eq!(
            premise.metadata.get("source_verification_status"),
            Some(&json!("EXPERIMENTAL"))
        );
        assert!(
            premise
                .holding_conditions
                .iter()
                .any(|condition| condition == "source_status=EXPERIMENTAL")
        );
    }

    #[test]
    fn operator_outputs_claiming_verified_are_downgraded() {
        let mut output = run(OperatorCall::AnalyzeStructure(AnalyzeStructureInput {
            expression: Some("x + 1".to_owned()),
            ..Default::default()
        }));
        for candidate in &mut output.candidates {
            candidate.verification_status = VerificationStatus::Candidate;
        }
        output.verification_status = VerificationStatus::Verified;
        output.candidates[0].verification_status = VerificationStatus::Verified;
        output.reproducibility.verification_status = VerificationStatus::Verified;

        downgrade_unbacked_verified_claims(&mut output);

        assert_eq!(output.verification_status, VerificationStatus::Candidate);
        assert_eq!(
            output.candidates[0].verification_status,
            VerificationStatus::Candidate
        );
        assert_eq!(
            output.reproducibility.verification_status,
            VerificationStatus::Candidate
        );
        assert!(
            output
                .known_limitations
                .iter()
                .any(|limitation| limitation.contains("Downgraded unbacked VERIFIED"))
        );
    }
}
