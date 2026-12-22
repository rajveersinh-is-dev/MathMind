"""Frozen Pydantic v2 data transfer objects and operator contracts for MathMind."""

from __future__ import annotations

from typing import Any, Literal

from pydantic import BaseModel, ConfigDict, Field

from mathmind.core.enums import KnowledgeTier, VerificationStatus


class FrozenModel(BaseModel):
    """Base model with frozen instances for stable API and cross-layer contracts."""

    model_config = ConfigDict(frozen=True)


# ---------------------------------------------------------------------------
# Environment, Reproducibility, Budget & Operator Outputs
# ---------------------------------------------------------------------------


class ExecutionEnvironment(FrozenModel):
    """Runtime environment snapshot captured for every significant computation."""

    python_version: str
    platform: str
    sympy_version: str
    numpy_version: str
    scipy_version: str
    networkx_version: str
    lean_version: str | None = None
    mathlib_available: bool = False
    sandboxed: bool = False


class ReproducibilityMetadata(FrozenModel):
    """Full reproducibility record attached to computations and stored knowledge."""

    input: dict[str, Any]
    algorithm: str
    algorithm_version: str
    parameters: dict[str, Any] = Field(default_factory=dict)
    random_seed: int | None = None
    output: dict[str, Any] = Field(default_factory=dict)
    execution_environment: ExecutionEnvironment
    verification_status: VerificationStatus
    intermediate_artifacts: list[dict[str, Any]] = Field(default_factory=list)
    timestamp: str
    duration_ms: float = 0.0


class ResourceBudget(FrozenModel):
    """Resource limits enforced on every operator and orchestrator execution."""

    max_wall_time_s: float = Field(default=15.0, gt=0.0, le=120.0)
    max_cpu_time_s: float = Field(default=10.0, gt=0.0, le=90.0)
    max_memory_mb: int = Field(default=1024, ge=32, le=2048)
    max_iterations: int = Field(default=5000, ge=1, le=100000)
    max_output_bytes: int = Field(default=262144, ge=1024, le=10485760)


class CandidateResult(FrozenModel):
    """A single mathematical candidate produced by an operator or engine."""

    id: str
    title: str
    domain: str
    expression: str
    canonical_form: str
    score: float
    verification_status: VerificationStatus
    holding_conditions: list[str] = Field(default_factory=list)
    formalizable_lean: str | None = None
    metadata: dict[str, Any] = Field(default_factory=dict)


class EvidenceItem(FrozenModel):
    """Supporting or refuting computational evidence."""

    kind: str
    description: str
    symbolic_check: bool | None = None
    numerical_trials: int | None = None
    counterexample: dict[str, Any] | None = None
    data: dict[str, Any] = Field(default_factory=dict)


class ComputationalCost(FrozenModel):
    """Measured computational cost of an execution."""

    wall_ms: float
    cpu_ms: float
    iterations: int = 0
    memory_peak_mb: float = 0.0


class SuggestedOperation(FrozenModel):
    """Actionable follow-up operator recommendation."""

    operator_name: str
    reason: str
    suggested_parameters: dict[str, Any] = Field(default_factory=dict)


class OperatorOutput(FrozenModel):
    """Standardized output contract returned by all 11 reasoning operators."""

    operation_id: str
    operator_name: str
    input_summary: str
    candidates: list[CandidateResult] = Field(default_factory=list)
    mathematical_explanations: list[str] = Field(default_factory=list)
    verification_status: VerificationStatus
    evidence: list[EvidenceItem] = Field(default_factory=list)
    computational_cost: ComputationalCost
    known_limitations: list[str] = Field(default_factory=list)
    reproducibility: ReproducibilityMetadata
    suggested_next_operations: list[SuggestedOperation] = Field(default_factory=list)


# ---------------------------------------------------------------------------
# 11 Frozen Per-Operator Input Schemas
# ---------------------------------------------------------------------------


class AnalyzeStructureInput(FrozenModel):
    expression: str | None = Field(default=None, max_length=65536)
    domain: Literal[
        "auto",
        "expression",
        "equation",
        "sequence",
        "recurrence",
        "matrix",
        "graph",
        "set_relation",
        "combinatorics",
    ] = "auto"
    payload: dict[str, Any] = Field(default_factory=dict, max_length=256)
    compare_with: str | None = Field(default=None, max_length=65536)


class SearchRepresentationsInput(FrozenModel):
    expression: str | None = Field(default=None, max_length=65536)
    domain: str = Field(default="auto", max_length=64)
    payload: dict[str, Any] = Field(default_factory=dict, max_length=256)
    target_forms: list[str] = Field(default_factory=list, max_length=64)
    max_depth: int = Field(default=2, ge=1, le=6)


