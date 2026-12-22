//! Serde data-transfer objects and operator contracts.
//!
//! These types mirror `backend/mathmind/core/schemas.py` so Rust services can
//! exchange exactly the same JSON documents as the Python implementation. All
//! open-ended payloads use [`JsonMap`] (a JSON object with a deterministic
//! `BTreeMap` ordering).
//!
//! Integers that originate in unbounded Python `int` fields are represented as
//! `u64`/`i64`/`u32` here; values outside those ranges are rejected at the
//! boundary rather than silently truncated.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::enums::{KnowledgeTier, ProblemClass, RelationType, VerificationStatus};
use crate::errors::MathMindError;

/// JSON object map used by open-ended payload fields.
pub type JsonMap = BTreeMap<String, Value>;

fn default_json_object() -> Value {
    Value::Object(serde_json::Map::new())
}

fn validate_f64(
    field: &str,
    value: f64,
    lower_exclusive: f64,
    upper: f64,
) -> Result<(), MathMindError> {
    if value.is_finite() && value > lower_exclusive && value <= upper {
        Ok(())
    } else {
        Err(MathMindError::validation(format!(
            "{field} must be > {lower_exclusive} and <= {upper}, got {value}"
        ))
        .with_detail("field", field.to_owned())
        .with_detail("value", value))
    }
}

fn validate_int(field: &str, value: u64, lower: u64, upper: u64) -> Result<(), MathMindError> {
    if (lower..=upper).contains(&value) {
        Ok(())
    } else {
        Err(
            MathMindError::validation(format!("{field} must be in {lower}..={upper}, got {value}"))
                .with_detail("field", field.to_owned())
                .with_detail("value", value),
        )
    }
}

// ---------------------------------------------------------------------------
// Environment, reproducibility, budget & operator outputs
// ---------------------------------------------------------------------------

/// Runtime environment snapshot captured for a significant computation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionEnvironment {
    /// Interpreter version of the executing service.
    pub python_version: String,
    /// Operating-system / platform description.
    pub platform: String,
    /// SymPy version of the executing service.
    pub sympy_version: String,
    /// NumPy version.
    pub numpy_version: String,
    /// SciPy version.
    pub scipy_version: String,
    /// NetworkX version.
    pub networkx_version: String,
    /// Lean toolchain version, when available.
    #[serde(default)]
    pub lean_version: Option<String>,
    /// Whether a Mathlib checkout was available.
    #[serde(default)]
    pub mathlib_available: bool,
    /// Whether the computation ran inside the sandbox.
    #[serde(default)]
    pub sandboxed: bool,
}

/// Full reproducibility record attached to computations and stored knowledge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReproducibilityMetadata {
    /// Structured input that produced the result.
    pub input: Value,
    /// Algorithm or operator identifier.
    pub algorithm: String,
    /// Algorithm version.
    pub algorithm_version: String,
    /// Effective parameters.
    #[serde(default)]
    pub parameters: JsonMap,
    /// Random seed, when the computation was seeded.
    #[serde(default)]
    pub random_seed: Option<i64>,
    /// Structured output.
    #[serde(default = "default_json_object")]
    pub output: Value,
    /// Environment snapshot.
    pub execution_environment: ExecutionEnvironment,
    /// Verification status of the produced result.
    pub verification_status: VerificationStatus,
    /// Intermediate artifacts kept for replay.
    #[serde(default)]
    pub intermediate_artifacts: Vec<Value>,
    /// ISO-8601 timestamp.
    pub timestamp: String,
    /// Measured duration in milliseconds.
    #[serde(default)]
    pub duration_ms: f64,
}

/// Resource limits validated at the service boundary and applied on a
/// best-effort basis by each execution backend.
///
/// Every field is range-checked by [`ResourceBudget::validate`], but
/// enforcement is backend-dependent and not uniform:
///
/// - The Rust orchestrator enforces `max_wall_time_s`, `max_iterations` and
///   `max_output_bytes`. It does not measure CPU time or peak memory, so
///   `max_cpu_time_s` and `max_memory_mb` are advisory there (validated and
///   propagated, never enforced).
/// - The Lean backend enforces a wall-clock timeout and `max_output_bytes`
///   (captured-output cap). Lean process memory is capped separately through
///   `LeanConfig::max_memory_mb` (passed to Lean as `-M`); `max_iterations`
///   has no meaning for a single Lean invocation.
///
/// Callers must not assume a field is enforced just because it is present.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResourceBudget {
    /// Wall-clock limit in seconds (0 exclusive, 120 inclusive).
    pub max_wall_time_s: f64,
    /// CPU-time limit in seconds (0 exclusive, 90 inclusive).
    pub max_cpu_time_s: f64,
    /// Memory limit in MiB (32..=2048).
    pub max_memory_mb: u64,
    /// Iteration limit (1..=100000).
    pub max_iterations: u64,
    /// Output size limit in bytes (1024..=10485760).
    pub max_output_bytes: u64,
}

impl Default for ResourceBudget {
    fn default() -> Self {
        Self {
            max_wall_time_s: 15.0,
            max_cpu_time_s: 10.0,
            max_memory_mb: 1024,
            max_iterations: 5000,
            max_output_bytes: 262_144,
        }
    }
}

impl ResourceBudget {
    /// Validate every bound. Deserialization fills defaults but does not check
    /// ranges, so services must call this after decoding.
    pub fn validate(&self) -> Result<(), MathMindError> {
        validate_f64("max_wall_time_s", self.max_wall_time_s, 0.0, 120.0)?;
        validate_f64("max_cpu_time_s", self.max_cpu_time_s, 0.0, 90.0)?;
        validate_int("max_memory_mb", self.max_memory_mb, 32, 2048)?;
        validate_int("max_iterations", self.max_iterations, 1, 100_000)?;
        validate_int("max_output_bytes", self.max_output_bytes, 1024, 10_485_760)?;
        Ok(())
    }
}

/// A single mathematical candidate produced by an operator or engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateResult {
    /// Stable candidate identifier.
    pub id: String,
    /// Short human-readable title.
    pub title: String,
    /// Mathematical domain.
    pub domain: String,
    /// Expression as produced.
    pub expression: String,
    /// Canonicalized expression.
    pub canonical_form: String,
    /// Ranking score.
    pub score: f64,
    /// Verification status.
    pub verification_status: VerificationStatus,
    /// Conditions under which the candidate holds.
    #[serde(default)]
    pub holding_conditions: Vec<String>,
    /// Lean source when the candidate is formalizable.
    #[serde(default)]
    pub formalizable_lean: Option<String>,
    /// Free-form metadata.
    #[serde(default)]
    pub metadata: JsonMap,
}

