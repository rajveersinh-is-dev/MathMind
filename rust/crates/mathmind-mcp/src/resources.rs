//! The two read-only MCP resources.
//!
//! - `mathmind://operators/catalog` lists the eleven reasoning operators with
//!   their frozen JSON input schemas;
//! - `mathmind://knowledge/tiers` documents the epistemic tiers, the
//!   verification statuses each permits, and the anti-conflation policy.
//!
//! Both are served as compact `application/json` text.

use mathmind_core::KnowledgeTier;
use serde_json::{Map, Value, json};

use crate::error::RpcError;

/// Resource URI of the operator catalog.
pub const OPERATORS_CATALOG_URI: &str = "mathmind://operators/catalog";
/// Resource URI of the knowledge-tier policy.
pub const KNOWLEDGE_TIERS_URI: &str = "mathmind://knowledge/tiers";

/// `resources/list` payload.
pub fn resource_list_json() -> Value {
    json!({
        "resources": [
            {
                "uri": OPERATORS_CATALOG_URI,
                "name": "operators_catalog",
                "title": "MathMind Operators Catalog",
                "description": "Catalog of all 11 standardized reasoning operators and their frozen JSON input schemas.",
                "mimeType": "application/json",
            },
            {
                "uri": KNOWLEDGE_TIERS_URI,
                "name": "knowledge_tiers",
                "title": "MathMind Epistemic Knowledge Tiers",
                "description": "Epistemic storage tiers, allowed verification statuses, and anti-conflation invariants.",
                "mimeType": "application/json",
            },
        ],
    })
}

/// The knowledge-tier policy document.
pub fn knowledge_tiers_document() -> Value {
    let mut tiers = Map::new();
    for &tier in KnowledgeTier::ALL {
        let statuses: Vec<&str> = tier
            .allowed_statuses()
            .iter()
            .map(|status| status.as_str())
            .collect();
        tiers.insert(
            tier.as_str().to_owned(),
            json!({
                "allowed_verification_statuses": statuses,
                "requires_formal_lean_artifact": tier == KnowledgeTier::VerifiedKnowledge,
            }),
        );
    }
    json!({
        "tiers": tiers,
        "anti_conflation_policy": "VERIFIED_KNOWLEDGE strictly requires VerificationStatus.VERIFIED and a non-null verification_artifact_id referencing a passing 4-stage Lean 4 VerificationArtifact (exit_code=0, has_sorry=false, unintended_axioms=[], forbidden_constructs=[], statement_matched=true).",
    })
}

/// Read one resource by URI.
pub fn read_resource(uri: &str) -> Result<Value, RpcError> {
    let document = match uri {
        OPERATORS_CATALOG_URI => crate::tools::operator_catalog(),
        KNOWLEDGE_TIERS_URI => knowledge_tiers_document(),
        other => return Err(RpcError::resource_not_found(other)),
    };
    let text = serde_json::to_string(&document)
        .map_err(|error| RpcError::new(crate::error::codes::INTERNAL_ERROR, error.to_string()))?;
    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": "application/json",
            "text": text,
        }],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_resources_are_listed() {
        let listed = resource_list_json();
        assert_eq!(listed["resources"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn catalog_resource_contains_all_operators() {
        let read = read_resource(OPERATORS_CATALOG_URI).unwrap();
        let text = read["contents"][0]["text"].as_str().unwrap();
        let document: Value = serde_json::from_str(text).unwrap();
        assert_eq!(document["operators"].as_array().unwrap().len(), 11);
        assert_eq!(read["contents"][0]["mimeType"], json!("application/json"));
    }

    #[test]
    fn tiers_resource_matches_the_anti_conflation_rules() {
        let document = knowledge_tiers_document();
        assert_eq!(
            document["tiers"]["VERIFIED_KNOWLEDGE"]["allowed_verification_statuses"],
            json!(["VERIFIED"])
        );
        assert_eq!(
            document["tiers"]["VERIFIED_KNOWLEDGE"]["requires_formal_lean_artifact"],
            json!(true)
        );
        let candidate = document["tiers"]["CANDIDATE_KNOWLEDGE"]["allowed_verification_statuses"]
            .as_array()
            .unwrap();
        assert!(candidate.contains(&json!("CANDIDATE")));
        assert!(!candidate.contains(&json!("VERIFIED")));
    }

    #[test]
    fn unknown_uri_is_mcp_resource_not_found() {
        let error = read_resource("mathmind://nope").unwrap_err();
        assert_eq!(error.code, crate::error::codes::RESOURCE_NOT_FOUND);
        assert_eq!(error.code, -32002);
        assert_eq!(
            error.data.as_ref().unwrap()["uri"],
            json!("mathmind://nope")
        );
    }
}
