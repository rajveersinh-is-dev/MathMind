//! Wave 26 integration: orchestration over FTS5-backed Knowledge Memory,
//! structured Lean diagnostic hints in orchestration output, and the Wave 25
//! companion APIs (`VerifiedArtifact`, `simplify_with_conditions`, FTS5/HMAC).
//!
//! Everything here runs without a Lean installation: the Lean paths are
//! exercised through the Stage-1 lexical audit, which rejects the source
//! before any process is launched.

use mathmind_core::schemas::{
    CandidateResult, ComputationalCost, DuplicatePolicy, ExecutionEnvironment, JsonMap,
    KnowledgeCreateRequest, LeanVerifyRequest, OperatorOutput, ReproducibilityMetadata,
    ResourceBudget,
};
use mathmind_core::{
    KnowledgeTier, VerificationStatus, parse_expression, simplify_with_conditions,
};
use mathmind_knowledge::{
    KnowledgeRepository, KnowledgeSearchRequest, fts_index_available, fts5_available,
};
use mathmind_lean::LeanConfig;
use mathmind_orchestrator::{
    LeanBackendVerifier, OperatorKind, OperatorResult, OrchestrateRequest, OrchestratorConfig,
    ReasoningOrchestrator,
};
use serde_json::{Value, json};

fn problem(value: Value) -> JsonMap {
    serde_json::from_value(value).expect("object literal")
}

fn workspace() -> std::path::PathBuf {
    std::env::temp_dir().join("mathmind-wave26-lean-workspace")
}

fn reproducibility(status: VerificationStatus) -> ReproducibilityMetadata {
    ReproducibilityMetadata {
        input: json!({}),
        algorithm: "wave26_integration".to_owned(),
        algorithm_version: "1.0.0".to_owned(),
        parameters: JsonMap::new(),
        random_seed: Some(26),
        output: json!({}),
        execution_environment: ExecutionEnvironment {
            python_version: "rust".to_owned(),
            platform: "test".to_owned(),
            sympy_version: "n/a".to_owned(),
            numpy_version: "n/a".to_owned(),
            scipy_version: "n/a".to_owned(),
            networkx_version: "n/a".to_owned(),
            lean_version: None,
            mathlib_available: false,
            sandboxed: true,
        },
        verification_status: status,
        intermediate_artifacts: Vec::new(),
        timestamp: "2026-12-20T00:00:00Z".to_owned(),
        duration_ms: 1.0,
    }
}

fn create_item(repository: &mut KnowledgeRepository, statement: &str) -> String {
    let request = KnowledgeCreateRequest {
        title: statement.to_owned(),
        domain: "algebra".to_owned(),
        tier: KnowledgeTier::CandidateKnowledge,
        verification_status: VerificationStatus::Candidate,
        statement_text: statement.to_owned(),
        canonical_form: Some(statement.to_owned()),
        structural_fingerprint: None,
        payload: JsonMap::new(),
        reproducibility: reproducibility(VerificationStatus::Candidate),
        verification_artifact_id: None,
        dependencies: Vec::new(),
        on_duplicate: DuplicatePolicy::ReturnExisting,
    };
    repository.create_item(&request).expect("create item").id
}

fn output_with(candidates: Vec<CandidateResult>) -> OperatorOutput {
    OperatorOutput {
        operation_id: "op-wave26".to_owned(),
        operator_name: "generate_intermediate_lemmas".to_owned(),
        input_summary: "wave 26".to_owned(),
        candidates,
        mathematical_explanations: Vec::new(),
        verification_status: VerificationStatus::Candidate,
        evidence: Vec::new(),
        computational_cost: ComputationalCost {
            wall_ms: 1.0,
            cpu_ms: 0.0,
            iterations: 1,
            memory_peak_mb: 0.0,
        },
        known_limitations: Vec::new(),
        reproducibility: reproducibility(VerificationStatus::Candidate),
        suggested_next_operations: Vec::new(),
    }
}

fn sorry_candidate() -> CandidateResult {
    CandidateResult {
        id: "wave26-sorry".to_owned(),
        title: "Lean candidate that leaves a proof hole".to_owned(),
        domain: "algebra".to_owned(),
        expression: "x = x".to_owned(),
        canonical_form: "x = x".to_owned(),
        score: 0.5,
        verification_status: VerificationStatus::Candidate,
        holding_conditions: Vec::new(),
        formalizable_lean: Some(
            "theorem wave26_sorry (x : Int) : x = x := by\n  sorry\n".to_owned(),
        ),
        metadata: JsonMap::new(),
    }
}