/// Supporting or refuting computational evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceItem {
    /// Evidence category (symbolic, numerical, counterexample, ...).
    pub kind: String,
    /// Human-readable description.
    pub description: String,
    /// Whether a symbolic check was performed and succeeded.
    #[serde(default)]
    pub symbolic_check: Option<bool>,
    /// Number of numerical trials.
    #[serde(default)]
    pub numerical_trials: Option<u64>,
    /// Counterexample payload, when one was found.
    #[serde(default)]
    pub counterexample: Option<JsonMap>,
    /// Structured evidence data.
    #[serde(default)]
    pub data: JsonMap,
}

/// Measured computational cost of an execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputationalCost {
    /// Wall-clock milliseconds.
    pub wall_ms: f64,
    /// CPU milliseconds.
    pub cpu_ms: f64,
    /// Iterations performed.
    #[serde(default)]
    pub iterations: u64,
    /// Peak memory in MiB.
    #[serde(default)]
    pub memory_peak_mb: f64,
}

/// Actionable follow-up operator recommendation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuggestedOperation {
    /// Operator to invoke next.
    pub operator_name: String,
    /// Why it is recommended.
    pub reason: String,
    /// Suggested parameters for that operator.
    #[serde(default)]
    pub suggested_parameters: JsonMap,
}

/// Standardized output contract returned by all 11 reasoning operators.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperatorOutput {
    /// Unique execution identifier.
    pub operation_id: String,
    /// Operator that produced this output.
    pub operator_name: String,
    /// Compact summary of the input.
    pub input_summary: String,
    /// Candidate results.
    #[serde(default)]
    pub candidates: Vec<CandidateResult>,
    /// Mathematical explanations for the candidates.
    #[serde(default)]
    pub mathematical_explanations: Vec<String>,
    /// Aggregate verification status.
    pub verification_status: VerificationStatus,
    /// Supporting evidence.
    #[serde(default)]
    pub evidence: Vec<EvidenceItem>,
    /// Measured cost.
    pub computational_cost: ComputationalCost,
    /// Known limitations of the result.
    #[serde(default)]
    pub known_limitations: Vec<String>,
    /// Reproducibility record.
    pub reproducibility: ReproducibilityMetadata,
    /// Recommended follow-up operations.
    #[serde(default)]
    pub suggested_next_operations: Vec<SuggestedOperation>,
}

// ---------------------------------------------------------------------------
// 11 operator input DTOs
// ---------------------------------------------------------------------------

/// Domain selector for structure analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalyzeDomain {
    /// Infer the domain from the payload.
    #[default]
    Auto,
    /// A bare expression.
    Expression,
    /// An equation.
    Equation,
    /// A sequence.
    Sequence,
    /// A recurrence.
    Recurrence,
    /// A matrix.
    Matrix,
    /// A graph.
    Graph,
    /// A set-theoretic relation.
    SetRelation,
    /// A combinatorial object.
    Combinatorics,
}

/// Input for the `analyze_structure` operator.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AnalyzeStructureInput {
    /// Expression to analyze.
    #[serde(default)]
    pub expression: Option<String>,
    /// Domain selector.
    #[serde(default)]
    pub domain: AnalyzeDomain,
    /// Structured payload for non-expression domains.
    #[serde(default)]
    pub payload: JsonMap,
    /// Optional second expression to compare against.
    #[serde(default)]
    pub compare_with: Option<String>,
}

/// Input for the `search_representations` operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchRepresentationsInput {
    /// Expression to re-represent.
    #[serde(default)]
    pub expression: Option<String>,
    /// Domain hint.
    #[serde(default = "default_domain")]
    pub domain: String,
    /// Structured payload.
    #[serde(default)]
    pub payload: JsonMap,
    /// Target representation families.
    #[serde(default)]
    pub target_forms: Vec<String>,
    /// Search depth (1..=6).
    #[serde(default = "default_max_depth")]
    pub max_depth: u8,
}

fn default_max_depth() -> u8 {
    2
}

fn default_domain() -> String {
    "auto".to_owned()
}

impl Default for SearchRepresentationsInput {
    fn default() -> Self {
        Self {
            expression: None,
            domain: default_domain(),
            payload: JsonMap::new(),
            target_forms: Vec::new(),
            max_depth: default_max_depth(),
        }
    }
}

/// System type for invariant discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvariantSystemType {
    /// A recurrence system.
    Recurrence,
    /// A state-transition system.
    #[default]
    Transition,
    /// A linear-algebraic system.
    Matrix,
    /// A graph process.
    Graph,
    /// A purely algebraic system.
    Algebraic,
}

/// A JSON scalar accepted in matrices and sequences: integer, float, or text.
///
/// Floats must be finite to round-trip through JSON; integers are limited to
/// the `i64` range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ScalarValue {
    /// An integer entry.
    Integer(i64),
    /// A floating-point entry.
    Float(f64),
    /// A textual entry (symbolic name, matrix label, ...).
    Text(String),
}

/// Input for the `discover_invariants` operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoverInvariantsInput {
    /// Kind of system being analyzed.
    #[serde(default)]
    pub system_type: InvariantSystemType,
    /// Named transition rules.
    #[serde(default)]
    pub transitions: BTreeMap<String, String>,
    /// Initial state.
    #[serde(default)]
    pub initial_state: JsonMap,
    /// Optional matrix data.
    #[serde(default)]
    pub matrix: Option<Vec<Vec<ScalarValue>>>,
    /// Optional graph edges.
    #[serde(default)]
    pub edges: Option<Vec<(usize, usize)>>,
    /// Optional expression form.
    #[serde(default)]
    pub expression: Option<String>,
    /// Maximum invariant degree (1..=4).
    #[serde(default = "default_max_degree")]
    pub max_degree: u8,
    /// Optional modular arithmetic modulus (2..=10007).
    #[serde(default)]
    pub modulus: Option<u32>,
}

fn default_max_degree() -> u8 {
    2
}

impl Default for DiscoverInvariantsInput {
    fn default() -> Self {
        Self {
            system_type: InvariantSystemType::default(),
            transitions: BTreeMap::new(),
            initial_state: JsonMap::new(),
            matrix: None,
            edges: None,
            expression: None,
            max_degree: default_max_degree(),
            modulus: None,
        }
    }
}

