//! Knowledge-specific data-transfer objects.
//!
//! The subset of knowledge DTOs already shared across the workspace
//! ([`KnowledgeItemDTO`], [`VerificationArtifactDTO`], ...) lives in
//! `mathmind-core`; this module adds the persistence-layer contracts that are
//! private to the knowledge store. Field names and JSON shapes mirror
//! `backend/mathmind/core/schemas.py`.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use mathmind_core::schemas::JsonMap;
use mathmind_core::{
    KnowledgeItemDTO, KnowledgeTier, MathMindError, ReproducibilityMetadata,
    VerificationArtifactDTO, VerificationStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Sparse feature vector used by cosine similarity search.
pub type FeatureMap = BTreeMap<String, f64>;

/// A dependency edge between two knowledge items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeDependencyEdge {
    /// Stable identifier.
    pub id: String,
    /// Item that owns the dependency.
    pub source_id: String,
    /// Item depended upon.
    pub target_id: String,
    /// Typed relation (`DEPENDS_ON`, `DERIVED_FROM`, ...).
    pub relation_type: String,
    /// Open metadata.
    #[serde(default)]
    pub metadata: JsonMap,
    /// Creation timestamp.
    pub created_at: String,
}

/// Full ancestor/descendant dependency graph around a root item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeGraphResponse {
    /// Item the traversal started from.
    pub root_id: String,
    /// Root, ancestors, and descendants, first-seen order.
    pub nodes: Vec<KnowledgeItemDTO>,
    /// Every traversed edge.
    pub edges: Vec<KnowledgeDependencyEdge>,
    /// Transitive dependency targets of the root.
    #[serde(default)]
    pub ancestors: Vec<KnowledgeItemDTO>,
    /// Transitive dependents of the root.
    #[serde(default)]
    pub descendants: Vec<KnowledgeItemDTO>,
}

/// Hybrid search request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeSearchRequest {
    /// Free-text query.
    #[serde(default)]
    pub query: Option<String>,
    /// Restrict to a domain.
    #[serde(default)]
    pub domain: Option<String>,
    /// Restrict to a tier.
    #[serde(default)]
    pub tier: Option<KnowledgeTier>,
    /// Restrict to a verification status.
    #[serde(default)]
    pub verification_status: Option<VerificationStatus>,
    /// Exact structural fingerprint to match.
    #[serde(default)]
    pub structural_fingerprint: Option<String>,
    /// Pre-computed query feature vector.
    #[serde(default)]
    pub features: FeatureMap,
    /// Pre-computed query AST tokens.
    #[serde(default)]
    pub ast_tokens: Vec<String>,
    /// Maximum number of results (1..=200).
    pub limit: usize,
}

impl Default for KnowledgeSearchRequest {
    fn default() -> Self {
        Self {
            query: None,
            domain: None,
            tier: None,
            verification_status: None,
            structural_fingerprint: None,
            features: FeatureMap::new(),
            ast_tokens: Vec::new(),
            limit: 20,
        }
    }
}

impl KnowledgeSearchRequest {
    /// Validate the result limit against the API contract.
    pub fn validate(&self) -> Result<(), MathMindError> {
        if (1..=200).contains(&self.limit) {
            Ok(())
        } else {
            Err(
                MathMindError::validation(format!("limit must be in 1..=200, got {}", self.limit))
                    .with_detail("field", "limit")
                    .with_detail("value", self.limit),
            )
        }
    }
}

/// One scored search hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeSearchMatch {
    /// Matched item.
    pub item: KnowledgeItemDTO,
    /// Hybrid score in `[0, 1]`.
    pub score: f64,
    /// Whether the structural fingerprint matched exactly.
    pub exact_fingerprint_match: bool,
    /// Cosine similarity of feature vectors.
    pub cosine_similarity: f64,
    /// Jaccard similarity of AST tokens.
    pub jaccard_similarity: f64,
    /// Text similarity.
    pub text_match_score: f64,
}

/// Ranked search response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeSearchResponse {
    /// Number of matches before the limit was applied.
    pub total: usize,
    /// Highest-scoring matches.
    pub results: Vec<KnowledgeSearchMatch>,
}

