//! Domain errors shared by every MathMind crate.
//!
//! [`MathMindError`] carries a stable machine-readable error code and the HTTP
//! status an API layer should return. The pairs mirror the Python exception
//! hierarchy in `backend/mathmind/core/errors.py`, extended with validation and
//! expression-evaluation kinds used by the Rust implementation.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value;

/// Coarse category of a [`MathMindError`].
///
/// Each kind has a stable [`ErrorKind::error_code`] and
/// [`ErrorKind::http_status`] so API layers never have to guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ErrorKind {
    /// Generic domain failure (base class equivalent).
    General,
    /// Attempted tier promotion without sufficient verification evidence.
    TierPromotion,
    /// Input contained unsupported mathematical notation.
    UnsupportedNotation,
    /// Input violated sandbox restrictions.
    SandboxViolation,
    /// A wall-time, CPU, memory, or iteration budget was exhausted.
    BudgetExceeded,
    /// The operation was cancelled through a cancellation token.
    OperationCancelled,
    /// A duplicate knowledge item was inserted with `on_duplicate = error`.
    DuplicateKnowledge,
    /// A referenced item, artifact, or job does not exist.
    NotFound,
    /// Formal verification failed or could not run safely.
    Verification,
    /// An expression could not be evaluated exactly.
    Evaluation,
    /// A DTO or enum value failed validation.
    Validation,
}

impl ErrorKind {
    /// Every error kind, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::General,
        Self::TierPromotion,
        Self::UnsupportedNotation,
        Self::SandboxViolation,
        Self::BudgetExceeded,
        Self::OperationCancelled,
        Self::DuplicateKnowledge,
        Self::NotFound,
        Self::Verification,
        Self::Evaluation,
        Self::Validation,
    ];

    /// Stable machine-readable code exposed by the API.
    pub const fn error_code(self) -> &'static str {
        match self {
            Self::General => "MATHMIND_ERROR",
            Self::TierPromotion => "TIER_PROMOTION_ERROR",
            Self::UnsupportedNotation => "UNSUPPORTED_NOTATION",
            Self::SandboxViolation => "SANDBOX_VIOLATION",
            Self::BudgetExceeded => "BUDGET_EXCEEDED",
            Self::OperationCancelled => "OPERATION_CANCELLED",
            Self::DuplicateKnowledge => "DUPLICATE_KNOWLEDGE",
            Self::NotFound => "NOT_FOUND",
            Self::Verification => "VERIFICATION_ERROR",
            Self::Evaluation => "EVALUATION_ERROR",
            Self::Validation => "VALIDATION_ERROR",
        }
    }

    /// HTTP status an API layer should return for this kind.
    pub const fn http_status(self) -> u16 {
        match self {
            Self::General | Self::UnsupportedNotation | Self::SandboxViolation => 400,
            Self::BudgetExceeded => 408,
            Self::OperationCancelled | Self::DuplicateKnowledge => 409,
            Self::NotFound => 404,
            Self::TierPromotion | Self::Verification | Self::Evaluation | Self::Validation => 422,
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.error_code())
    }
}

/// Structured MathMind error with a kind, a human message, and JSON details.
#[derive(Debug, Clone, PartialEq)]
pub struct MathMindError {
    kind: ErrorKind,
    message: String,
    details: BTreeMap<String, Value>,
}

impl MathMindError {
    /// Create an error with no details.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            details: BTreeMap::new(),
        }
    }

    /// The error category.
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Human-readable message.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Structured details (token, position, field, limit, ...).
    pub const fn details(&self) -> &BTreeMap<String, Value> {
        &self.details
    }

    /// A single detail by key.
    pub fn detail(&self, key: &str) -> Option<&Value> {
        self.details.get(key)
    }

    /// The stable API error code for this error's kind.
    pub const fn error_code(&self) -> &'static str {
        self.kind.error_code()
    }

    /// The HTTP status for this error's kind.
    pub const fn http_status(&self) -> u16 {
        self.kind.http_status()
    }

    /// Attach a structured detail, replacing an existing value for the key.
    #[must_use]
    pub fn with_detail(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.details.insert(key.into(), value.into());
        self
    }

    /// Generic domain error (`MATHMIND_ERROR`, HTTP 400).
    pub fn general(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::General, message)
    }

    /// Tier promotion error (`TIER_PROMOTION_ERROR`, HTTP 422).
    pub fn tier_promotion(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::TierPromotion, message)
    }

    /// Unsupported notation error (`UNSUPPORTED_NOTATION`, HTTP 400).
    pub fn unsupported_notation(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::UnsupportedNotation, message)
    }

    /// Unsupported notation error carrying the offending token and position.
    pub fn unsupported_notation_at(
        message: impl Into<String>,
        token: Option<String>,
        position: Option<usize>,
    ) -> Self {
        let mut error = Self::unsupported_notation(message);
        if let Some(token) = token {
            error
                .details
                .insert("token".to_owned(), Value::String(token));
        }
        if let Some(position) = position {
            error
                .details
                .insert("position".to_owned(), Value::from(position as u64));
        }
        error
    }

    /// Sandbox violation error (`SANDBOX_VIOLATION`, HTTP 400).
    pub fn sandbox_violation(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::SandboxViolation, message)
    }

    /// Budget exhaustion error (`BUDGET_EXCEEDED`, HTTP 408).
    pub fn budget_exceeded(
        message: impl Into<String>,
        budget_kind: impl Into<String>,
        limit: Option<f64>,
    ) -> Self {
        let mut error = Self::new(ErrorKind::BudgetExceeded, message);
        error
            .details
            .insert("budget_kind".to_owned(), Value::String(budget_kind.into()));
        if let Some(limit) = limit {
            error.details.insert("limit".to_owned(), Value::from(limit));
        }
        error
    }

    /// Cancellation error (`OPERATION_CANCELLED`, HTTP 409).
    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::OperationCancelled, message)
    }

    /// Duplicate knowledge error (`DUPLICATE_KNOWLEDGE`, HTTP 409).
    pub fn duplicate_knowledge(message: impl Into<String>, existing_id: Option<String>) -> Self {
        let mut error = Self::new(ErrorKind::DuplicateKnowledge, message);
        if let Some(existing_id) = existing_id {
            error
                .details
                .insert("existing_id".to_owned(), Value::String(existing_id));
        }
        error
    }

    /// Missing item error (`NOT_FOUND`, HTTP 404).
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, message)
    }

    /// Verification error (`VERIFICATION_ERROR`, HTTP 422).
    pub fn verification(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Verification, message)
    }

    /// Exact-evaluation error (`EVALUATION_ERROR`, HTTP 422).
    pub fn evaluation(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Evaluation, message)
    }

    /// DTO or enum validation error (`VALIDATION_ERROR`, HTTP 422).
    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Validation, message)
    }
}

