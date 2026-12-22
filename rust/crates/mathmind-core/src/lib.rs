//! Core domain types, contracts, and the safe expression engine for MathMind.
//!
//! This crate is deliberately dependency-light and contains no I/O, no
//! networking, and no unsafe code. Every other MathMind crate builds on it.
//!
//! Modules:
//!
//! - [`enums`]: verification statuses, knowledge tiers, relation types, and
//!   tier/status compatibility rules.
//! - [`errors`]: the [`MathMindError`] type with stable error codes and HTTP
//!   statuses for API layers.
//! - [`schemas`]: serde data-transfer objects for operators, knowledge,
//!   verification, and orchestration.
//! - [`expr`]: a total, sandboxed mathematical expression pipeline (parse,
//!   evaluate exactly over rationals, simplify, differentiate, expand,
//!   fingerprint).

pub mod enums;
pub mod errors;
pub mod expr;
pub mod schemas;

pub use enums::{
    AlignmentClass, KnowledgeTier, ProblemClass, RelationType, VerificationStatus,
    is_tier_compatible_with_status,
};
pub use errors::{ErrorKind, MathMindError};
pub use expr::{
    EvalContext, Expr, SandboxLevel, SandboxLimits, SimplifyCondition, SimplifyResult,
    parse_bounded, parse_expression, parse_sandboxed, simplify, simplify_with_conditions,
};
pub use schemas::{
    CandidateResult, EvidenceItem, KnowledgeCreateRequest, KnowledgeItemDTO, LeanVerifyRequest,
    OperatorOutput, OrchestrateResponse, OrchestrationCheckpoint, ReproducibilityMetadata,
    ResourceBudget, VerificationArtifactDTO,
};
