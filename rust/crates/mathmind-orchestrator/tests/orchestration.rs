//! Integration tests for the orchestration crate: the adaptive engine, the
//! UCB1 learning layer over real SQLite telemetry, Knowledge Memory, Lean
//! verification gating, budgets and cancellation.

use std::collections::BTreeMap;

use mathmind_core::schemas::{
    CandidateResult, ComputationalCost, ExecutionEnvironment, GenerateIntermediateLemmasInput,
    JsonMap, LeanVerifyRequest, OperatorOutput, OrchestrateResponse, OrchestrationStep,
    ParameterValues, RankReasoningPathsInput, ReproducibilityMetadata,
};
use mathmind_core::{KnowledgeTier, ProblemClass, VerificationArtifactDTO, VerificationStatus};
use mathmind_knowledge::{KnowledgeError, KnowledgeRepository, LeanVerifier};
use mathmind_lean::CancellationToken;
use mathmind_orchestrator::{
    LearningLayer, OperatorCall, OperatorKind, OrchestrateRequest, OrchestratorConfig,
    ReasoningOrchestrator, classify_problem, combine_step_findings, execute_operator,
    tier_for_status,
};
use serde_json::json;

// ---------------------------------------------------------------------------
// Fixtures and mocks
// ---------------------------------------------------------------------------

fn problem(value: serde_json::Value) -> JsonMap {
    serde_json::from_value(value).expect("object literal")
}