class DiscoverInvariantsInput(FrozenModel):
    system_type: Literal["recurrence", "transition", "matrix", "graph", "algebraic"] = (
        "transition"
    )
    transitions: dict[str, str] = Field(default_factory=dict, max_length=1024)
    initial_state: dict[str, Any] = Field(default_factory=dict, max_length=256)
    matrix: list[list[float | int | str]] | None = Field(default=None, max_length=256)
    edges: list[tuple[int, int]] | None = Field(default=None, max_length=4096)
    expression: str | None = Field(default=None, max_length=65536)
    max_degree: int = Field(default=2, ge=1, le=4)
    modulus: int | None = Field(default=None, ge=2, le=10007)


class TransferAnalogyInput(FrozenModel):
    source: dict[str, Any] = Field(max_length=256)
    target: dict[str, Any] = Field(max_length=256)
    source_claim: str | None = Field(default=None, max_length=65536)


class FindRecursiveStructureInput(FrozenModel):
    sequence: list[int | float | str] = Field(default_factory=list, max_length=10000)
    expression: str | None = Field(default=None, max_length=65536)
    matrix: list[list[float | int | str]] | None = Field(default=None, max_length=256)
    max_order: int = Field(default=6, ge=1, le=20)


class AttackConjectureInput(FrozenModel):
    conjecture: str = Field(max_length=65536)
    domain: Literal["integers", "naturals", "reals", "algebra", "graph", "matrix"] = (
        "integers"
    )
    variables: list[str] = Field(default_factory=list, max_length=256)
    assumptions: list[str] = Field(default_factory=list, max_length=256)
    search_bound: int = Field(default=20, ge=1, le=500)
    trials: int = Field(default=200, ge=1, le=50000)


class AbstractProblemInput(FrozenModel):
    problem: dict[str, Any] = Field(max_length=256)
    target_structures: list[str] = Field(default_factory=list, max_length=64)


class RefineAbstractionInput(FrozenModel):
    problem: dict[str, Any] = Field(max_length=256)
    current_abstraction: str = Field(max_length=65536)
    counterexample: dict[str, Any] | None = Field(default=None, max_length=256)
    required_properties: list[str] = Field(default_factory=list, max_length=256)


class ExperimentInput(FrozenModel):
    experiment_type: Literal[
        "symbolic_sweep",
        "numerical_eval",
        "monte_carlo",
        "bounded_exhaustive",
        "asymptotic_scaling",
    ] = "symbolic_sweep"
    expression: str = Field(max_length=65536)
    parameters: dict[str, list[Any] | dict[str, Any]] = Field(
        default_factory=dict, max_length=256
    )
    predicate: str | None = Field(default=None, max_length=65536)
    trials: int = Field(default=100, ge=1, le=50000)


class GenerateIntermediateLemmasInput(FrozenModel):
    target_statement: str = Field(max_length=65536)
    domain: str = Field(default="algebra", max_length=64)
    assumptions: list[str] = Field(default_factory=list, max_length=256)
    max_lemmas: int = Field(default=6, ge=1, le=20)


class RankReasoningPathsInput(FrozenModel):
    problem: dict[str, Any] = Field(max_length=256)
    candidate_paths: list[list[str]] | None = Field(default=None, max_length=64)
    objective: Literal["accuracy", "verification_yield", "low_cost", "balanced"] = (
        "balanced"
    )
    max_paths: int = Field(default=5, ge=1, le=20)


OPERATOR_INPUT_SCHEMAS: dict[str, type[BaseModel]] = {
    "analyze_structure": AnalyzeStructureInput,
    "search_representations": SearchRepresentationsInput,
    "discover_invariants": DiscoverInvariantsInput,
    "transfer_analogy": TransferAnalogyInput,
    "find_recursive_structure": FindRecursiveStructureInput,
    "attack_conjecture": AttackConjectureInput,
    "abstract_problem": AbstractProblemInput,
    "refine_abstraction": RefineAbstractionInput,
    "experiment": ExperimentInput,
    "generate_intermediate_lemmas": GenerateIntermediateLemmasInput,
    "rank_reasoning_paths": RankReasoningPathsInput,
}


class OperatorInvokeRequest(FrozenModel):
    """REST/service request envelope for invoking any reasoning operator."""

    input: dict[str, Any] = Field(max_length=256)
    budget: ResourceBudget = Field(default_factory=ResourceBudget)
    async_mode: bool = False
    seed: int | None = 20261215


# ---------------------------------------------------------------------------
# Async Jobs, Orchestrator & Learning Telemetry DTOs
# ---------------------------------------------------------------------------


class JobSubmittedResponse(FrozenModel):
    job_id: str
    kind: str
    status: Literal["PENDING", "RUNNING"]
    created_at: str
    poll_url: str