impl fmt::Display for MathMindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for MathMindError {}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_kind_has_a_unique_code_and_plausible_status() {
        let mut codes = std::collections::BTreeSet::new();
        for &kind in ErrorKind::ALL {
            assert!(
                codes.insert(kind.error_code()),
                "duplicate code for {kind:?}"
            );
            assert!(
                (400..=499).contains(&kind.http_status()),
                "unexpected status for {kind:?}"
            );
        }
        assert_eq!(codes.len(), ErrorKind::ALL.len());
        assert_eq!(ErrorKind::General.http_status(), 400);
        assert_eq!(ErrorKind::TierPromotion.http_status(), 422);
        assert_eq!(ErrorKind::BudgetExceeded.http_status(), 408);
        assert_eq!(ErrorKind::NotFound.http_status(), 404);
        assert_eq!(ErrorKind::DuplicateKnowledge.http_status(), 409);
    }

    #[test]
    fn error_exposes_code_and_status() {
        let err = MathMindError::tier_promotion("cannot promote");
        assert_eq!(err.kind(), ErrorKind::TierPromotion);
        assert_eq!(err.error_code(), "TIER_PROMOTION_ERROR");
        assert_eq!(err.http_status(), 422);
        assert_eq!(err.message(), "cannot promote");
        assert!(err.details().is_empty());
        assert_eq!(err.to_string(), "cannot promote");
    }

    #[test]
    fn unsupported_notation_records_token_and_position() {
        let err =
            MathMindError::unsupported_notation_at("bad symbol", Some("∫".to_owned()), Some(3));
        assert_eq!(err.error_code(), "UNSUPPORTED_NOTATION");
        assert_eq!(err.detail("token"), Some(&json!("∫")));
        assert_eq!(err.detail("position"), Some(&json!(3)));
        assert_eq!(err.detail("missing"), None);
    }

    #[test]
    fn budget_error_records_kind_and_optional_limit() {
        let err = MathMindError::budget_exceeded("too slow", "wall_time", Some(15.0));
        assert_eq!(err.http_status(), 408);
        assert_eq!(err.detail("budget_kind"), Some(&json!("wall_time")));
        assert_eq!(err.detail("limit"), Some(&json!(15.0)));

        let no_limit = MathMindError::budget_exceeded("too slow", "cpu_time", None);
        assert_eq!(no_limit.detail("budget_kind"), Some(&json!("cpu_time")));
        assert_eq!(no_limit.detail("limit"), None);
    }

    #[test]
    fn duplicate_knowledge_only_records_existing_id_when_present() {
        let err = MathMindError::duplicate_knowledge("dup", Some("k-1".to_owned()));
        assert_eq!(err.detail("existing_id"), Some(&json!("k-1")));
        let err = MathMindError::duplicate_knowledge("dup", None);
        assert_eq!(err.detail("existing_id"), None);
    }

    #[test]
    fn with_detail_replaces_existing_value() {
        let err = MathMindError::sandbox_violation("violation")
            .with_detail("depth", 33u64)
            .with_detail("depth", 34u64);
        assert_eq!(err.detail("depth"), Some(&json!(34)));
        assert_eq!(err.error_code(), "SANDBOX_VIOLATION");
    }

    #[test]
    fn error_is_a_std_error() {
        fn assert_error<E: std::error::Error>(_: &E) {}
        let err = MathMindError::not_found("missing knowledge item");
        assert_error(&err);
        assert_eq!(err.http_status(), 404);
        assert_eq!(ErrorKind::NotFound.to_string(), "NOT_FOUND");
    }
}