fn reproducibility(status: VerificationStatus) -> ReproducibilityMetadata {
    ReproducibilityMetadata {
        input: json!({}),
        algorithm: "integration_test".to_owned(),
        algorithm_version: "1.0.0".to_owned(),
        parameters: JsonMap::new(),
        random_seed: Some(20_261_215),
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

/// A response whose single finding is a `VERIFIED` candidate backed by
/// `artifact_id`.
fn verified_response(artifact_id: &str) -> OrchestrateResponse {
    let statement = "x + 0 = x".to_owned();
    let mut metadata = JsonMap::new();
    metadata.insert("artifact_id".to_owned(), json!(artifact_id));
    OrchestrateResponse {
        orchestration_id: "orch_test".to_owned(),
        problem_class: ProblemClass::PolynomialAlgebra,
        steps: vec![OrchestrationStep {
            step_index: 0,
            operator_name: "generate_intermediate_lemmas".to_owned(),
            rationale_breakdown: Vec::new(),
            output: OperatorOutput {
                operation_id: "op-test".to_owned(),
                operator_name: "generate_intermediate_lemmas".to_owned(),
                input_summary: statement.clone(),
                candidates: vec![CandidateResult {
                    id: "lemma_test".to_owned(),
                    title: "Verified lemma".to_owned(),
                    domain: "algebra".to_owned(),
                    expression: statement.clone(),
                    canonical_form: statement,
                    score: 0.99,
                    verification_status: VerificationStatus::Verified,
                    holding_conditions: Vec::new(),
                    formalizable_lean: None,
                    metadata,
                }],
                mathematical_explanations: Vec::new(),
                verification_status: VerificationStatus::Verified,
                evidence: Vec::new(),
                computational_cost: ComputationalCost {
                    wall_ms: 1.0,
                    cpu_ms: 0.0,
                    iterations: 1,
                    memory_peak_mb: 0.0,
                },
                known_limitations: Vec::new(),
                reproducibility: reproducibility(VerificationStatus::Verified),
                suggested_next_operations: Vec::new(),
            },
        }],
        final_verification_status: VerificationStatus::Verified,
        summary: "verified integration fixture".to_owned(),
        suggested_next_operations: Vec::new(),
        reproducibility: reproducibility(VerificationStatus::Verified),
    }
}

/// Verifier that accepts, rejects or fails on demand.
struct MockLeanVerifier {
    accept: bool,
    fail: bool,
}

impl MockLeanVerifier {
    fn accepting() -> Self {
        Self {
            accept: true,
            fail: false,
        }
    }

    fn rejecting() -> Self {
        Self {
            accept: false,
            fail: false,
        }
    }

    fn failing() -> Self {
        Self {
            accept: false,
            fail: true,
        }
    }
}

impl LeanVerifier for MockLeanVerifier {
    fn verify(
        &self,
        request: &LeanVerifyRequest,
    ) -> mathmind_knowledge::Result<VerificationArtifactDTO> {
        if self.fail {
            return Err(KnowledgeError::Domain(
                mathmind_core::MathMindError::verification("mock Lean backend is unavailable"),
            ));
        }
        Ok(VerificationArtifactDTO {
            id: format!("artifact-{}", request.theorem_name),
            knowledge_item_id: request.knowledge_item_id.clone(),
            backend: "lean".to_owned(),
            theorem_name: request.theorem_name.clone(),
            expected_statement: request.expected_statement.clone(),
            exit_code: if self.accept { 0 } else { 1 },
            stdout: String::new(),
            stderr: if self.accept {
                String::new()
            } else {
                "mock rejection".to_owned()
            },
            has_sorry: false,
            forbidden_constructs: Vec::new(),
            axioms_used: vec!["propext".to_owned()],
            unintended_axioms: Vec::new(),
            statement_matched: self.accept,
            verified: self.accept,
            environment: JsonMap::new(),
            created_at: "2026-12-20T00:00:00Z".to_owned(),
        })
    }
}

fn lemma_call() -> OperatorCall {
    OperatorCall::GenerateIntermediateLemmas(GenerateIntermediateLemmasInput {
        target_statement: "x^2 - 1 = (x - 1)*(x + 1)".to_owned(),
        domain: "algebra".to_owned(),
        assumptions: Vec::new(),
        max_lemmas: 6,
    })
}

fn request(expression: &str) -> OrchestrateRequest {
    let mut request = OrchestrateRequest::new(problem(json!({"expression": expression})));
    request.max_steps = 2;
    request
}

// ---------------------------------------------------------------------------
// End-to-end orchestration with Knowledge Memory
// ---------------------------------------------------------------------------

#[test]
fn orchestration_records_real_telemetry() {
    let repository = KnowledgeRepository::open_in_memory().unwrap();
    let mut orchestrator = ReasoningOrchestrator::new().with_repository(repository);

    let response = orchestrator.orchestrate(&request("x^2 - 1")).unwrap();
    assert_eq!(response.problem_class, ProblemClass::PolynomialAlgebra);
    assert!(!response.steps.is_empty());
    assert_eq!(response.steps[0].step_index, 0);
    assert!(!response.orchestration_id.is_empty());
    assert_eq!(
        response.reproducibility.algorithm,
        "adaptive_reasoning_orchestrator"
    );
    assert_eq!(response.reproducibility.random_seed, Some(20_261_215));

    let rows = orchestrator
        .repository()
        .unwrap()
        .list_operator_executions(100)
        .unwrap();
    assert_eq!(rows.len(), response.steps.len());
    assert!(rows.iter().any(|row| row.success));
    for row in &rows {
        assert_eq!(row.problem_class, "polynomial_algebra");
        assert!(
            !row.verified_yield,
            "no Lean check ran, so nothing may claim a verified yield"
        );
    }

    let telemetry = orchestrator
        .learning()
        .get_telemetry(
            orchestrator.repository(),
            Some(ProblemClass::PolynomialAlgebra),
        )
        .unwrap();
    assert_eq!(telemetry.total_executions, response.steps.len());
    assert!(!telemetry.stats.is_empty());

    let combined = combine_step_findings(&response.steps);
    assert_eq!(
        response.reproducibility.output["combined_findings"],
        json!(combined.candidates.len())
    );
    assert_eq!(
        response.reproducibility.output["combined_status"],
        json!(combined.status.as_str())
    );
}

#[test]
fn orchestrator_without_repository_keeps_no_history() {
    let mut orchestrator = ReasoningOrchestrator::new();
    let response = orchestrator.orchestrate(&request("x^2 + 2*x + 1")).unwrap();
    assert!(!response.steps.is_empty());
    assert!(orchestrator.repository().is_none());
    let telemetry = orchestrator.learning().get_telemetry(None, None).unwrap();
    assert_eq!(telemetry.total_executions, 0);
    assert!(telemetry.stats.is_empty());
}

#[test]
fn telemetry_and_knowledge_persist_across_reopened_sqlite_files() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("knowledge.sqlite3");

    {
        let repository = KnowledgeRepository::open(&path).unwrap();
        let mut orchestrator = ReasoningOrchestrator::new()
            .with_repository(repository)
            .with_config(OrchestratorConfig {
                persist_findings: true,
                verify_with_lean: false,
                ..Default::default()
            });
        let response = orchestrator.orchestrate(&request("x^2 - 1")).unwrap();
        assert!(!response.steps.is_empty());
    }

    let repository = KnowledgeRepository::open(&path).unwrap();
    let executions = repository.list_operator_executions(100).unwrap();
    assert!(!executions.is_empty());
    let items = repository.list_items(None, None, None, 100, 0).unwrap();
    assert!(!items.is_empty());
    for item in &items {
        assert!(
            item.tier.is_compatible_with(item.verification_status),
            "{:?}/{:?} violates anti-conflation",
            item.tier,
            item.verification_status
        );
        assert_eq!(tier_for_status(item.verification_status), item.tier);
    }

    // A second orchestration against the same database finds prior knowledge.
    let mut orchestrator = ReasoningOrchestrator::new().with_repository(repository);
    let response = orchestrator.orchestrate(&request("x^2 - 1")).unwrap();
    let hit_ids = response.reproducibility.output["knowledge_hit_ids"]
        .as_array()
        .unwrap();
    assert!(
        !hit_ids.is_empty(),
        "persisted findings should be retrievable"
    );
    assert!(
        response
            .summary
            .contains(&format!("knowledge hits={}", hit_ids.len()))
    );
}

#[test]
fn persist_findings_can_be_requested_explicitly() {
    let repository = KnowledgeRepository::open_in_memory().unwrap();
    let mut orchestrator = ReasoningOrchestrator::new()
        .with_repository(repository)
        .with_config(OrchestratorConfig {
            verify_with_lean: false,
            ..Default::default()
        });
    let response = orchestrator.orchestrate(&request("x^2 - 1")).unwrap();
    // Default: no knowledge writes beyond telemetry.
    assert!(
        orchestrator
            .repository()
            .unwrap()
            .list_items(None, None, None, 10, 0)
            .unwrap()
            .is_empty()
    );
    let stored = orchestrator.persist_findings(&response).unwrap();
    assert!(stored > 0);
    let items = orchestrator
        .repository()
        .unwrap()
        .list_items(None, None, None, 100, 0)
        .unwrap();
    assert_eq!(items.len(), stored);
}

// ---------------------------------------------------------------------------
// Lean verification gating
// ---------------------------------------------------------------------------

#[test]
fn lean_artifact_is_the_only_promotion_to_verified() {
    let repository = KnowledgeRepository::open_in_memory().unwrap();
    let mut orchestrator = ReasoningOrchestrator::new()
        .with_repository(repository)
        .with_lean_verifier(Box::new(MockLeanVerifier::accepting()));

    let mut result = orchestrator
        .invoke_operator(
            &lemma_call(),
            mathmind_core::schemas::ResourceBudget::default(),
        )
        .unwrap();
    assert_ne!(result.verification_status(), VerificationStatus::Verified);
    assert!(
        result
            .candidates()
            .iter()
            .all(|candidate| candidate.verification_status != VerificationStatus::Verified)
    );

    let artifacts = orchestrator
        .verify_operator_result(&mut result, 10.0)
        .unwrap();
    assert!(!artifacts.is_empty());
    assert!(artifacts.iter().all(|artifact| artifact.verified));
    assert_eq!(result.verification_status(), VerificationStatus::Verified);
    assert!(
        result
            .candidates()
            .iter()
            .any(|candidate| candidate.verification_status == VerificationStatus::Verified)
    );
    assert!(
        result
            .evidence()
            .iter()
            .any(|item| item.kind == "lean_kernel_verification")
    );

    let persisted = orchestrator
        .repository()
        .unwrap()
        .list_verification_artifacts(100)
        .unwrap();
    assert!(!persisted.is_empty());
    assert!(persisted.len() <= artifacts.len());
    let unique_ids: std::collections::BTreeSet<&str> = artifacts
        .iter()
        .map(|artifact| artifact.id.as_str())
        .collect();
    assert_eq!(persisted.len(), unique_ids.len());
}

#[test]
fn rejected_lean_artifacts_never_promote() {
    let mut orchestrator =
        ReasoningOrchestrator::new().with_lean_verifier(Box::new(MockLeanVerifier::rejecting()));
    let mut result = orchestrator
        .invoke_operator(
            &lemma_call(),
            mathmind_core::schemas::ResourceBudget::default(),
        )
        .unwrap();
    let artifacts = orchestrator
        .verify_operator_result(&mut result, 10.0)
        .unwrap();
    assert!(!artifacts.is_empty());
    assert!(artifacts.iter().all(|artifact| !artifact.verified));
    assert_ne!(result.verification_status(), VerificationStatus::Verified);
    assert!(
        result
            .candidates()
            .iter()
            .all(|candidate| candidate.verification_status != VerificationStatus::Verified)
    );
    assert!(
        result
            .limitations()
            .iter()
            .any(|limitation| limitation.contains("Lean verification rejected"))
    );
}

#[test]
fn failing_lean_backend_is_recorded_as_a_limitation() {
    let mut orchestrator =
        ReasoningOrchestrator::new().with_lean_verifier(Box::new(MockLeanVerifier::failing()));
    let mut result = orchestrator
        .invoke_operator(
            &lemma_call(),
            mathmind_core::schemas::ResourceBudget::default(),
        )
        .unwrap();
    let artifacts = orchestrator
        .verify_operator_result(&mut result, 10.0)
        .unwrap();
    assert!(artifacts.is_empty());
    assert!(result.limitations().iter().any(|limitation| {
        limitation.contains("could not run") && limitation.contains("mock Lean backend")
    }));
    assert_ne!(result.verification_status(), VerificationStatus::Verified);
}

#[test]
fn lean_verification_respects_remaining_budget() {
    let mut orchestrator =
        ReasoningOrchestrator::new().with_lean_verifier(Box::new(MockLeanVerifier::accepting()));
    let mut result = orchestrator
        .invoke_operator(
            &lemma_call(),
            mathmind_core::schemas::ResourceBudget::default(),
        )
        .unwrap();
    let artifacts = orchestrator
        .verify_operator_result(&mut result, 0.0)
        .unwrap();
    assert!(artifacts.is_empty());
    assert!(
        result
            .limitations()
            .iter()
            .any(|limitation| limitation.contains("wall-time budget exhausted"))
    );
}

// ---------------------------------------------------------------------------
// Learning layer feedback into path ranking
// ---------------------------------------------------------------------------

#[test]
fn recorded_runs_feed_path_ranking() {
    let repository = KnowledgeRepository::open_in_memory().unwrap();
    let mut orchestrator = ReasoningOrchestrator::new().with_repository(repository);
    orchestrator.orchestrate(&request("x^2 - 1")).unwrap();

    let ranking = orchestrator
        .invoke_operator(
            &OperatorCall::RankReasoningPaths(RankReasoningPathsInput {
                problem: problem(json!({"expression": "x^2 - 1"})),
                ..Default::default()
            }),
            mathmind_core::schemas::ResourceBudget::default(),
        )
        .unwrap();
    assert_eq!(ranking.operator(), OperatorKind::RankReasoningPaths);
    assert_eq!(ranking.candidates().len(), 5);
    assert_eq!(
        ranking.evidence()[0].data["total_learning_runs"],
        json!(
            orchestrator
                .repository()
                .unwrap()
                .list_operator_executions(100)
                .unwrap()
                .len()
                .saturating_sub(1)
        )
    );
}

#[test]
fn learning_layer_scores_only_recorded_runs() {
    let layer = LearningLayer::new();
    let telemetry = layer.get_telemetry(None, None).unwrap();
    let (score, factors) =
        layer.score_operator(ProblemClass::General, "experiment", 0.5, &telemetry);
    assert_eq!(score, 0.5);
    assert_eq!(factors[2].factor, "ucb_exploration");
    assert_eq!(factors[2].value, 0.0);
}

// ---------------------------------------------------------------------------
// Budgets, cancellation and direct execution
// ---------------------------------------------------------------------------

#[test]
fn cancelled_orchestration_returns_a_cancellation_error() {
    let mut orchestrator = ReasoningOrchestrator::new();
    let token = CancellationToken::new();
    token.cancel_with_reason("client aborted");
    let error = orchestrator
        .orchestrate_with_cancellation(&request("x + 1"), Some(&token))
        .unwrap_err();
    assert!(error.is_cancelled());
    assert!(error.to_string().contains("client aborted"));
}

#[test]
fn tiny_wall_budget_is_reported_as_budget_exceeded() {
    let mut orchestrator = ReasoningOrchestrator::new();
    let mut request = request("x + 1");
    request.budget.max_wall_time_s = 0.05;
    let error = orchestrator.orchestrate(&request).unwrap_err();
    assert!(error.is_budget_exceeded());
    assert_eq!(error.error_code(), "BUDGET_EXCEEDED");
    assert_eq!(error.http_status(), 408);
}

#[test]
fn direct_operator_execution_returns_the_typed_contract() {
    let context = mathmind_orchestrator::OperatorContext::new();
    let result = execute_operator(
        &OperatorCall::AnalyzeStructure(mathmind_core::schemas::AnalyzeStructureInput {
            expression: Some("x^2 + 2*x + 1".to_owned()),
            ..Default::default()
        }),
        &context,
    )
    .unwrap();
    assert_eq!(result.operator(), OperatorKind::AnalyzeStructure);
    assert_eq!(result.verification_status(), VerificationStatus::Candidate);
    assert!(!result.candidates().is_empty());
    assert!(!result.evidence().is_empty());
    assert!(result.cost().wall_ms >= 0.0);
    assert!(result.reproducibility().random_seed.is_some());
    assert!(!result.next_ops().is_empty());
    assert!(
        result
            .limitations()
            .iter()
            .any(|limitation| limitation.contains("not measured"))
    );
}

#[test]
fn classifier_drives_the_request_contract() {
    let classification = classify_problem(&problem(json!({"sequence": [1, 2, 4, 8]})), None);
    assert_eq!(
        classification.problem_class,
        ProblemClass::RecurrenceSequence
    );
    let request = OrchestrateRequest {
        problem: problem(json!({"sequence": [1, 2, 4, 8]})),
        ..Default::default()
    };
    request.validate().unwrap();
    assert_eq!(request.seed, 20_261_215);
    assert_eq!(request.max_steps, 5);
}

#[test]
fn parameter_values_reach_the_experiment_operator() {
    let mut parameters = BTreeMap::new();
    parameters.insert(
        "x".to_owned(),
        ParameterValues::List(vec![json!(1), json!(2), json!(3), json!(4)]),
    );
    let orchestrator_context = mathmind_orchestrator::OperatorContext::new();
    let result = execute_operator(
        &OperatorCall::Experiment(mathmind_core::schemas::ExperimentInput {
            expression: "x^2".to_owned(),
            parameters,
            ..Default::default()
        }),
        &orchestrator_context,
    )
    .unwrap();
    assert_eq!(
        result.reproducibility().output["experiment_summary"]["total_evaluations"],
        json!(4)
    );
    assert_ne!(result.verification_status(), VerificationStatus::Verified);
}

#[test]
fn verified_findings_are_stored_only_with_a_matching_artifact() {
    let repository = KnowledgeRepository::open_in_memory().unwrap();
    let mut orchestrator = ReasoningOrchestrator::new().with_repository(repository);
    let artifact = VerificationArtifactDTO {
        id: "artifact-verified-1".to_owned(),
        knowledge_item_id: None,
        backend: "lean4".to_owned(),
        theorem_name: "MathMind.x_add_zero".to_owned(),
        expected_statement: "x + 0 = x".to_owned(),
        exit_code: 0,
        stdout: String::new(),
        stderr: String::new(),
        has_sorry: false,
        forbidden_constructs: Vec::new(),
        axioms_used: Vec::new(),
        unintended_axioms: Vec::new(),
        statement_matched: true,
        verified: true,
        environment: JsonMap::new(),
        created_at: "2026-12-20T00:00:00Z".to_owned(),
    };
    orchestrator
        .repository_mut()
        .unwrap()
        .save_verification_artifact(&artifact)
        .unwrap();

    let response = verified_response(&artifact.id);
    assert_eq!(orchestrator.persist_findings(&response).unwrap(), 1);
    let stored = orchestrator
        .repository()
        .unwrap()
        .list_items(Some(KnowledgeTier::VerifiedKnowledge), None, None, 10, 0)
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].verification_status, VerificationStatus::Verified);
    assert_eq!(
        stored[0].verification_artifact_id.as_deref(),
        Some("artifact-verified-1")
    );

    // A verified claim without its artifact must be rejected, never stored.
    let unbacked = verified_response("artifact-that-does-not-exist");
    let error = orchestrator.persist_findings(&unbacked).unwrap_err();
    assert_eq!(error.error_code(), "TIER_PROMOTION_ERROR");
}