#[test]
fn orchestration_fts5_knowledge_and_lean_diagnostic_hints() {
    // ------------------------------------------------------------------
    // FTS5-backed knowledge search
    // ------------------------------------------------------------------
    let mut repository = KnowledgeRepository::open_in_memory().expect("in-memory repository");
    let item_id = create_item(
        &mut repository,
        "Spectral gap of the adjacency matrix bounds the expansion",
    );
    let fts_indexed = fts_index_available(repository.connection());
    if fts_indexed {
        assert!(fts5_available(repository.connection()));
    }
    let search = repository
        .search_knowledge(&KnowledgeSearchRequest {
            query: Some("spectral adjacency".to_owned()),
            limit: 5,
            ..Default::default()
        })
        .expect("hybrid search");
    assert!(
        search.results.iter().any(|hit| hit.item.id == item_id),
        "text search must find the indexed statement (FTS5={fts_indexed})"
    );

    // ------------------------------------------------------------------
    // HMAC-signed export/import of the same knowledge
    // ------------------------------------------------------------------
    let signing_key = b"wave26-signing-key";
    let bundle = repository
        .export_bundle_signed(signing_key)
        .expect("signed export");
    assert!(bundle.signature_hmac_sha256.is_some());
    let mut restored = KnowledgeRepository::open_in_memory().expect("restored repository");
    let imported = restored
        .import_bundle_verified(&bundle, signing_key, None)
        .expect("verified import");
    assert_eq!(imported.imported_ids, vec![item_id.clone()]);
    assert!(
        restored
            .import_bundle_verified(&bundle, b"wrong-key", None)
            .is_err(),
        "a wrong HMAC key must be rejected before any write"
    );

    // ------------------------------------------------------------------
    // Orchestration over the knowledge store
    // ------------------------------------------------------------------
    let mut orchestrator = ReasoningOrchestrator::new()
        .with_repository(repository)
        .with_config(OrchestratorConfig {
            verify_with_lean: false,
            ..Default::default()
        })
        .with_cancellable_lean_verifier(Box::new(
            LeanBackendVerifier::new(LeanConfig::new(workspace())).with_max_memory_mb(Some(512)),
        ));
    let mut request = OrchestrateRequest::new(problem(json!({"expression": "x^2 - 1"})));
    request.max_steps = 2;
    request.budget = ResourceBudget::default();
    let response = orchestrator.orchestrate(&request).expect("orchestration");
    assert!(!response.steps.is_empty());
    assert!(response.summary.contains("knowledge hits="));

    // ------------------------------------------------------------------
    // Structured Lean diagnostic hints on a rejected verification
    // ------------------------------------------------------------------
    let mut result = OperatorResult::new(
        OperatorKind::GenerateIntermediateLemmas,
        output_with(vec![sorry_candidate()]),
    );
    let artifacts = orchestrator
        .verify_operator_result(&mut result, 10.0)
        .expect("Lean verification attempt");
    assert_eq!(artifacts.len(), 1);
    assert!(!artifacts[0].verified);
    assert!(artifacts[0].has_sorry);
    assert!(
        result
            .limitations()
            .iter()
            .any(|line| line.contains("Lean verification rejected 'wave26_sorry'")),
        "{:?}",
        result.limitations()
    );
    assert!(
        result.limitations().iter().any(|line| {
            line.contains("Lean diagnostic for 'wave26_sorry' [security_rejected]")
                && line.contains("Hint:")
        }),
        "{:?}",
        result.limitations()
    );
    let diagnostics = result.candidates()[0]
        .metadata
        .get("lean_diagnostics")
        .expect("structured diagnostics in candidate metadata");
    assert_eq!(diagnostics[0]["category"], json!("security_rejected"));
    assert!(
        diagnostics[0]["evidence"]
            .as_array()
            .is_some_and(|entries| !entries.is_empty())
    );
}

