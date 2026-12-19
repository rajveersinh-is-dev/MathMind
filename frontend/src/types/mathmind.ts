/**
 * TypeScript data transfer objects matching frozen backend Pydantic v2 contracts
 * in backend/mathmind/core/enums.py and backend/mathmind/core/schemas.py.
 */

export type VerificationStatus =
  | "VERIFIED"
  | "CANDIDATE"
  | "EXPERIMENTAL"
  | "REFUTED"
  | "INCONCLUSIVE"
  | "ERROR";

export type KnowledgeTier =
  | "VERIFIED_KNOWLEDGE"
  | "CANDIDATE_KNOWLEDGE"
  | "EXPERIMENTAL_EVIDENCE"
  | "REJECTED_OR_INVALID_RESULTS";

export const VERIFICATION_STATUSES: readonly VerificationStatus[] = [
  "VERIFIED",
  "CANDIDATE",
  "EXPERIMENTAL",
  "REFUTED",
  "INCONCLUSIVE",
  "ERROR",
] as const;

export const KNOWLEDGE_TIERS: readonly KnowledgeTier[] = [
  "VERIFIED_KNOWLEDGE",
  "CANDIDATE_KNOWLEDGE",
  "EXPERIMENTAL_EVIDENCE",
  "REJECTED_OR_INVALID_RESULTS",
] as const;

export const TIER_ALLOWED_STATUSES: Record<
  KnowledgeTier,
  readonly VerificationStatus[]
> = {
  VERIFIED_KNOWLEDGE: ["VERIFIED"],
  CANDIDATE_KNOWLEDGE: ["CANDIDATE"],
  EXPERIMENTAL_EVIDENCE: ["EXPERIMENTAL", "INCONCLUSIVE"],
  REJECTED_OR_INVALID_RESULTS: ["REFUTED", "ERROR"],
};

export function isTierCompatibleWithStatus(
  tier: KnowledgeTier,
  status: VerificationStatus
): boolean {
  return TIER_ALLOWED_STATUSES[tier].includes(status);
}

// ---------------------------------------------------------------------------
// Environment, Reproducibility, Budget & Operator Outputs
// ---------------------------------------------------------------------------

export interface ExecutionEnvironment {
  python_version: string;
  platform: string;
  sympy_version: string;
  numpy_version: string;
  scipy_version: string;
  networkx_version: string;
  lean_version: string | null;
  mathlib_available: boolean;
  sandboxed: boolean;
}

export interface ReproducibilityMetadata {
  input: Record<string, unknown>;
  algorithm: string;
  algorithm_version: string;
  parameters: Record<string, unknown>;
  random_seed: number | null;
  output: Record<string, unknown>;
  execution_environment: ExecutionEnvironment;
  verification_status: VerificationStatus;
  intermediate_artifacts: Array<Record<string, unknown>>;
  timestamp: string;
  duration_ms: number;
}

export interface ResourceBudget {
  max_wall_time_s?: number;
  max_cpu_time_s?: number;
  max_memory_mb?: number;
  max_iterations?: number;
  max_output_bytes?: number;
}

export interface CandidateResult {
  id: string;
  title: string;
  domain: string;
  expression: string;
  canonical_form: string;
  score: number;
  verification_status: VerificationStatus;
  holding_conditions: string[];
  formalizable_lean: string | null;
  metadata: Record<string, unknown>;
}

export interface EvidenceItem {
  kind: string;
  description: string;
  symbolic_check: boolean | null;
  numerical_trials: number | null;
  counterexample: Record<string, unknown> | null;
  data: Record<string, unknown>;
}

export interface ComputationalCost {
  wall_ms: number;
  cpu_ms: number;
  iterations: number;
  memory_peak_mb: number;
}

export interface SuggestedOperation {
  operator_name: string;
  reason: string;
  suggested_parameters: Record<string, unknown>;
}

export interface OperatorOutput {
  operation_id: string;
  operator_name: string;
  input_summary: string;
  candidates: CandidateResult[];
  mathematical_explanations: string[];
  verification_status: VerificationStatus;
  evidence: EvidenceItem[];
  computational_cost: ComputationalCost;
  known_limitations: string[];
  reproducibility: ReproducibilityMetadata;
  suggested_next_operations: SuggestedOperation[];
}