/// Input for the `transfer_analogy` operator.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TransferAnalogyInput {
    /// Source structure.
    #[serde(default)]
    pub source: JsonMap,
    /// Target structure.
    #[serde(default)]
    pub target: JsonMap,
    /// Claim to transport from source to target.
    #[serde(default)]
    pub source_claim: Option<String>,
}

/// Input for the `find_recursive_structure` operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FindRecursiveStructureInput {
    /// Observed sequence values.
    #[serde(default)]
    pub sequence: Vec<ScalarValue>,
    /// Optional closed-form expression.
    #[serde(default)]
    pub expression: Option<String>,
    /// Optional matrix data.
    #[serde(default)]
    pub matrix: Option<Vec<Vec<ScalarValue>>>,
    /// Maximum recurrence order (1..=20).
    #[serde(default = "default_max_order")]
    pub max_order: u8,
}

fn default_max_order() -> u8 {
    6
}

impl Default for FindRecursiveStructureInput {
    fn default() -> Self {
        Self {
            sequence: Vec::new(),
            expression: None,
            matrix: None,
            max_order: default_max_order(),
        }
    }
}

/// Domain selector for conjecture attacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConjectureDomain {
    /// Integer variables.
    #[default]
    Integers,
    /// Natural-number variables.
    Naturals,
    /// Real variables.
    Reals,
    /// Algebraic structures.
    Algebra,
    /// Graph structures.
    Graph,
    /// Matrix structures.
    Matrix,
}

/// Input for the `attack_conjecture` operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttackConjectureInput {
    /// Conjecture statement.
    pub conjecture: String,
    /// Domain of quantification.
    #[serde(default)]
    pub domain: ConjectureDomain,
    /// Variable names.
    #[serde(default)]
    pub variables: Vec<String>,
    /// Assumptions restricting the search.
    #[serde(default)]
    pub assumptions: Vec<String>,
    /// Search bound (1..=500).
    #[serde(default = "default_search_bound")]
    pub search_bound: u32,
    /// Random trials (1..=50000).
    #[serde(default = "default_conjecture_trials")]
    pub trials: u32,
}

fn default_search_bound() -> u32 {
    20
}

fn default_conjecture_trials() -> u32 {
    200
}

impl Default for AttackConjectureInput {
    fn default() -> Self {
        Self {
            conjecture: String::new(),
            domain: ConjectureDomain::default(),
            variables: Vec::new(),
            assumptions: Vec::new(),
            search_bound: default_search_bound(),
            trials: default_conjecture_trials(),
        }
    }
}

/// Input for the `abstract_problem` operator.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AbstractProblemInput {
    /// Structured problem description.
    #[serde(default)]
    pub problem: JsonMap,
    /// Structures to abstract toward.
    #[serde(default)]
    pub target_structures: Vec<String>,
}

/// Input for the `refine_abstraction` operator.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RefineAbstractionInput {
    /// Structured problem description.
    #[serde(default)]
    pub problem: JsonMap,
    /// Current abstraction text.
    pub current_abstraction: String,
    /// Counterexample forcing refinement.
    #[serde(default)]
    pub counterexample: Option<JsonMap>,
    /// Properties the refined abstraction must preserve.
    #[serde(default)]
    pub required_properties: Vec<String>,
}

/// Experiment family for the `experiment` operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperimentType {
    /// Sweep a symbolic expression over parameter ranges.
    #[default]
    SymbolicSweep,
    /// Evaluate numerically.
    NumericalEval,
    /// Monte-Carlo sampling.
    MonteCarlo,
    /// Exhaustive search over a bounded domain.
    BoundedExhaustive,
    /// Asymptotic scaling measurements.
    AsymptoticScaling,
}

/// Parameter values for an experiment: either a list of values or a mapping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParameterValues {
    /// A list of values to sweep.
    List(Vec<Value>),
    /// A keyed set of values.
    Map(JsonMap),
}

/// Input for the `experiment` operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentInput {
    /// Experiment family.
    #[serde(default)]
    pub experiment_type: ExperimentType,
    /// Expression under test.
    pub expression: String,
    /// Parameters to sweep.
    #[serde(default)]
    pub parameters: BTreeMap<String, ParameterValues>,
    /// Optional predicate applied to results.
    #[serde(default)]
    pub predicate: Option<String>,
    /// Number of trials (1..=50000).
    #[serde(default = "default_experiment_trials")]
    pub trials: u32,
}

fn default_experiment_trials() -> u32 {
    100
}

impl Default for ExperimentInput {
    fn default() -> Self {
        Self {
            experiment_type: ExperimentType::default(),
            expression: String::new(),
            parameters: BTreeMap::new(),
            predicate: None,
            trials: default_experiment_trials(),
        }
    }
}

/// Input for the `generate_intermediate_lemmas` operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerateIntermediateLemmasInput {
    /// Target statement to bridge toward.
    pub target_statement: String,
    /// Mathematical domain hint.
    #[serde(default = "default_lemma_domain")]
    pub domain: String,
    /// Available assumptions.
    #[serde(default)]
    pub assumptions: Vec<String>,
    /// Maximum number of lemmas (1..=20).
    #[serde(default = "default_max_lemmas")]
    pub max_lemmas: u8,
}

fn default_lemma_domain() -> String {
    "algebra".to_owned()
}

fn default_max_lemmas() -> u8 {
    6
}

impl Default for GenerateIntermediateLemmasInput {
    fn default() -> Self {
        Self {
            target_statement: String::new(),
            domain: default_lemma_domain(),
            assumptions: Vec::new(),
            max_lemmas: default_max_lemmas(),
        }
    }
}

/// Objective for ranking reasoning paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RankingObjective {
    /// Favor likely correctness.
    Accuracy,
    /// Favor paths that produce machine-checkable results.
    VerificationYield,
    /// Favor cheap paths.
    LowCost,
    /// Trade off all criteria.
    #[default]
    Balanced,
}

/// Input for the `rank_reasoning_paths` operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankReasoningPathsInput {
    /// Structured problem description.
    #[serde(default)]
    pub problem: JsonMap,
    /// Candidate paths as sequences of step descriptions.
    #[serde(default)]
    pub candidate_paths: Option<Vec<Vec<String>>>,
    /// Ranking objective.
    #[serde(default)]
    pub objective: RankingObjective,
    /// Maximum number of paths to return (1..=20).
    #[serde(default = "default_max_paths")]
    pub max_paths: u8,
}