class JobStatusResponse(FrozenModel):
    job_id: str
    kind: str
    status: Literal["PENDING", "RUNNING", "COMPLETED", "FAILED", "CANCELLED"]
    progress: float = Field(default=0.0, ge=0.0, le=1.0)
    result: dict[str, Any] | None = None
    error: str | None = None
    created_at: str
    updated_at: str


class ScoreFactor(FrozenModel):
    factor: str
    value: float
    weight: float
    explanation: str


class OrchestrateRequest(FrozenModel):
    problem: dict[str, Any] = Field(max_length=256)
    goal: str | None = Field(default=None, max_length=65536)
    max_steps: int = Field(default=5, ge=1, le=15)
    budget: ResourceBudget = Field(default_factory=ResourceBudget)
    seed: int | None = 20261215
    async_mode: bool = False
    checkpoint: "OrchestrationCheckpoint | None" = None


class OrchestrationStep(FrozenModel):
    step_index: int
    operator_name: str
    rationale_breakdown: list[ScoreFactor]
    output: OperatorOutput


class OrchestrationCheckpoint(FrozenModel):
    """Serializable snapshot of a partially completed orchestration.

    ``problem_fingerprint`` binds the checkpoint to one
    ``(problem, goal, seed)`` triple; resuming a different problem is
    rejected. Iteration/output counters are cumulative across resumes;
    the wall-time budget applies per invocation. (Evolution Wave 3 —
    mirrors the Rust ``OrchestrationCheckpoint``.)
    """

    version: int = 1
    problem_fingerprint: str = Field(max_length=128)
    steps: list[OrchestrationStep] = Field(default_factory=list)
    executed_signatures: list[tuple[str, str]] = Field(default_factory=list)
    iterations_used: int = 0
    output_bytes_used: int = 0
    budget_exhausted: bool = False


class OrchestrateResponse(FrozenModel):
    orchestration_id: str
    problem_class: str
    steps: list[OrchestrationStep]
    final_verification_status: VerificationStatus
    summary: str
    suggested_next_operations: list[SuggestedOperation] = Field(default_factory=list)
    reproducibility: ReproducibilityMetadata
    checkpoint: OrchestrationCheckpoint | None = None


OrchestrateRequest.model_rebuild()


class OperatorLearningStat(FrozenModel):
    operator_name: str
    problem_class: str
    trials: int
    successes: int
    verified_yields: int
    refutations: int
    avg_duration_ms: float
    avg_cost_score: float
    success_rate: float
    ucb_preview_score: float
    last_updated: str


class LearningTelemetryResponse(FrozenModel):
    total_executions: int
    stats: list[OperatorLearningStat]


class MetricsResponse(FrozenModel):
    knowledge_counts_by_tier: dict[KnowledgeTier, int]
    job_counts_by_status: dict[str, int]
    total_operator_executions: int
    learning_stats: list[OperatorLearningStat]


# ---------------------------------------------------------------------------
# Persistent Knowledge System & Verification DTOs
# ---------------------------------------------------------------------------


class DependencyEdgeInput(FrozenModel):
    target_id: str = Field(max_length=64)
    relation_type: Literal[
        "DEPENDS_ON", "DERIVED_FROM", "ANALOGOUS_TO", "REFUTES", "REFINES"
    ]
    metadata: dict[str, Any] = Field(default_factory=dict)


class KnowledgeCreateRequest(FrozenModel):
    title: str = Field(max_length=256)
    domain: str = Field(max_length=64)
    tier: KnowledgeTier
    verification_status: VerificationStatus
    statement_text: str = Field(max_length=65536)
    canonical_form: str | None = Field(default=None, max_length=65536)
    structural_fingerprint: str | None = Field(default=None, max_length=128)
    payload: dict[str, Any] = Field(default_factory=dict, max_length=256)
    reproducibility: ReproducibilityMetadata
    verification_artifact_id: str | None = Field(default=None, max_length=64)
    dependencies: list[DependencyEdgeInput] = Field(default_factory=list, max_length=256)
    on_duplicate: Literal["return_existing", "create_version", "error"] = (
        "return_existing"
    )


class KnowledgeItemDTO(FrozenModel):
    id: str
    title: str
    domain: str
    tier: KnowledgeTier
    verification_status: VerificationStatus
    statement_text: str
    canonical_form: str
    structural_fingerprint: str
    payload: dict[str, Any] = Field(default_factory=dict)
    reproducibility: ReproducibilityMetadata
    verification_artifact_id: str | None = None
    version: int = 1
    parent_version_id: str | None = None
    created_at: str
    updated_at: str


class KnowledgeDependencyEdge(FrozenModel):
    id: str
    source_id: str
    target_id: str
    relation_type: str
    metadata: dict[str, Any] = Field(default_factory=dict)
    created_at: str