// ---------------------------------------------------------------------------
// 11 Frozen Per-Operator Input Schemas
// ---------------------------------------------------------------------------

export type AnalyzeStructureDomain =
  | "auto"
  | "expression"
  | "equation"
  | "sequence"
  | "recurrence"
  | "matrix"
  | "graph"
  | "set_relation"
  | "combinatorics";

export interface AnalyzeStructureInput {
  expression?: string | null;
  domain?: AnalyzeStructureDomain;
  payload?: Record<string, unknown>;
  compare_with?: string | null;
}

export interface SearchRepresentationsInput {
  expression?: string | null;
  domain?: string;
  payload?: Record<string, unknown>;
  target_forms?: string[];
  max_depth?: number;
}

export type InvariantSystemType =
  | "recurrence"
  | "transition"
  | "matrix"
  | "graph"
  | "algebraic";

export interface DiscoverInvariantsInput {
  system_type?: InvariantSystemType;
  transitions?: Record<string, string>;
  initial_state?: Record<string, unknown>;
  matrix?: Array<Array<number | string>> | null;
  edges?: Array<[number, number]> | null;
  expression?: string | null;
  max_degree?: number;
  modulus?: number | null;
}

export interface TransferAnalogyInput {
  source: Record<string, unknown>;
  target: Record<string, unknown>;
  source_claim?: string | null;
}

export interface FindRecursiveStructureInput {
  sequence?: Array<number | string>;
  expression?: string | null;
  matrix?: Array<Array<number | string>> | null;
  max_order?: number;
}

export type ConjectureDomain =
  | "integers"
  | "naturals"
  | "reals"
  | "algebra"
  | "graph"
  | "matrix";

export interface AttackConjectureInput {
  conjecture: string;
  domain?: ConjectureDomain;
  variables?: string[];
  assumptions?: string[];
  search_bound?: number;
  trials?: number;
}

export interface AbstractProblemInput {
  problem: Record<string, unknown>;
  target_structures?: string[];
}

export interface RefineAbstractionInput {
  problem: Record<string, unknown>;
  current_abstraction: string;
  counterexample?: Record<string, unknown> | null;
  required_properties?: string[];
}

export type ExperimentType =
  | "symbolic_sweep"
  | "numerical_eval"
  | "monte_carlo"
  | "bounded_exhaustive"
  | "asymptotic_scaling";

export interface ExperimentInput {
  experiment_type?: ExperimentType;
  expression: string;
  parameters?: Record<string, unknown[] | Record<string, unknown>>;
  predicate?: string | null;
  trials?: number;
}

export interface GenerateIntermediateLemmasInput {
  target_statement: string;
  domain?: string;
  assumptions?: string[];
  max_lemmas?: number;
}

export type PathObjective =
  | "accuracy"
  | "verification_yield"
  | "low_cost"
  | "balanced";

export interface RankReasoningPathsInput {
  problem: Record<string, unknown>;
  candidate_paths?: string[][] | null;
  objective?: PathObjective;
  max_paths?: number;
}

export type OperatorName =
  | "analyze_structure"
  | "search_representations"
  | "discover_invariants"
  | "transfer_analogy"
  | "find_recursive_structure"
  | "attack_conjecture"
  | "abstract_problem"
  | "refine_abstraction"
  | "experiment"
  | "generate_intermediate_lemmas"
  | "rank_reasoning_paths";

export interface OperatorInvokeRequest<TInput = Record<string, unknown>> {
  input: TInput;
  budget?: ResourceBudget;
  async_mode?: boolean;
  seed?: number | null;
}

export interface OperatorDescriptor {
  name: string;
  description: string;
  input_schema: Record<string, unknown>;
}

export interface OperatorsListResponse {
  operators: OperatorDescriptor[];
}

// ---------------------------------------------------------------------------
// Async Jobs, Orchestrator, Health & Learning Telemetry DTOs
// ---------------------------------------------------------------------------