fn default_max_paths() -> u8 {
    5
}

impl Default for RankReasoningPathsInput {
    fn default() -> Self {
        Self {
            problem: JsonMap::new(),
            candidate_paths: None,
            objective: RankingObjective::default(),
            max_paths: default_max_paths(),
        }
    }
}

/// Canonical operator names, in registry order.
pub const OPERATOR_NAMES: [&str; 11] = [
    "analyze_structure",
    "search_representations",
    "discover_invariants",
    "transfer_analogy",
    "find_recursive_structure",
    "attack_conjecture",
    "abstract_problem",
    "refine_abstraction",
    "experiment",
    "generate_intermediate_lemmas",
    "rank_reasoning_paths",
];

/// Common contract implemented by every operator input DTO.
pub trait OperatorInput {
    /// Canonical operator name used by the registry and API.
    const OPERATOR_NAME: &'static str;

    /// Validate DTO-specific numeric bounds.
    fn validate(&self) -> Result<(), MathMindError> {
        Ok(())
    }
}

impl OperatorInput for AnalyzeStructureInput {
    const OPERATOR_NAME: &'static str = "analyze_structure";
}

impl OperatorInput for SearchRepresentationsInput {
    const OPERATOR_NAME: &'static str = "search_representations";

    fn validate(&self) -> Result<(), MathMindError> {
        validate_int("max_depth", u64::from(self.max_depth), 1, 6)
    }
}

impl OperatorInput for DiscoverInvariantsInput {
    const OPERATOR_NAME: &'static str = "discover_invariants";

    fn validate(&self) -> Result<(), MathMindError> {
        validate_int("max_degree", u64::from(self.max_degree), 1, 4)?;
        if let Some(modulus) = self.modulus {
            validate_int("modulus", u64::from(modulus), 2, 10_007)?;
        }
        Ok(())
    }
}

impl OperatorInput for TransferAnalogyInput {
    const OPERATOR_NAME: &'static str = "transfer_analogy";
}

impl OperatorInput for FindRecursiveStructureInput {
    const OPERATOR_NAME: &'static str = "find_recursive_structure";

    fn validate(&self) -> Result<(), MathMindError> {
        validate_int("max_order", u64::from(self.max_order), 1, 20)
    }
}

impl OperatorInput for AttackConjectureInput {
    const OPERATOR_NAME: &'static str = "attack_conjecture";

    fn validate(&self) -> Result<(), MathMindError> {
        validate_int("search_bound", u64::from(self.search_bound), 1, 500)?;
        validate_int("trials", u64::from(self.trials), 1, 50_000)
    }
}

impl OperatorInput for AbstractProblemInput {
    const OPERATOR_NAME: &'static str = "abstract_problem";
}

impl OperatorInput for RefineAbstractionInput {
    const OPERATOR_NAME: &'static str = "refine_abstraction";
}

impl OperatorInput for ExperimentInput {
    const OPERATOR_NAME: &'static str = "experiment";

    fn validate(&self) -> Result<(), MathMindError> {
        validate_int("trials", u64::from(self.trials), 1, 50_000)
    }
}

impl OperatorInput for GenerateIntermediateLemmasInput {
    const OPERATOR_NAME: &'static str = "generate_intermediate_lemmas";

    fn validate(&self) -> Result<(), MathMindError> {
        validate_int("max_lemmas", u64::from(self.max_lemmas), 1, 20)
    }
}

impl OperatorInput for RankReasoningPathsInput {
    const OPERATOR_NAME: &'static str = "rank_reasoning_paths";

    fn validate(&self) -> Result<(), MathMindError> {
        validate_int("max_paths", u64::from(self.max_paths), 1, 20)
    }
}

// ---------------------------------------------------------------------------
// Knowledge, verification & orchestration DTOs
// ---------------------------------------------------------------------------

/// Dependency edge supplied when creating a knowledge item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DependencyEdgeInput {
    /// Identifier of the target knowledge item.
    pub target_id: String,
    /// Typed relation to the target.
    pub relation_type: RelationType,
    /// Edge metadata.
    #[serde(default)]
    pub metadata: JsonMap,
}

/// Duplicate-handling policy for knowledge insertion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicatePolicy {
    /// Return the already stored item.
    #[default]
    ReturnExisting,
    /// Store the new item as a new version.
    CreateVersion,
    /// Fail with a duplicate error.
    Error,
}

/// Request to persist a knowledge item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeCreateRequest {
    /// Title.
    pub title: String,
    /// Mathematical domain.
    pub domain: String,
    /// Target epistemic tier.
    pub tier: KnowledgeTier,
    /// Verification status of the item.
    pub verification_status: VerificationStatus,
    /// Statement text.
    pub statement_text: String,
    /// Canonical form, when known.
    #[serde(default)]
    pub canonical_form: Option<String>,
    /// Structural fingerprint, when precomputed.
    #[serde(default)]
    pub structural_fingerprint: Option<String>,
    /// Open payload.
    #[serde(default)]
    pub payload: JsonMap,
    /// Reproducibility record.
    pub reproducibility: ReproducibilityMetadata,
    /// Verification artifact backing the item.
    #[serde(default)]
    pub verification_artifact_id: Option<String>,
    /// Dependency edges to existing items.
    #[serde(default)]
    pub dependencies: Vec<DependencyEdgeInput>,
    /// Duplicate-handling policy.
    #[serde(default)]
    pub on_duplicate: DuplicatePolicy,
}

impl KnowledgeCreateRequest {
    /// Enforce the anti-conflation invariant: the verification status must be
    /// permitted in the requested tier.
    pub fn validate(&self) -> Result<(), MathMindError> {
        if self.tier.is_compatible_with(self.verification_status) {
            Ok(())
        } else {
            Err(MathMindError::tier_promotion(format!(
                "verification status {} is not permitted in tier {}",
                self.verification_status, self.tier
            ))
            .with_detail("tier", self.tier.as_str())
            .with_detail("verification_status", self.verification_status.as_str()))
        }
    }
}

