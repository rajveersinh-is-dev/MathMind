//! Structured error types for the MCP tool and JSON-RPC layers.
//!
//! Tool failures are *results*, not transport failures: MCP expects a tool
//! call to answer with `isError: true` and a machine-readable payload. The
//! JSON-RPC error type is reserved for protocol-level problems (unknown
//! method, malformed params, unparsable frames).

use mathmind_core::MathMindError;
use mathmind_knowledge::KnowledgeError;
use serde_json::{Value, json};

/// A structured, machine-readable tool failure.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolError {
    /// Short classifier for the failure family.
    pub error_type: String,
    /// Stable machine-readable error code.
    pub error_code: String,
    /// HTTP status an equivalent REST surface would return.
    pub http_status: u16,
    /// Human-readable explanation.
    pub detail: String,
    /// Structured context that never echoes untrusted input verbatim.
    pub details: Value,
}

impl ToolError {
    /// Build a tool error with an explicit code, status, and detail text.
    pub fn new(
        error_type: impl Into<String>,
        error_code: impl Into<String>,
        http_status: u16,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            error_type: error_type.into(),
            error_code: error_code.into(),
            http_status,
            detail: detail.into(),
            details: json!({}),
        }
    }

    /// Attach structured details.
    #[must_use]
    pub fn with_details(mut self, details: Value) -> Self {
        self.details = details;
        self
    }

    /// Invalid or missing tool arguments (`VALIDATION_ERROR`, HTTP 422).
    pub fn validation(detail: impl Into<String>) -> Self {
        Self::new("ValidationError", "VALIDATION_ERROR", 422, detail)
    }

    /// A referenced item does not exist (`NOT_FOUND`, HTTP 404).
    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::new("NotFound", "NOT_FOUND", 404, detail)
    }

    /// The knowledge store is unavailable (`KNOWLEDGE_UNAVAILABLE`, HTTP 503).
    pub fn knowledge_unavailable(detail: impl Into<String>) -> Self {
        Self::new("KnowledgeUnavailable", "KNOWLEDGE_UNAVAILABLE", 503, detail)
    }

    /// The bounded job tracker is at capacity (`JOB_CAPACITY_EXCEEDED`, HTTP 429).
    pub fn job_capacity(detail: impl Into<String>) -> Self {
        Self::new("JobCapacity", "JOB_CAPACITY_EXCEEDED", 429, detail)
    }

    /// A Lean verification problem (`LEAN_EXECUTION_ERROR`, HTTP 422).
    pub fn lean(detail: impl Into<String>) -> Self {
        Self::new("LeanError", "LEAN_EXECUTION_ERROR", 422, detail)
    }

    /// Convert to the wire payload used for `isError` tool results.
    pub fn to_json(&self) -> Value {
        json!({
            "error_type": self.error_type,
            "error_code": self.error_code,
            "http_status": self.http_status,
            "detail": self.detail,
            "details": self.details,
        })
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.error_code, self.detail)
    }
}

impl std::error::Error for ToolError {}

impl From<MathMindError> for ToolError {
    fn from(error: MathMindError) -> Self {
        Self {
            error_type: "MathMindError".to_owned(),
            error_code: error.error_code().to_owned(),
            http_status: error.http_status(),
            detail: error.message().to_owned(),
            details: Value::Object(error.details().clone().into_iter().collect()),
        }
    }
}

impl From<KnowledgeError> for ToolError {
    fn from(error: KnowledgeError) -> Self {
        match error {
            KnowledgeError::Domain(domain) => Self::from(domain),
            other => Self::new("KnowledgeError", other.error_code(), 500, other.to_string()),
        }
    }
}

impl From<serde_json::Error> for ToolError {
    fn from(error: serde_json::Error) -> Self {
        Self::validation(format!("invalid JSON argument: {error}"))
    }
}

/// A JSON-RPC 2.0 protocol error.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    /// JSON-RPC error code.
    pub code: i64,
    /// Short message.
    pub message: String,
    /// Optional structured data.
    pub data: Option<Value>,
}

/// Standard JSON-RPC error codes used by the server.
pub mod codes {
    /// Invalid JSON was received.
    pub const PARSE_ERROR: i64 = -32700;
    /// The JSON was valid but not a valid request object.
    pub const INVALID_REQUEST: i64 = -32600;
    /// The method does not exist.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// Method parameters are invalid.
    pub const INVALID_PARAMS: i64 = -32602;
    /// Internal server failure.
    pub const INTERNAL_ERROR: i64 = -32603;
    /// MCP: the requested resource URI does not exist.
    pub const RESOURCE_NOT_FOUND: i64 = -32002;
}

impl RpcError {
    /// Build an error.
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// Attach structured data.
    #[must_use]
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    /// Unknown JSON-RPC method.
    pub fn method_not_found(method: &str) -> Self {
        Self::new(
            codes::METHOD_NOT_FOUND,
            format!("Method not found: {method}"),
        )
    }

    /// Invalid method parameters.
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(codes::INVALID_PARAMS, message)
    }

    /// MCP resource-not-found error (`-32002`) for an unknown URI.
    pub fn resource_not_found(uri: &str) -> Self {
        Self::new(
            codes::RESOURCE_NOT_FOUND,
            format!("Resource not found: {uri:?}"),
        )
        .with_data(json!({"uri": uri}))
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RpcError {}