/// Checksummed export container for knowledge items and their supporting rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeExportBundle {
    /// Bundle format version.
    pub bundle_version: String,
    /// Export timestamp.
    pub exported_at: String,
    /// SHA-256 over the canonical payload.
    ///
    /// This is an integrity checksum, not authentication: anyone can
    /// recompute it after modifying the bundle. Use
    /// [`KnowledgeRepository::export_bundle_signed`] and
    /// [`KnowledgeRepository::import_bundle_verified`] when the bundle must
    /// be authenticated.
    pub checksum_sha256: String,
    /// HMAC-SHA256 tag (lowercase hex) over the bundle payload, when signed.
    ///
    /// `None` for the integrity-only
    /// [`KnowledgeRepository::export_bundle`]. Set by
    /// [`KnowledgeRepository::export_bundle_signed`] and checked by
    /// [`KnowledgeRepository::import_bundle_verified`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_hmac_sha256: Option<String>,
    /// Exported items.
    #[serde(default)]
    pub items: Vec<KnowledgeItemDTO>,
    /// Exported dependency edges.
    #[serde(default)]
    pub dependencies: Vec<KnowledgeDependencyEdge>,
    /// Exported verification artifacts.
    #[serde(default)]
    pub verification_artifacts: Vec<VerificationArtifactDTO>,
}

/// Outcome of importing a bundle.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeImportResponse {
    /// Items stored.
    pub imported_count: usize,
    /// Items skipped because they already existed.
    pub skipped_count: usize,
    /// VERIFIED items that failed local re-verification.
    #[serde(default)]
    pub downgraded_ids: Vec<String>,
    /// Human-readable warnings.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Identifiers of imported items.
    #[serde(default)]
    pub imported_ids: Vec<String>,
}

/// Persisted experiment record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentRecordDTO {
    /// Stable identifier.
    pub id: String,
    /// Experiment family.
    pub experiment_type: String,
    /// Expression under test.
    pub expression: String,
    /// Parameters used.
    #[serde(default)]
    pub parameters: JsonMap,
    /// Optional predicate.
    #[serde(default)]
    pub predicate: Option<String>,
    /// Random seed.
    #[serde(default)]
    pub seed: Option<i64>,
    /// Verification status of the experiment.
    pub verification_status: VerificationStatus,
    /// Aggregate summary.
    #[serde(default)]
    pub summary: JsonMap,
    /// Reproducibility record.
    pub reproducibility: ReproducibilityMetadata,
    /// Creation timestamp.
    pub created_at: String,
}

/// Input for [`crate::KnowledgeRepository::save_experiment`].
#[derive(Debug, Clone, PartialEq)]
pub struct NewExperiment {
    /// Experiment family.
    pub experiment_type: String,
    /// Expression under test.
    pub expression: String,
    /// Parameters used.
    pub parameters: JsonMap,
    /// Optional predicate.
    pub predicate: Option<String>,
    /// Random seed.
    pub seed: Option<i64>,
    /// Verification status of the experiment.
    pub verification_status: VerificationStatus,
    /// Aggregate summary.
    pub summary: JsonMap,
    /// Reproducibility record.
    pub reproducibility: ReproducibilityMetadata,
    /// Caller-supplied identifier; generated when absent.
    pub experiment_id: Option<String>,
}

/// Persisted operator execution record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperatorExecutionDTO {
    /// Stable identifier.
    pub id: String,
    /// Operator that ran.
    pub operator_name: String,
    /// Problem class it ran on.
    pub problem_class: String,
    /// Verification status of the output.
    pub verification_status: VerificationStatus,
    /// Whether the operator succeeded.
    pub success: bool,
    /// Whether the run produced verified knowledge.
    pub verified_yield: bool,
    /// Whether the run refuted a claim.
    pub refuted: bool,
    /// Measured duration in milliseconds.
    pub duration_ms: f64,
    /// Abstract cost score.
    pub cost_score: f64,
    /// Summary of the input.
    pub input_summary: String,
    /// Reproducibility record.
    pub reproducibility: ReproducibilityMetadata,
    /// Creation timestamp.
    pub created_at: String,
}

/// Input for [`crate::KnowledgeRepository::record_operator_execution`].
#[derive(Debug, Clone, PartialEq)]
pub struct NewOperatorExecution {
    /// Operator that ran.
    pub operator_name: String,
    /// Problem class it ran on.
    pub problem_class: String,
    /// Verification status of the output.
    pub verification_status: VerificationStatus,
    /// Whether the operator succeeded.
    pub success: bool,
    /// Whether the run produced verified knowledge.
    pub verified_yield: bool,
    /// Whether the run refuted a claim.
    pub refuted: bool,
    /// Measured duration in milliseconds.
    pub duration_ms: f64,
    /// Abstract cost score.
    pub cost_score: f64,
    /// Summary of the input.
    pub input_summary: String,
    /// Reproducibility record.
    pub reproducibility: ReproducibilityMetadata,
}

