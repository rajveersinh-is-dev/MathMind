import type {
  ExecutionEnvironment,
  HealthResponse,
  KnowledgeItemDTO,
  MetricsResponse,
  OperatorOutput,
  ReproducibilityMetadata,
  VerificationArtifactDTO,
  VerificationStatus,
} from "../types/mathmind";

export const mockEnv: ExecutionEnvironment = {
  python_version: "3.15.2",
  platform: "Windows-11",
  sympy_version: "1.14.0",
  numpy_version: "2.5.5",
  scipy_version: "1.18.1",
  networkx_version: "3.7",
  lean_version: "Lean (version 4.37.0)",
  mathlib_available: false,
  sandboxed: true,
};

export function makeRepro(
  algorithm = "test_algo",
  status: VerificationStatus = "CANDIDATE"
): ReproducibilityMetadata {
  return {
    input: { expression: "x + 0" },
    algorithm,
    algorithm_version: "1.0.0",
    parameters: {},
    random_seed: 20261215,
    output: {},
    execution_environment: mockEnv,
    verification_status: status,
    intermediate_artifacts: [],
    timestamp: "2026-12-15T10:00:00Z",
    duration_ms: 12.4,
  };
}

export function makeOperatorOutput(
  operatorName: string,
  overrides: Partial<OperatorOutput> = {}
): OperatorOutput {
  return {
    operation_id: `op_${operatorName}_1`,
    operator_name: operatorName,
    input_summary: `Input for ${operatorName}`,
    candidates: [
      {
        id: "cand_1",
        title: "Candidate 1",
        domain: "algebra",
        expression: "x + y = const",
        canonical_form: "x + y - const",
        score: 0.95,
        verification_status: "CANDIDATE",
        holding_conditions: ["x >= 0"],
        formalizable_lean:
          "theorem inv_sum (n : Nat) : n + 0 = n := by\n  exact Nat.add_zero n",
        metadata: { relation_type: "EQUIVALENT" },
      },
    ],
    mathematical_explanations: ["Symbolic invariant verified across transitions."],
    verification_status: "CANDIDATE",
    evidence: [
      {
        kind: "symbolic_check",
        description: "Simplified difference equals 0",
        symbolic_check: true,
        numerical_trials: 25,
        counterexample: null,
        data: { edges: [{ source: "root", target: "cand_1", relation: "EQUIVALENT" }] },
      },
    ],
    computational_cost: {
      wall_ms: 14.2,
      cpu_ms: 11.0,
      iterations: 5,
      memory_peak_mb: 24.5,
    },
    known_limitations: [],
    reproducibility: makeRepro(operatorName, "CANDIDATE"),
    suggested_next_operations: [],
    ...overrides,
  };
}

export const mockHealth: HealthResponse = {
  status: "ok",
  db_ok: true,
  lean_available: true,
  lean_version: "Lean 4.37.0",
  mathlib_available: false,
  sandbox_ok: true,
};

export const mockMetrics: MetricsResponse = {
  knowledge_counts_by_tier: {
    VERIFIED_KNOWLEDGE: 2,
    CANDIDATE_KNOWLEDGE: 4,
    EXPERIMENTAL_EVIDENCE: 1,
    REJECTED_OR_INVALID_RESULTS: 1,
  },
  job_counts_by_status: {
    PENDING: 0,
    RUNNING: 0,
    COMPLETED: 3,
    FAILED: 0,
    CANCELLED: 0,
  },
  total_operator_executions: 12,
  learning_stats: [],
};

export const mockVerificationArtifact: VerificationArtifactDTO = {
  id: "va_123456",
  knowledge_item_id: null,
  backend: "lean4",
  theorem_name: "add_zero_right_check",
  expected_statement: "forall (n : Nat), n + 0 = n",
  exit_code: 0,
  stdout: "'add_zero_right_check' does not depend on any axioms",
  stderr: "",
  has_sorry: false,
  forbidden_constructs: [],
  axioms_used: [],
  unintended_axioms: [],
  statement_matched: true,
  verified: true,
  environment: { lean_version: "4.37.0" },
  created_at: "2026-12-15T10:05:00Z",
};

export const mockKnowledgeItem: KnowledgeItemDTO = {
  id: "ki_abc123",
  title: "Nat Add Zero Identity",
  domain: "naturals",
  tier: "VERIFIED_KNOWLEDGE",
  verification_status: "VERIFIED",
  statement_text: "For all n : Nat, n + 0 = n",
  canonical_form: "n + 0 = n",
  structural_fingerprint: "sha256_deadbeef",
  payload: {},
  reproducibility: makeRepro("lean_verify", "VERIFIED"),
  verification_artifact_id: "va_123456",
  version: 1,
  parent_version_id: null,
  created_at: "2026-12-15T10:05:00Z",
  updated_at: "2026-12-15T10:05:00Z",
};