export type JobStatus =
  | "PENDING"
  | "RUNNING"
  | "COMPLETED"
  | "FAILED"
  | "CANCELLED";

export interface JobSubmittedResponse {
  job_id: string;
  kind: string;
  status: "PENDING" | "RUNNING";
  created_at: string;
  poll_url: string;
}

export interface JobStatusResponse {
  job_id: string;
  kind: string;
  status: JobStatus;
  progress: number;
  result: Record<string, unknown> | null;
  error: string | null;
  created_at: string;
  updated_at: string;
}

export interface ScoreFactor {
  factor: string;
  value: number;
  weight: number;
  explanation: string;
}

export interface OrchestrateRequest {
  problem: Record<string, unknown>;
  goal?: string | null;
  max_steps?: number;
  budget?: ResourceBudget;
  seed?: number | null;
  async_mode?: boolean;
}

export interface OrchestrationStep {
  step_index: number;
  operator_name: string;
  rationale_breakdown: ScoreFactor[];
  output: OperatorOutput;
}

export interface OrchestrateResponse {
  orchestration_id: string;
  problem_class: string;
  steps: OrchestrationStep[];
  final_verification_status: VerificationStatus;
  summary: string;
  suggested_next_operations: SuggestedOperation[];
  reproducibility: ReproducibilityMetadata;
}

export interface OperatorLearningStat {
  operator_name: string;
  problem_class: string;
  trials: number;
  successes: intLike;
  verified_yields: number;
  refutations: number;
  avg_duration_ms: number;
  avg_cost_score: number;
  success_rate: number;
  ucb_preview_score: number;
  last_updated: string;
}

type intLike = number;

export interface LearningTelemetryResponse {
  total_executions: number;
  stats: OperatorLearningStat[];
}

export interface MetricsResponse {
  knowledge_counts_by_tier: Record<KnowledgeTier, number>;
  job_counts_by_status: Record<string, number>;
  total_operator_executions: number;
  learning_stats: OperatorLearningStat[];
}

export interface HealthResponse {
  status: string;
  db_ok: boolean;
  lean_available: boolean;
  lean_version: string | null;
  mathlib_available: boolean;
  sandbox_ok: boolean;
}

// ---------------------------------------------------------------------------
// Persistent Knowledge System & Verification DTOs
// ---------------------------------------------------------------------------

export type DependencyRelationType =
  | "DEPENDS_ON"
  | "DERIVED_FROM"
  | "ANALOGOUS_TO"
  | "REFUTES"
  | "REFINES";

export interface DependencyEdgeInput {
  target_id: string;
  relation_type: DependencyRelationType;
  metadata?: Record<string, unknown>;
}

export interface KnowledgeCreateRequest {
  title: string;
  domain: string;
  tier: KnowledgeTier;
  verification_status: VerificationStatus;
  statement_text: string;
  canonical_form?: string | null;
  structural_fingerprint?: string | null;
  payload?: Record<string, unknown>;
  reproducibility: ReproducibilityMetadata;
  verification_artifact_id?: string | null;
  dependencies?: DependencyEdgeInput[];
  on_duplicate?: "return_existing" | "create_version" | "error";
}

export interface KnowledgeItemDTO {
  id: string;
  title: string;
  domain: string;
  tier: KnowledgeTier;
  verification_status: VerificationStatus;
  statement_text: string;
  canonical_form: string;
  structural_fingerprint: string;
  payload: Record<string, unknown>;
  reproducibility: ReproducibilityMetadata;
  verification_artifact_id: string | null;
  version: number;
  parent_version_id: string | null;
  created_at: string;
  updated_at: string;
}

export interface KnowledgeDependencyEdge {
  id: string;
  source_id: string;
  target_id: string;
  relation_type: string;
  metadata: Record<string, unknown>;
  created_at: string;
}

export interface KnowledgeGraphResponse {
  root_id: string;
  nodes: KnowledgeItemDTO[];
  edges: KnowledgeDependencyEdge[];
  ancestors: KnowledgeItemDTO[];
  descendants: KnowledgeItemDTO[];
}