#[test]
fn proof_attempts_complete_bare_skeletons_only_through_kernel_gate() {
    // Bare theorem headers (no proof term) are completed with bounded
    // tactic attempts, but promotion still requires a passing kernel
    // artifact: an omega-provable identity verifies, a false one does not.
    let mut orchestrator = ReasoningOrchestrator::new()
        .with_config(OrchestratorConfig {
            verify_with_lean: false,
            ..Default::default()
        })
        .with_cancellable_lean_verifier(Box::new(
            LeanBackendVerifier::new(LeanConfig::new(workspace())).with_max_memory_mb(Some(512)),
        ));
    let bare_candidate = |id: &str, name: &str, statement: &str| CandidateResult {
        id: id.to_owned(),
        title: "Bare skeleton candidate".to_owned(),
        domain: "algebra".to_owned(),
        expression: statement.to_owned(),
        canonical_form: statement.to_owned(),
        score: 0.5,
        verification_status: VerificationStatus::Candidate,
        holding_conditions: Vec::new(),
        formalizable_lean: Some(format!("theorem {name} (a b : Int) : {statement}")),
        metadata: JsonMap::new(),
    };

    let mut ok_result = OperatorResult::new(
        OperatorKind::GenerateIntermediateLemmas,
        output_with(vec![bare_candidate(
            "pa-ok",
            "wave26_retry_ok",
            "a + b = b + a",
        )]),
    );
    let artifacts = orchestrator
        .verify_operator_result(&mut ok_result, 60.0)
        .expect("proof attempt runs");
    assert!(artifacts.iter().any(|artifact| artifact.verified));
    let candidate = &ok_result.candidates()[0];
    assert_eq!(candidate.verification_status, VerificationStatus::Verified);
    assert_eq!(candidate.metadata["proof_tactic"], json!("omega"));

    let mut bad_result = OperatorResult::new(
        OperatorKind::GenerateIntermediateLemmas,
        output_with(vec![bare_candidate("pa-bad", "wave26_retry_bad", "a = b")]),
    );
    let artifacts = orchestrator
        .verify_operator_result(&mut bad_result, 60.0)
        .expect("proof attempts run");
    assert!(artifacts.iter().all(|artifact| !artifact.verified));
    assert_ne!(
        bad_result.candidates()[0].verification_status,
        VerificationStatus::Verified
    );
    assert!(
        bad_result
            .limitations()
            .iter()
            .any(|line| line.contains("Proof attempts for 'wave26_retry_bad' failed")),
        "{:?}",
        bad_result.limitations()
    );
}

#[test]
fn lean_backend_forwards_memory_cap_and_seals_only_passing_audits() {
    // LeanConfig.max_memory_mb is forwarded, defaulting to the backend value.
    let mut config = LeanConfig::new(workspace());
    config.max_memory_mb = 768;
    let verifier = LeanBackendVerifier::new(config);
    assert_eq!(verifier.max_memory_mb(), 768);
    let verifier = verifier.with_max_memory_mb(None);
    assert_eq!(verifier.max_memory_mb(), 768);
    let verifier = verifier.with_max_memory_mb(Some(512));
    assert_eq!(verifier.config().max_memory_mb, 512);

    // A Stage-1 rejection never seals, through either Lean wrapper.
    let request = LeanVerifyRequest {
        lean_source: "theorem wave26_seal : True := by\n  sorry\n".to_owned(),
        theorem_name: "wave26_seal".to_owned(),
        expected_statement: "True".to_owned(),
        knowledge_item_id: None,
        timeout_s: 30.0,
    };
    assert!(
        verifier
            .verify_sealed(&request)
            .expect("audit runs")
            .is_none(),
        "a rejected audit must not produce a sealed artifact"
    );
    let artifact = verifier.verify_request(&request).expect("audit artifact");
    assert!(!artifact.verified);
    assert!(artifact.has_sorry);
}

#[test]
fn conditional_simplification_reports_its_side_conditions() {
    let cancelled = simplify_with_conditions(&parse_expression("x / x").expect("parse"));
    assert_eq!(cancelled.expr, parse_expression("1").expect("parse"));
    assert_eq!(cancelled.conditions.len(), 1);
    assert!(cancelled.conditions[0].to_string().contains("!= 0"));
    assert!(!cancelled.is_unconditional());

    let unconditional = simplify_with_conditions(&parse_expression("x + 0").expect("parse"));
    assert_eq!(unconditional.expr, parse_expression("x").expect("parse"));
    assert!(unconditional.is_unconditional());
}