class KnowledgeGraphResponse(FrozenModel):
    root_id: str
    nodes: list[KnowledgeItemDTO]
    edges: list[KnowledgeDependencyEdge]
    ancestors: list[KnowledgeItemDTO] = Field(default_factory=list)
    descendants: list[KnowledgeItemDTO] = Field(default_factory=list)


class KnowledgeSearchRequest(FrozenModel):
    query: str | None = Field(default=None, max_length=65536)
    domain: str | None = Field(default=None, max_length=64)
    tier: KnowledgeTier | None = None
    verification_status: VerificationStatus | None = None
    structural_fingerprint: str | None = Field(default=None, max_length=128)
    features: dict[str, float] = Field(default_factory=dict, max_length=1024)
    ast_tokens: list[str] = Field(default_factory=list, max_length=1024)
    limit: int = Field(default=20, ge=1, le=200)


class KnowledgeSearchMatch(FrozenModel):
    item: KnowledgeItemDTO
    score: float
    exact_fingerprint_match: bool
    cosine_similarity: float
    jaccard_similarity: float
    text_match_score: float


class KnowledgeSearchResponse(FrozenModel):
    total: int
    results: list[KnowledgeSearchMatch]


class LeanVerifyRequest(FrozenModel):
    lean_source: str = Field(max_length=262144)
    theorem_name: str = Field(max_length=256)
    expected_statement: str = Field(max_length=16384)
    knowledge_item_id: str | None = Field(default=None, max_length=64)
    timeout_s: float = Field(default=30.0, gt=0.5, le=120.0)


class VerificationArtifactDTO(FrozenModel):
    id: str
    knowledge_item_id: str | None = None
    backend: str
    theorem_name: str
    expected_statement: str
    exit_code: int
    stdout: str
    stderr: str
    has_sorry: bool
    forbidden_constructs: list[str] = Field(default_factory=list)
    axioms_used: list[str] = Field(default_factory=list)
    unintended_axioms: list[str] = Field(default_factory=list)
    statement_matched: bool
    verified: bool
    environment: dict[str, Any] = Field(default_factory=dict)
    created_at: str


class KnowledgeExportBundle(FrozenModel):
    bundle_version: str = "1.0"
    exported_at: str
    checksum_sha256: str
    items: list[KnowledgeItemDTO] = Field(default_factory=list)
    dependencies: list[KnowledgeDependencyEdge] = Field(default_factory=list)
    verification_artifacts: list[VerificationArtifactDTO] = Field(default_factory=list)


class KnowledgeImportResponse(FrozenModel):
    imported_count: int
    skipped_count: int
    downgraded_ids: list[str] = Field(default_factory=list)
    warnings: list[str] = Field(default_factory=list)
    imported_ids: list[str] = Field(default_factory=list)


# ---------------------------------------------------------------------------
# Experiments, Benchmarks & Demos DTOs
# ---------------------------------------------------------------------------


class ExperimentRecordDTO(FrozenModel):
    id: str
    experiment_type: str
    expression: str
    parameters: dict[str, Any] = Field(default_factory=dict)
    predicate: str | None = None
    seed: int | None = None
    verification_status: VerificationStatus
    summary: dict[str, Any] = Field(default_factory=dict)
    reproducibility: ReproducibilityMetadata
    created_at: str


class BenchmarkDatasetSummary(FrozenModel):
    dataset_id: str
    name: str
    description: str
    task_count: int
    domains: list[str] = Field(default_factory=list)


class BenchmarkRunRequest(FrozenModel):
    dataset_ids: list[str] = Field(
        default_factory=lambda: ["public_core"], max_length=64
    )
    configurations: list[Literal["A", "B", "C"]] = Field(
        default_factory=lambda: ["A", "B", "C"], max_length=8
    )
    include_ablations: bool = False
    seed: int = 20261215
    max_tasks: int | None = Field(default=None, ge=1, le=500)


class BenchmarkReportDTO(FrozenModel):
    report_id: str
    created_at: str
    seed: int
    datasets: list[str]
    configurations: list[str]
    summary_metrics: dict[str, Any] = Field(default_factory=dict)
    ablation_metrics: dict[str, Any] = Field(default_factory=dict)
    failure_analysis: list[dict[str, Any]] = Field(default_factory=list)
    task_results: list[dict[str, Any]] = Field(default_factory=list)
    environment: ExecutionEnvironment
    notes: list[str] = Field(default_factory=list)


class DemoDescriptor(FrozenModel):
    demo_id: str
    title: str
    description: str
    operators_used: list[str] = Field(default_factory=list)


class DemoRunResultDTO(FrozenModel):
    demo_id: str
    title: str
    success: bool
    summary: str
    verification_status: VerificationStatus
    duration_ms: float
    outputs: dict[str, Any] = Field(default_factory=dict)
    artifacts: list[dict[str, Any]] = Field(default_factory=list)