/// Aggregated learning telemetry for one `(operator, problem class)` pair.
///
/// Computed in SQL so callers never load every execution row (with its full
/// reproducibility JSON) just to compute counts and means.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperatorExecutionAggregate {
    /// Operator that ran.
    pub operator_name: String,
    /// Problem class it ran on.
    pub problem_class: String,
    /// Number of recorded executions.
    pub executions: u64,
    /// Executions that succeeded.
    pub successes: u64,
    /// Executions that produced verified knowledge.
    pub verified_yields: u64,
    /// Executions that refuted a claim.
    pub refuted: u64,
    /// Mean duration in milliseconds.
    pub mean_duration_ms: f64,
    /// Mean abstract cost score.
    pub mean_cost_score: f64,
}

/// Counts of rows removed by [`crate::KnowledgeRepository::prune_history`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// Operator execution rows deleted.
    pub operator_executions: usize,
    /// Experiment rows deleted.
    pub experiments: usize,
    /// Unreferenced verification artifact rows deleted.
    pub verification_artifacts: usize,
}

impl PruneReport {
    /// Whether nothing was pruned.
    pub const fn is_empty(&self) -> bool {
        self.operator_executions == 0 && self.experiments == 0 && self.verification_artifacts == 0
    }
}

/// Lifecycle state of an asynchronous job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JobStatus {
    /// Queued, not started.
    Pending,
    /// Executing.
    Running,
    /// Finished successfully.
    Completed,
    /// Finished with an error.
    Failed,
    /// Cancelled by a client.
    Cancelled,
}

impl JobStatus {
    /// Every status, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Pending,
        Self::Running,
        Self::Completed,
        Self::Failed,
        Self::Cancelled,
    ];

    /// Canonical wire representation.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Running => "RUNNING",
            Self::Completed => "COMPLETED",
            Self::Failed => "FAILED",
            Self::Cancelled => "CANCELLED",
        }
    }
}

impl fmt::Display for JobStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for JobStatus {
    type Err = MathMindError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "PENDING" => Ok(Self::Pending),
            "RUNNING" => Ok(Self::Running),
            "COMPLETED" => Ok(Self::Completed),
            "FAILED" => Ok(Self::Failed),
            "CANCELLED" => Ok(Self::Cancelled),
            other => Err(MathMindError::validation(format!(
                "unknown JobStatus value: {other:?}"
            ))),
        }
    }
}

/// Public view of a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobStatusResponse {
    /// Stable identifier.
    pub job_id: String,
    /// Job kind.
    pub kind: String,
    /// Lifecycle state.
    pub status: JobStatus,
    /// Progress in `[0, 1]`.
    pub progress: f64,
    /// Result payload when completed.
    #[serde(default)]
    pub result: Option<Value>,
    /// Error text when failed.
    #[serde(default)]
    pub error: Option<String>,
    /// Creation timestamp.
    pub created_at: String,
    /// Last-update timestamp.
    pub updated_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_status_roundtrips_through_wire_strings() {
        for &status in JobStatus::ALL {
            let text = status.to_string();
            assert_eq!(text.parse::<JobStatus>().unwrap(), status);
            let json = serde_json::to_value(status).unwrap();
            assert_eq!(json, Value::String(text));
            assert_eq!(serde_json::from_value::<JobStatus>(json).unwrap(), status);
        }
        assert!("pending".parse::<JobStatus>().is_err());
    }

    #[test]
    fn search_request_defaults_and_validation() {
        let request = KnowledgeSearchRequest::default();
        assert_eq!(request.limit, 20);
        request.validate().unwrap();
        assert!(
            KnowledgeSearchRequest {
                limit: 0,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            KnowledgeSearchRequest {
                limit: 201,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            KnowledgeSearchRequest {
                limit: 200,
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn import_response_defaults_are_empty() {
        let response = KnowledgeImportResponse::default();
        assert_eq!(response.imported_count, 0);
        assert!(response.downgraded_ids.is_empty());
    }
}