/// Fully materialized knowledge item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeItemDTO {
    /// Stable identifier.
    pub id: String,
    /// Title.
    pub title: String,
    /// Mathematical domain.
    pub domain: String,
    /// Epistemic tier.
    pub tier: KnowledgeTier,
    /// Verification status.
    pub verification_status: VerificationStatus,
    /// Statement text.
    pub statement_text: String,
    /// Canonical form.
    pub canonical_form: String,
    /// Structural fingerprint.
    pub structural_fingerprint: String,
    /// Open payload.
    #[serde(default)]
    pub payload: JsonMap,
    /// Reproducibility record.
    pub reproducibility: ReproducibilityMetadata,
    /// Verification artifact backing the item.
    #[serde(default)]
    pub verification_artifact_id: Option<String>,
    /// Version number.
    #[serde(default = "default_version")]
    pub version: u64,
    /// Parent version, when this is a revision.
    #[serde(default)]
    pub parent_version_id: Option<String>,
    /// Creation timestamp.
    pub created_at: String,
    /// Last-update timestamp.
    pub updated_at: String,
}

fn default_version() -> u64 {
    1
}

/// Lean verification request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LeanVerifyRequest {
    /// Complete Lean source containing the theorem.
    pub lean_source: String,
    /// Fully qualified theorem name to verify.
    pub theorem_name: String,
    /// Statement the theorem is expected to prove.
    pub expected_statement: String,
    /// Knowledge item this verification belongs to.
    #[serde(default)]
    pub knowledge_item_id: Option<String>,
    /// Verification timeout in seconds (0.5 exclusive, 120 inclusive).
    #[serde(default = "default_timeout_s")]
    pub timeout_s: f64,
}

fn default_timeout_s() -> f64 {
    30.0
}

impl LeanVerifyRequest {
    /// Validate the timeout bound.
    pub fn validate(&self) -> Result<(), MathMindError> {
        validate_f64("timeout_s", self.timeout_s, 0.5, 120.0)
    }
}

/// Machine-checkable record of a Lean verification run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerificationArtifactDTO {
    /// Stable identifier.
    pub id: String,
    /// Knowledge item this artifact verifies.
    #[serde(default)]
    pub knowledge_item_id: Option<String>,
    /// Backend name (lean, ...).
    pub backend: String,
    /// Theorem name.
    pub theorem_name: String,
    /// Expected statement.
    pub expected_statement: String,
    /// Process exit code.
    pub exit_code: i32,
    /// Captured standard output.
    pub stdout: String,
    /// Captured standard error.
    pub stderr: String,
    /// Whether a `sorry` remained.
    pub has_sorry: bool,
    /// Forbidden constructs detected in the source.
    #[serde(default)]
    pub forbidden_constructs: Vec<String>,
    /// Axioms reported by Lean.
    #[serde(default)]
    pub axioms_used: Vec<String>,
    /// Axioms beyond the trusted kernel set.
    #[serde(default)]
    pub unintended_axioms: Vec<String>,
    /// Whether the proved statement matched the expected one.
    pub statement_matched: bool,
    /// Overall verification verdict.
    pub verified: bool,
    /// Environment snapshot.
    #[serde(default)]
    pub environment: JsonMap,
    /// Creation timestamp.
    pub created_at: String,
}

/// A weighted factor contributing to an operator-selection score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoreFactor {
    /// Factor name.
    pub factor: String,
    /// Raw value in [0, 1].
    pub value: f64,
    /// Weight applied to the value.
    pub weight: f64,
    /// Explanation for humans.
    pub explanation: String,
}

/// One executed step of an orchestration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrchestrationStep {
    /// Zero-based step index.
    pub step_index: u32,
    /// Operator executed.
    pub operator_name: String,
    /// Score factors behind the selection.
    pub rationale_breakdown: Vec<ScoreFactor>,
    /// Operator output.
    pub output: OperatorOutput,
}

/// Complete orchestration response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrchestrateResponse {
    /// Unique orchestration identifier.
    pub orchestration_id: String,
    /// Classified problem family.
    pub problem_class: ProblemClass,
    /// Executed steps.
    pub steps: Vec<OrchestrationStep>,
    /// Aggregate verification status.
    pub final_verification_status: VerificationStatus,
    /// Human-readable summary.
    pub summary: String,
    /// Recommended follow-up operations.
    #[serde(default)]
    pub suggested_next_operations: Vec<SuggestedOperation>,
    /// Reproducibility record.
    pub reproducibility: ReproducibilityMetadata,
    /// Resumable checkpoint of completed steps (Evolution Wave 3).
    /// `None` when no step completed. Passing it back via the next
    /// request's checkpoint resumes the loop without re-executing
    /// completed operator calls.
    #[serde(default)]
    pub checkpoint: Option<OrchestrationCheckpoint>,
}

/// Serializable snapshot of a partially completed orchestration.
///
/// `problem_fingerprint` binds the checkpoint to one problem/goal/seed
/// triple (SHA-256 of the canonical JSON of those fields); resuming
/// with a different problem is rejected rather than silently mixing
/// reasoning traces. Iteration/output-byte counters are cumulative
/// across resumes; the wall-time budget applies per invocation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrchestrationCheckpoint {
    /// Schema version of this checkpoint format.
    #[serde(default = "default_checkpoint_version")]
    pub version: u32,
    /// SHA-256 hex of canonical `(problem, goal, seed)` JSON.
    pub problem_fingerprint: String,
    /// Completed steps, in execution order.
    pub steps: Vec<OrchestrationStep>,
    /// `(operator_name, call_signature)` pairs already executed, so
    /// resumed runs never re-execute the same operator call.
    #[serde(default)]
    pub executed_signatures: Vec<(String, String)>,
    /// Cumulative operator iterations consumed before the checkpoint.
    #[serde(default)]
    pub iterations_used: u64,
    /// Cumulative serialized output bytes before the checkpoint.
    #[serde(default)]
    pub output_bytes_used: u64,
    /// Whether the producing run stopped on a cumulative budget cap.
    #[serde(default)]
    pub budget_exhausted: bool,
}