export interface KnowledgeSearchRequest {
  query?: string | null;
  domain?: string | null;
  tier?: KnowledgeTier | null;
  verification_status?: VerificationStatus | null;
  structural_fingerprint?: string | null;
  features?: Record<string, number>;
  ast_tokens?: string[];
  limit?: number;
}

export interface KnowledgeSearchMatch {
  item: KnowledgeItemDTO;
  score: number;
  exact_fingerprint_match: boolean;
  cosine_similarity: number;
  jaccard_similarity: number;
  text_match_score: number;
}

export interface KnowledgeSearchResponse {
  total: number;
  results: KnowledgeSearchMatch[];
}

export interface LeanVerifyRequest {
  lean_source: string;
  theorem_name: string;
  expected_statement: string;
  knowledge_item_id?: string | null;
  timeout_s?: number;
}

export interface VerificationArtifactDTO {
  id: string;
  knowledge_item_id: string | null;
  backend: string;
  theorem_name: string;
  expected_statement: string;
  exit_code: number;
  stdout: string;
  stderr: string;
  has_sorry: boolean;
  forbidden_constructs: string[];
  axioms_used: string[];
  unintended_axioms: string[];
  statement_matched: boolean;
  verified: boolean;
  environment: Record<string, unknown>;
  created_at: string;
}

export interface KnowledgeExportBundle {
  bundle_version: string;
  exported_at: string;
  checksum_sha256: string;
  items: KnowledgeItemDTO[];
  dependencies: KnowledgeDependencyEdge[];
  verification_artifacts: VerificationArtifactDTO[];
}

export interface KnowledgeImportResponse {
  imported_count: number;
  skipped_count: number;
  downgraded_ids: string[];
  warnings: string[];
  imported_ids: string[];
}

// ---------------------------------------------------------------------------
// Experiments, Benchmarks & Demos DTOs
// ---------------------------------------------------------------------------

export interface ExperimentRecordDTO {
  id: string;
  experiment_type: string;
  expression: string;
  parameters: Record<string, unknown>;
  predicate: string | null;
  seed: number | null;
  verification_status: VerificationStatus;
  summary: Record<string, unknown>;
  reproducibility: ReproducibilityMetadata;
  created_at: string;
}

export interface BenchmarkDatasetSummary {
  dataset_id: string;
  name: string;
  description: string;
  task_count: number;
  domains: string[];
}

export type BenchmarkConfigId = "A" | "B" | "C";

export interface BenchmarkRunRequest {
  dataset_ids?: string[];
  configurations?: BenchmarkConfigId[];
  include_ablations?: boolean;
  seed?: number;
  max_tasks?: number | null;
}

export interface BenchmarkReportDTO {
  report_id: string;
  created_at: string;
  seed: number;
  datasets: string[];
  configurations: string[];
  summary_metrics: Record<string, unknown>;
  ablation_metrics: Record<string, unknown>;
  failure_analysis: Array<Record<string, unknown>>;
  task_results: Array<Record<string, unknown>>;
  environment: ExecutionEnvironment;
  notes: string[];
}

export interface DemoDescriptor {
  demo_id: string;
  title: string;
  description: string;
  operators_used: string[];
}

export interface DemoRunResultDTO {
  demo_id: string;
  title: string;
  success: boolean;
  summary: string;
  verification_status: VerificationStatus;
  duration_ms: number;
  outputs: Record<string, unknown>;
  artifacts: Array<Record<string, unknown>>;
}

// ---------------------------------------------------------------------------
// Navigation & Shared UI State Types
// ---------------------------------------------------------------------------

export type ViewId =
  | "dashboard"
  | "problem-explorer"
  | "invariant-explorer"
  | "analogy-explorer"
  | "conjecture-laboratory"
  | "experiment-laboratory"
  | "knowledge-graph"
  | "agent-playground"
  | "verification-center"
  | "benchmark-center";

export interface LeanPrefillPayload {
  lean_source: string;
  theorem_name: string;
  expected_statement: string;
  knowledge_item_id?: string | null;
}

export function isJobSubmittedResponse(
  val: OperatorOutput | OrchestrateResponse | JobSubmittedResponse
): val is JobSubmittedResponse {
  return "job_id" in val && "poll_url" in val;
}
