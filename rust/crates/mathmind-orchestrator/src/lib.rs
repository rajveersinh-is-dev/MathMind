//! MathMind orchestration layer.
//!
//! Deterministic problem classification, the eleven standardized reasoning
//! operators, an interpretable UCB1 learning layer backed by real SQLite
//! telemetry, and an adaptive multi-step reasoning engine that integrates
//! Knowledge Memory and Lean verification.
//!
//! The crate is the Rust port of `backend/mathmind/orchestrator/` plus the
//! operator registry from `backend/mathmind/operators/`. It never promotes a
//! result to `VERIFIED` on its own: only a passing Lean 4 kernel check can do
//! that, and experiments/bounded searches stay `EXPERIMENTAL`/`CANDIDATE`.

pub mod classifier;
pub mod engine;
pub mod error;
pub mod learning;
pub mod operators;

pub use classifier::{
    PROBLEM_CLASS_COUNT, PROBLEM_CLASSES, ProblemClassification, classify_problem, compatibility,
    domain_compatibility, extract_features, has_indexed_call, primary_expression,
};
pub use engine::{
    CancellableLeanVerifier, CombinedFindings, LeanBackendVerifier, MAX_GOAL_CHARS,
    MAX_ORCHESTRATION_STEPS, MAX_PROBLEM_KEYS, OrchestrateRequest, OrchestratorConfig,
    ReasoningOrchestrator, STANDARD_LEAN_AXIOMS, combine_candidate_status, combine_step_findings,
    combine_verification_status, explain_rationale, tier_for_status,
};
pub use error::{OrchestratorError, Result};
pub use learning::{
    BanditStrategy, DEFAULT_COST_WEIGHT, DEFAULT_DURATION_SCALE_MS, DEFAULT_EXPLORATION_C,
    ExecutionTelemetry, LearningLayer, LearningStatsMap, LearningTelemetry, OperatorLearningStat,
    OperatorStats, compute_cost_score, is_successful_outcome,
};
pub use operators::{
    DEFAULT_SEED, KnowledgeHit, OPERATOR_NAMES, OperatorCall, OperatorContext, OperatorKind,
    OperatorResult, PRODUCER_CONSUMER_SYNERGY, UNMEASURED_COST_LIMITATION,
    concrete_object_from_problem, decimal_to_rational, default_paths, execute_operator,
    parse_abstract_structure, producer_consumer_synergy,
};