fn default_checkpoint_version() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample_environment() -> ExecutionEnvironment {
        ExecutionEnvironment {
            python_version: "3.12.0".to_owned(),
            platform: "windows-x86_64".to_owned(),
            sympy_version: "1.14.0".to_owned(),
            numpy_version: "2.0.0".to_owned(),
            scipy_version: "1.14.0".to_owned(),
            networkx_version: "3.3".to_owned(),
            lean_version: Some("4.9.0".to_owned()),
            mathlib_available: true,
            sandboxed: true,
        }
    }

    fn sample_reproducibility() -> ReproducibilityMetadata {
        ReproducibilityMetadata {
            input: json!({"expression": "x^2"}),
            algorithm: "analyze_structure".to_owned(),
            algorithm_version: "0.1.0".to_owned(),
            parameters: JsonMap::new(),
            random_seed: Some(20_261_215),
            output: json!({"ok": true}),
            execution_environment: sample_environment(),
            verification_status: VerificationStatus::Experimental,
            intermediate_artifacts: Vec::new(),
            timestamp: "2026-12-20T00:00:00Z".to_owned(),
            duration_ms: 1.5,
        }
    }

    fn sample_operator_output() -> OperatorOutput {
        serde_json::from_value(json!({
            "operation_id": "op-1",
            "operator_name": "analyze_structure",
            "input_summary": "x^2 + 1",
            "candidates": [{
                "id": "c-1",
                "title": "Square plus one",
                "domain": "algebra",
                "expression": "x^2 + 1",
                "canonical_form": "x**2 + 1",
                "score": 0.9,
                "verification_status": "CANDIDATE",
                "holding_conditions": ["x is real"],
                "formalizable_lean": null,
                "metadata": {"degree": 2}
            }],
            "mathematical_explanations": ["even polynomial"],
            "verification_status": "CANDIDATE",
            "evidence": [{
                "kind": "symbolic",
                "description": "degree check",
                "symbolic_check": true,
                "numerical_trials": 10,
                "counterexample": null,
                "data": {"degree": 2}
            }],
            "computational_cost": {
                "wall_ms": 1.0,
                "cpu_ms": 0.5,
                "iterations": 3,
                "memory_peak_mb": 0.1
            },
            "known_limitations": ["single variable only"],
            "reproducibility": sample_reproducibility(),
            "suggested_next_operations": [{
                "operator_name": "experiment",
                "reason": "sample more points",
                "suggested_parameters": {"trials": 50}
            }]
        }))
        .unwrap()
    }

    #[test]
    fn resource_budget_defaults_and_roundtrip() {
        let budget = ResourceBudget::default();
        assert_eq!(budget.max_wall_time_s, 15.0);
        assert_eq!(budget.max_cpu_time_s, 10.0);
        assert_eq!(budget.max_memory_mb, 1024);
        assert_eq!(budget.max_iterations, 5000);
        assert_eq!(budget.max_output_bytes, 262_144);
        budget.validate().unwrap();

        let decoded: ResourceBudget = serde_json::from_str("{}").unwrap();
        assert_eq!(decoded, budget);
        let encoded = serde_json::to_string(&budget).unwrap();
        assert_eq!(
            serde_json::from_str::<ResourceBudget>(&encoded).unwrap(),
            budget
        );
    }

    #[test]
    fn resource_budget_validation_rejects_out_of_range_values() {
        let cases = [
            ResourceBudget {
                max_wall_time_s: 0.0,
                ..Default::default()
            },
            ResourceBudget {
                max_wall_time_s: 120.5,
                ..Default::default()
            },
            ResourceBudget {
                max_cpu_time_s: 90.5,
                ..Default::default()
            },
            ResourceBudget {
                max_memory_mb: 31,
                ..Default::default()
            },
            ResourceBudget {
                max_iterations: 0,
                ..Default::default()
            },
            ResourceBudget {
                max_output_bytes: 1023,
                ..Default::default()
            },
            ResourceBudget {
                max_wall_time_s: f64::NAN,
                ..Default::default()
            },
        ];
        for budget in cases {
            let error = budget.validate().unwrap_err();
            assert_eq!(error.error_code(), "VALIDATION_ERROR");
            assert_eq!(error.http_status(), 422);
        }
        ResourceBudget {
            max_wall_time_s: 120.0,
            max_cpu_time_s: 90.0,
            max_memory_mb: 2048,
            max_iterations: 100_000,
            max_output_bytes: 10_485_760,
        }
        .validate()
        .unwrap();
    }

    #[test]
    fn operator_output_roundtrips() {
        let output = sample_operator_output();
        assert_eq!(output.candidates.len(), 1);
        assert_eq!(output.evidence.len(), 1);
        assert_eq!(output.suggested_next_operations.len(), 1);
        let encoded = serde_json::to_value(&output).unwrap();
        let decoded: OperatorOutput = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, output);
    }

    #[test]
    fn reproducibility_metadata_defaults_and_roundtrip() {
        let metadata = sample_reproducibility();
        let encoded = serde_json::to_value(&metadata).unwrap();
        assert_eq!(
            serde_json::from_value::<ReproducibilityMetadata>(encoded).unwrap(),
            metadata
        );

        let minimal = json!({
            "input": {},
            "algorithm": "a",
            "algorithm_version": "1",
            "execution_environment": sample_environment(),
            "verification_status": "EXPERIMENTAL",
            "timestamp": "now"
        });
        let decoded: ReproducibilityMetadata = serde_json::from_value(minimal).unwrap();
        assert_eq!(decoded.parameters, JsonMap::new());
        assert_eq!(decoded.random_seed, None);
        assert_eq!(decoded.output, json!({}));
        assert_eq!(decoded.duration_ms, 0.0);
        assert!(decoded.intermediate_artifacts.is_empty());
    }

    #[test]
    fn operator_inputs_fill_documented_defaults() {
        let analyze: AnalyzeStructureInput =
            serde_json::from_value(json!({"expression": "x + 1"})).unwrap();
        assert_eq!(analyze.domain, AnalyzeDomain::Auto);
        assert!(analyze.payload.is_empty());
        assert_eq!(analyze.compare_with, None);

        let search: SearchRepresentationsInput = serde_json::from_value(json!({})).unwrap();
        assert_eq!(search.domain, "auto");
        assert_eq!(search.max_depth, 2);
        assert!(search.target_forms.is_empty());

        let discover: DiscoverInvariantsInput = serde_json::from_value(json!({})).unwrap();
        assert_eq!(discover.system_type, InvariantSystemType::Transition);
        assert_eq!(discover.max_degree, 2);
        assert_eq!(discover.modulus, None);

        let analogy: TransferAnalogyInput = serde_json::from_value(json!({})).unwrap();
        assert!(analogy.source.is_empty());
        assert!(analogy.target.is_empty());
        assert_eq!(analogy.source_claim, None);

        let recursive: FindRecursiveStructureInput = serde_json::from_value(json!({})).unwrap();
        assert_eq!(recursive.max_order, 6);
        assert!(recursive.sequence.is_empty());

        let attack: AttackConjectureInput =
            serde_json::from_value(json!({"conjecture": "n^2 >= 0"})).unwrap();
        assert_eq!(attack.domain, ConjectureDomain::Integers);
        assert_eq!(attack.search_bound, 20);
        assert_eq!(attack.trials, 200);

        let abstracted: AbstractProblemInput = serde_json::from_value(json!({})).unwrap();
        assert!(abstracted.problem.is_empty());
        assert!(abstracted.target_structures.is_empty());

        let refined: RefineAbstractionInput =
            serde_json::from_value(json!({"current_abstraction": "groups"})).unwrap();
        assert_eq!(refined.current_abstraction, "groups");
        assert_eq!(refined.counterexample, None);

        let experiment: ExperimentInput =
            serde_json::from_value(json!({"expression": "x^2"})).unwrap();
        assert_eq!(experiment.experiment_type, ExperimentType::SymbolicSweep);
        assert_eq!(experiment.trials, 100);
        assert!(experiment.parameters.is_empty());

        let lemmas: GenerateIntermediateLemmasInput =
            serde_json::from_value(json!({"target_statement": "P -> Q"})).unwrap();
        assert_eq!(lemmas.domain, "algebra");
        assert_eq!(lemmas.max_lemmas, 6);

        let ranking: RankReasoningPathsInput = serde_json::from_value(json!({})).unwrap();
        assert_eq!(ranking.objective, RankingObjective::Balanced);
        assert_eq!(ranking.max_paths, 5);
        assert_eq!(ranking.candidate_paths, None);
    }

    #[test]
    fn discover_invariants_accepts_structured_payloads() {
        let input: DiscoverInvariantsInput = serde_json::from_value(json!({
            "system_type": "matrix",
            "matrix": [[1, 2.5, "3"], [4, 5, 6]],
            "edges": [[0, 1], [1, 2]],
            "max_degree": 3,
            "modulus": 7
        }))
        .unwrap();
        assert_eq!(input.system_type, InvariantSystemType::Matrix);
        let matrix = input.matrix.as_ref().unwrap();
        assert_eq!(matrix[0][0], ScalarValue::Integer(1));
        assert_eq!(matrix[0][1], ScalarValue::Float(2.5));
        assert_eq!(matrix[0][2], ScalarValue::Text("3".to_owned()));
        assert_eq!(input.edges, Some(vec![(0, 1), (1, 2)]));
        assert!(input.validate().is_ok());
    }

    #[test]
    fn operator_registry_covers_all_eleven_operators() {
        let names = [
            AnalyzeStructureInput::OPERATOR_NAME,
            SearchRepresentationsInput::OPERATOR_NAME,
            DiscoverInvariantsInput::OPERATOR_NAME,
            TransferAnalogyInput::OPERATOR_NAME,
            FindRecursiveStructureInput::OPERATOR_NAME,
            AttackConjectureInput::OPERATOR_NAME,
            AbstractProblemInput::OPERATOR_NAME,
            RefineAbstractionInput::OPERATOR_NAME,
            ExperimentInput::OPERATOR_NAME,
            GenerateIntermediateLemmasInput::OPERATOR_NAME,
            RankReasoningPathsInput::OPERATOR_NAME,
        ];
        assert_eq!(names, OPERATOR_NAMES);
        let unique: std::collections::BTreeSet<&str> = names.iter().copied().collect();
        assert_eq!(unique.len(), OPERATOR_NAMES.len());
    }

    #[test]
    fn operator_input_validation_enforces_bounds() {
        assert!(
            SearchRepresentationsInput {
                max_depth: 1,
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
        assert!(
            SearchRepresentationsInput {
                max_depth: 0,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            SearchRepresentationsInput {
                max_depth: 7,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            DiscoverInvariantsInput {
                modulus: Some(2),
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
        assert!(
            DiscoverInvariantsInput {
                modulus: Some(1),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            DiscoverInvariantsInput {
                max_degree: 5,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            FindRecursiveStructureInput {
                max_order: 0,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            AttackConjectureInput {
                trials: 50_001,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            ExperimentInput {
                trials: 0,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            GenerateIntermediateLemmasInput {
                max_lemmas: 21,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            RankReasoningPathsInput {
                max_paths: 21,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(AnalyzeStructureInput::default().validate().is_ok());
    }

    #[test]
    fn schema_literal_enums_use_python_wire_values() {
        assert_eq!(
            serde_json::to_value(AnalyzeDomain::SetRelation).unwrap(),
            json!("set_relation")
        );
        assert_eq!(
            serde_json::to_value(InvariantSystemType::Transition).unwrap(),
            json!("transition")
        );
        assert_eq!(
            serde_json::to_value(ConjectureDomain::Reals).unwrap(),
            json!("reals")
        );
        assert_eq!(
            serde_json::to_value(ExperimentType::MonteCarlo).unwrap(),
            json!("monte_carlo")
        );
        assert_eq!(
            serde_json::to_value(RankingObjective::VerificationYield).unwrap(),
            json!("verification_yield")
        );
        assert_eq!(
            serde_json::to_value(DuplicatePolicy::Error).unwrap(),
            json!("error")
        );
        assert_eq!(AnalyzeDomain::default(), AnalyzeDomain::Auto);
        assert_eq!(ExperimentType::default(), ExperimentType::SymbolicSweep);
    }

    #[test]
    fn scalar_and_parameter_values_are_untagged() {
        assert_eq!(
            serde_json::from_value::<ScalarValue>(json!(7)).unwrap(),
            ScalarValue::Integer(7)
        );
        assert_eq!(
            serde_json::from_value::<ScalarValue>(json!(2.5)).unwrap(),
            ScalarValue::Float(2.5)
        );
        assert_eq!(
            serde_json::from_value::<ScalarValue>(json!("x")).unwrap(),
            ScalarValue::Text("x".to_owned())
        );
        let list: ParameterValues = serde_json::from_value(json!([1, 2, 3])).unwrap();
        assert_eq!(
            list,
            ParameterValues::List(vec![json!(1), json!(2), json!(3)])
        );
        let map: ParameterValues = serde_json::from_value(json!({"a": 1})).unwrap();
        assert!(matches!(map, ParameterValues::Map(_)));
    }

    #[test]
    fn knowledge_create_request_roundtrips_and_enforces_tiers() {
        let request = KnowledgeCreateRequest {
            title: "Pythagorean identity".to_owned(),
            domain: "algebra".to_owned(),
            tier: KnowledgeTier::VerifiedKnowledge,
            verification_status: VerificationStatus::Verified,
            statement_text: "sin(x)^2 + cos(x)^2 = 1".to_owned(),
            canonical_form: Some("sin(x)^2 + cos(x)^2".to_owned()),
            structural_fingerprint: Some("abc".to_owned()),
            payload: JsonMap::new(),
            reproducibility: sample_reproducibility(),
            verification_artifact_id: Some("artifact-1".to_owned()),
            dependencies: vec![DependencyEdgeInput {
                target_id: "k-0".to_owned(),
                relation_type: RelationType::DerivedFrom,
                metadata: JsonMap::new(),
            }],
            on_duplicate: DuplicatePolicy::CreateVersion,
        };
        request.validate().unwrap();
        let encoded = serde_json::to_value(&request).unwrap();
        assert_eq!(encoded["tier"], json!("VERIFIED_KNOWLEDGE"));
        assert_eq!(
            encoded["dependencies"][0]["relation_type"],
            json!("DERIVED_FROM")
        );
        assert_eq!(encoded["on_duplicate"], json!("create_version"));
        let decoded: KnowledgeCreateRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, request);

        let conflicting = KnowledgeCreateRequest {
            verification_status: VerificationStatus::Candidate,
            ..request
        };
        let error = conflicting.validate().unwrap_err();
        assert_eq!(error.error_code(), "TIER_PROMOTION_ERROR");
        assert_eq!(error.http_status(), 422);
        assert_eq!(error.detail("tier"), Some(&json!("VERIFIED_KNOWLEDGE")));
    }

    #[test]
    fn knowledge_item_roundtrips_with_defaults() {
        let item = KnowledgeItemDTO {
            id: "k-1".to_owned(),
            title: "title".to_owned(),
            domain: "algebra".to_owned(),
            tier: KnowledgeTier::CandidateKnowledge,
            verification_status: VerificationStatus::Candidate,
            statement_text: "x + 1 = 1 + x".to_owned(),
            canonical_form: "x + 1".to_owned(),
            structural_fingerprint: "deadbeef".to_owned(),
            payload: JsonMap::new(),
            reproducibility: sample_reproducibility(),
            verification_artifact_id: None,
            version: 1,
            parent_version_id: None,
            created_at: "2026-12-20T00:00:00Z".to_owned(),
            updated_at: "2026-12-20T00:00:00Z".to_owned(),
        };
        let mut encoded = serde_json::to_value(&item).unwrap();
        assert_eq!(
            serde_json::from_value::<KnowledgeItemDTO>(encoded.clone()).unwrap(),
            item
        );
        encoded.as_object_mut().unwrap().remove("version");
        let decoded: KnowledgeItemDTO = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.version, 1);
    }

    #[test]
    fn verification_artifact_roundtrips() {
        let artifact = VerificationArtifactDTO {
            id: "artifact-1".to_owned(),
            knowledge_item_id: Some("k-1".to_owned()),
            backend: "lean".to_owned(),
            theorem_name: "MathMind.theorem_1".to_owned(),
            expected_statement: "forall n : Nat, n + 0 = n".to_owned(),
            exit_code: 0,
            stdout: "ok".to_owned(),
            stderr: String::new(),
            has_sorry: false,
            forbidden_constructs: Vec::new(),
            axioms_used: vec!["propext".to_owned()],
            unintended_axioms: Vec::new(),
            statement_matched: true,
            verified: true,
            environment: JsonMap::new(),
            created_at: "2026-12-20T00:00:00Z".to_owned(),
        };
        let encoded = serde_json::to_value(&artifact).unwrap();
        let decoded: VerificationArtifactDTO = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, artifact);
        assert!(decoded.verified);
        assert!(!decoded.has_sorry);
    }

    #[test]
    fn lean_verify_request_defaults_and_validation() {
        let request: LeanVerifyRequest = serde_json::from_value(json!({
            "lean_source": "theorem t : True := trivial",
            "theorem_name": "t",
            "expected_statement": "True"
        }))
        .unwrap();
        assert_eq!(request.timeout_s, 30.0);
        assert_eq!(request.knowledge_item_id, None);
        request.validate().unwrap();

        for timeout in [0.5, 0.0, -1.0, 120.5, f64::NAN] {
            let invalid = LeanVerifyRequest {
                timeout_s: timeout,
                ..request.clone()
            };
            assert!(invalid.validate().is_err(), "timeout {timeout}");
        }
        let valid = LeanVerifyRequest {
            timeout_s: 120.0,
            ..request
        };
        valid.validate().unwrap();

        assert!(serde_json::from_value::<LeanVerifyRequest>(json!({"lean_source": "s"})).is_err());
    }

    #[test]
    fn orchestrate_response_roundtrips() {
        let response = OrchestrateResponse {
            orchestration_id: "orch-1".to_owned(),
            problem_class: ProblemClass::PolynomialAlgebra,
            steps: vec![OrchestrationStep {
                step_index: 0,
                operator_name: "analyze_structure".to_owned(),
                rationale_breakdown: vec![ScoreFactor {
                    factor: "domain".to_owned(),
                    value: 0.9,
                    weight: 0.4,
                    explanation: "domain match".to_owned(),
                }],
                output: sample_operator_output(),
            }],
            final_verification_status: VerificationStatus::Candidate,
            summary: "done".to_owned(),
            suggested_next_operations: vec![SuggestedOperation {
                operator_name: "experiment".to_owned(),
                reason: "check".to_owned(),
                suggested_parameters: JsonMap::new(),
            }],
            reproducibility: sample_reproducibility(),
            checkpoint: None,
        };
        let encoded = serde_json::to_value(&response).unwrap();
        assert_eq!(encoded["problem_class"], json!("polynomial_algebra"));
        let decoded: OrchestrateResponse = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, response);
    }

    #[test]
    fn required_fields_are_not_silently_defaulted() {
        assert!(serde_json::from_value::<AttackConjectureInput>(json!({})).is_err());
        assert!(serde_json::from_value::<ExperimentInput>(json!({})).is_err());
        assert!(serde_json::from_value::<KnowledgeCreateRequest>(json!({})).is_err());
        assert!(serde_json::from_value::<VerificationStatus>(json!("BOGUS")).is_err());
        assert!(serde_json::from_value::<KnowledgeTier>(json!("verified")).is_err());
    }
}
