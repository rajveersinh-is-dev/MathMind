//! Error type shared by the orchestration layer.
//!
//! Operators, the learning layer and the adaptive engine all fail through
//! [`OrchestratorError`]. Budget exhaustion and cancellation are represented
//! with the same [`ErrorKind`](mathmind_core::ErrorKind) variants used by the
//! rest of the workspace so API layers can map them consistently.

use std::fmt;

use mathmind_core::{ErrorKind, MathMindError};
use mathmind_knowledge::KnowledgeError;
use mathmind_lean::LeanError;

/// Convenient result alias for this crate.
pub type Result<T> = std::result::Result<T, OrchestratorError>;

/// Failure raised anywhere in the orchestration layer.
#[derive(Debug)]
pub enum OrchestratorError {
    /// A mathematical / contractual failure (validation, notation, budget, ...).
    Math(MathMindError),
    /// A failure of the persistent knowledge store.
    Knowledge(KnowledgeError),
    /// A failure of the Lean verification backend.
    Lean(LeanError),
}

impl OrchestratorError {
    /// The operation exceeded its resource budget.
    pub fn budget_exceeded(limit_s: f64, elapsed_s: f64) -> Self {
        Self::Math(
            MathMindError::budget_exceeded(
                format!(
                    "operation exceeded its wall-time budget ({limit_s}s, elapsed {elapsed_s:.4}s)"
                ),
                "wall_time",
                Some(limit_s),
            )
            .with_detail("elapsed_s", elapsed_s),
        )
    }

    /// The operation exceeded a non-time resource limit (`iterations`,
    /// `output_bytes`, ...).
    pub fn resource_budget_exceeded(resource: &str, limit: u64, used: u64) -> Self {
        Self::Math(
            MathMindError::budget_exceeded(
                format!("operation exceeded its {resource} budget (limit {limit}, used {used})"),
                resource.to_owned(),
                Some(limit as f64),
            )
            .with_detail("used", used),
        )
    }

    /// The operation was cancelled through a cancellation token.
    pub fn cancelled(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self::Math(
            MathMindError::cancelled(format!("operation cancelled: {reason}"))
                .with_detail("reason", reason),
        )
    }

    /// Whether this error represents cooperative cancellation.
    pub fn is_cancelled(&self) -> bool {
        self.kind() == Some(ErrorKind::OperationCancelled)
    }

    /// Whether this error represents budget exhaustion.
    pub fn is_budget_exceeded(&self) -> bool {
        self.kind() == Some(ErrorKind::BudgetExceeded)
    }

    /// The underlying core error kind, when one exists.
    pub fn kind(&self) -> Option<ErrorKind> {
        match self {
            Self::Math(error) => Some(error.kind()),
            Self::Knowledge(error) => match error {
                KnowledgeError::Domain(domain) => Some(domain.kind()),
                _ => None,
            },
            Self::Lean(LeanError::Cancelled(_)) => Some(ErrorKind::OperationCancelled),
            Self::Lean(_) => Some(ErrorKind::Verification),
        }
    }

    /// Stable machine-readable code for API layers.
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::Math(error) => error.error_code(),
            Self::Knowledge(error) => error.error_code(),
            Self::Lean(LeanError::Cancelled(_)) => ErrorKind::OperationCancelled.error_code(),
            Self::Lean(_) => ErrorKind::Verification.error_code(),
        }
    }

    /// HTTP status an API layer should return.
    pub fn http_status(&self) -> u16 {
        match self {
            Self::Math(error) => error.http_status(),
            Self::Knowledge(_) | Self::Lean(_) => self.kind().map_or(500, ErrorKind::http_status),
        }
    }
}

impl fmt::Display for OrchestratorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Math(error) => fmt::Display::fmt(error, f),
            Self::Knowledge(error) => write!(f, "knowledge error: {error}"),
            Self::Lean(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl std::error::Error for OrchestratorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Math(error) => Some(error),
            Self::Knowledge(error) => Some(error),
            Self::Lean(error) => Some(error),
        }
    }
}

impl From<MathMindError> for OrchestratorError {
    fn from(error: MathMindError) -> Self {
        Self::Math(error)
    }
}

impl From<KnowledgeError> for OrchestratorError {
    fn from(error: KnowledgeError) -> Self {
        Self::Knowledge(error)
    }
}

impl From<LeanError> for OrchestratorError {
    fn from(error: LeanError) -> Self {
        Self::Lean(error)
    }
}

impl From<serde_json::Error> for OrchestratorError {
    fn from(error: serde_json::Error) -> Self {
        Self::Math(MathMindError::validation(format!(
            "json serialization error: {error}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_and_cancellation_map_to_core_kinds() {
        let budget = OrchestratorError::budget_exceeded(1.5, 2.0);
        assert!(budget.is_budget_exceeded());
        assert!(!budget.is_cancelled());
        assert_eq!(budget.error_code(), "BUDGET_EXCEEDED");
        assert_eq!(budget.http_status(), 408);

        let cancelled = OrchestratorError::cancelled("client closed the job");
        assert!(cancelled.is_cancelled());
        assert_eq!(cancelled.error_code(), "OPERATION_CANCELLED");
        assert_eq!(cancelled.http_status(), 409);
    }

    #[test]
    fn lean_errors_are_classified_as_verification_or_cancellation() {
        let cancelled = OrchestratorError::from(LeanError::Cancelled("timeout".to_owned()));
        assert!(cancelled.is_cancelled());
        assert_eq!(cancelled.error_code(), "OPERATION_CANCELLED");

        let workspace = OrchestratorError::from(LeanError::Workspace("missing".to_owned()));
        assert!(!workspace.is_cancelled());
        assert_eq!(workspace.error_code(), "VERIFICATION_ERROR");
        assert_eq!(workspace.http_status(), 422);
    }

    #[test]
    fn math_errors_preserve_their_contract() {
        let error = OrchestratorError::from(MathMindError::validation("bad input"));
        assert_eq!(error.error_code(), "VALIDATION_ERROR");
        assert_eq!(error.http_status(), 422);
        assert!(error.to_string().contains("bad input"));
    }
}
