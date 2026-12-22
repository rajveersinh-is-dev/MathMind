//! Integration tests for the orchestration crate: the adaptive engine, the
//! UCB1 learning layer over real SQLite telemetry, Knowledge Memory, Lean
//! verification gating, budgets and cancellation.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mathmind_core::schemas::{
    CandidateResult, ComputationalCost, DuplicatePolicy, ExecutionEnvironment,
    GenerateIntermediateLemmasInput, JsonMap, KnowledgeCreateRequest, LeanVerifyRequest,
    OperatorOutput, OrchestrateResponse, OrchestrationCheckpoint, OrchestrationStep,
    ParameterValues, RankReasoningPathsInput, ReproducibilityMetadata, ResourceBudget,
};
use mathmind_core::{KnowledgeTier, ProblemClass, VerificationArtifactDTO, VerificationStatus};
use mathmind_knowledge::{KnowledgeError, KnowledgeRepository, LeanVerifier};
use mathmind_lean::CancellationToken;
use mathmind_orchestrator::{
    CancellableLeanVerifier, LearningLayer, OperatorCall, OperatorKind, OrchestrateRequest,
    OrchestratorConfig, ReasoningOrchestrator, classify_problem, combine_step_findings,
    execute_operator, tier_for_status,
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
        checkpoint: None,
    }
}

/// One recorded Lean verifier call.
#[derive(Debug, Clone, PartialEq)]
struct LeanCallRecord {
    timeout_s: f64,
    has_token: bool,
    token_cancelled: bool,
}

/// A single field the mock deliberately breaks to test the promotion gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArtifactDefect {
    WrongBackend,
    NonZeroExit,
    Sorry,
    ForbiddenConstruct,
    UnintendedAxiom,
    NonStandardAxiom,
    WrongTheoremName,
    WrongExpectedStatement,
    StatementNotMatched,
    NotVerified,
}

/// Verifier that accepts, rejects or fails on demand, optionally breaking one
/// artifact field, sleeping, and recording every call.
struct MockLeanVerifier {
    accept: bool,
    fail: bool,
    defect: Option<ArtifactDefect>,
    delay_ms: u64,
    log: Option<Arc<Mutex<Vec<LeanCallRecord>>>>,
}

impl MockLeanVerifier {
    fn accepting() -> Self {
        Self {
            accept: true,
            fail: false,
            defect: None,
            delay_ms: 0,
            log: None,
        }
    }

    fn rejecting() -> Self {
        Self {
            accept: false,
            ..Self::accepting()
        }
    }

    fn failing() -> Self {
        Self {
            fail: true,
            ..Self::accepting()
        }
    }

    fn with_defect(mut self, defect: ArtifactDefect) -> Self {
        self.defect = Some(defect);
        self
    }

    fn with_delay_ms(mut self, delay_ms: u64) -> Self {
        self.delay_ms = delay_ms;
        self
    }

    fn with_log(mut self, log: Arc<Mutex<Vec<LeanCallRecord>>>) -> Self {
        self.log = Some(log);
        self
    }

    fn run(
        &self,
        request: &LeanVerifyRequest,
        cancellation: Option<&CancellationToken>,
    ) -> mathmind_knowledge::Result<VerificationArtifactDTO> {
        if let Some(log) = &self.log {
            log.lock().expect("call log").push(LeanCallRecord {
                timeout_s: request.timeout_s,
                has_token: cancellation.is_some(),
                token_cancelled: cancellation.is_some_and(CancellationToken::is_cancelled),
            });
        }
        if self.delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(self.delay_ms));
        }
        if self.fail {
            return Err(KnowledgeError::Domain(
                mathmind_core::MathMindError::verification("mock Lean backend is unavailable"),
            ));
        }
        let mut artifact = VerificationArtifactDTO {
            id: format!("artifact-{}", request.theorem_name),
            knowledge_item_id: request.knowledge_item_id.clone(),
            backend: "lean4".to_owned(),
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
        };
        match self.defect {
            None => {}
            Some(ArtifactDefect::WrongBackend) => artifact.backend = "lean".to_owned(),
            Some(ArtifactDefect::NonZeroExit) => artifact.exit_code = 1,
            Some(ArtifactDefect::Sorry) => artifact.has_sorry = true,
            Some(ArtifactDefect::ForbiddenConstruct) => {
                artifact.forbidden_constructs = vec!["#eval".to_owned()];
            }
            Some(ArtifactDefect::UnintendedAxiom) => {
                artifact.unintended_axioms = vec!["sorryAx".to_owned()];
            }
            Some(ArtifactDefect::NonStandardAxiom) => {
                artifact.axioms_used = vec!["propext".to_owned(), "evilAx".to_owned()];
            }
            Some(ArtifactDefect::WrongTheoremName) => {
                artifact.theorem_name = "some_other_theorem".to_owned();
            }
            Some(ArtifactDefect::WrongExpectedStatement) => {
                artifact.expected_statement = "False".to_owned();
            }
            Some(ArtifactDefect::StatementNotMatched) => artifact.statement_matched = false,
            Some(ArtifactDefect::NotVerified) => artifact.verified = false,
        }
        Ok(artifact)
    }
}

impl LeanVerifier for MockLeanVerifier {
    fn verify(
        &self,
        request: &LeanVerifyRequest,
    ) -> mathmind_knowledge::Result<VerificationArtifactDTO> {
        self.run(request, None)
    }
}

impl CancellableLeanVerifier for MockLeanVerifier {
    fn verify_with_cancellation(
        &self,
        request: &LeanVerifyRequest,
        cancellation: Option<&CancellationToken>,
    ) -> mathmind_knowledge::Result<VerificationArtifactDTO> {
        self.run(request, cancellation)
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

fn lean_candidate(index: usize) -> CandidateResult {
    let statement = format!("x + {index} = x + {index}");
    CandidateResult {
        id: format!("lean-candidate-{index}"),
        title: format!("Lean candidate {index}"),
        domain: "algebra".to_owned(),
        expression: statement.clone(),
        canonical_form: statement.clone(),
        score: 0.5,
        verification_status: VerificationStatus::Candidate,
        holding_conditions: Vec::new(),
        formalizable_lean: Some(format!(
            "theorem lean_candidate_{index} : x + {index} = x + {index} := by ring"
        )),
        metadata: JsonMap::new(),
    }
}

fn operator_result_with_lean_candidates(count: usize) -> mathmind_orchestrator::OperatorResult {
    let output = OperatorOutput {
        operation_id: "op-lean".to_owned(),
        operator_name: "generate_intermediate_lemmas".to_owned(),
        input_summary: "deadline test".to_owned(),
        candidates: (0..count).map(lean_candidate).collect(),
        mathematical_explanations: Vec::new(),
        verification_status: VerificationStatus::Candidate,
        evidence: Vec::new(),
        computational_cost: ComputationalCost {
            wall_ms: 0.0,
            cpu_ms: 0.0,
            iterations: 1,
            memory_peak_mb: 0.0,
        },
        known_limitations: Vec::new(),
        reproducibility: reproducibility(VerificationStatus::Candidate),
        suggested_next_operations: Vec::new(),
    };
    mathmind_orchestrator::OperatorResult::new(OperatorKind::GenerateIntermediateLemmas, output)
}

fn create_knowledge_item(
    repository: &mut KnowledgeRepository,
    tier: KnowledgeTier,
    status: VerificationStatus,
    statement: &str,
) {
    let request = KnowledgeCreateRequest {
        title: statement.to_owned(),
        domain: "algebra".to_owned(),
        tier,
        verification_status: status,
        statement_text: statement.to_owned(),
        canonical_form: Some(statement.to_owned()),
        structural_fingerprint: None,
        payload: JsonMap::new(),
        reproducibility: reproducibility(status),
        verification_artifact_id: None,
        dependencies: Vec::new(),
        on_duplicate: DuplicatePolicy::ReturnExisting,
    };
    repository.create_item(&request).unwrap();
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
    // Bare-header lemma candidates now go through proof attempts; the
    // rejection is recorded per attempted tactic instead of one line.
    assert!(
        result.limitations().iter().any(|limitation| {
            limitation.contains("Proof attempts for") && limitation.contains("omega rejected")
        }),
        "{:?}",
        result.limitations()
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

// ---------------------------------------------------------------------------
// Wave 22 orchestrator regressions (W22-O-01 .. W22-O-07)
// ---------------------------------------------------------------------------

#[test]
fn lean_verification_shares_one_deadline_across_candidates() {
    let log: Arc<Mutex<Vec<LeanCallRecord>>> = Arc::new(Mutex::new(Vec::new()));
    let mut orchestrator = ReasoningOrchestrator::new().with_cancellable_lean_verifier(Box::new(
        MockLeanVerifier::accepting()
            .with_delay_ms(400)
            .with_log(log.clone()),
    ));
    let mut result = operator_result_with_lean_candidates(3);
    let artifacts = orchestrator
        .verify_operator_result(&mut result, 1.0)
        .unwrap();
    assert!(!artifacts.is_empty());

    let calls = log.lock().unwrap().clone();
    assert!(
        calls.len() >= 2,
        "expected several Lean calls, got {calls:?}"
    );
    for window in calls.windows(2) {
        assert!(
            window[1].timeout_s < window[0].timeout_s,
            "each candidate must receive the remaining budget, not the first one: {calls:?}"
        );
    }
    assert!(
        calls.iter().all(|call| call.timeout_s <= 1.0 + 1e-9),
        "no candidate may exceed the orchestration's remaining budget: {calls:?}"
    );
    assert!(
        result
            .limitations()
            .iter()
            .any(|limitation| limitation.contains("wall-time budget exhausted")),
        "{:?}",
        result.limitations()
    );
}

#[test]
fn lean_verification_threads_cancellation_into_the_verifier() {
    let log: Arc<Mutex<Vec<LeanCallRecord>>> = Arc::new(Mutex::new(Vec::new()));
    let token = CancellationToken::new();
    let mut orchestrator = ReasoningOrchestrator::new().with_cancellable_lean_verifier(Box::new(
        MockLeanVerifier::accepting().with_log(log.clone()),
    ));
    let mut result = operator_result_with_lean_candidates(1);
    orchestrator
        .verify_operator_result_with_cancellation(&mut result, 30.0, Some(&token))
        .unwrap();

    let calls = log.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].has_token, "the token must reach the verifier");
    assert!(!calls[0].token_cancelled);

    token.cancel_with_reason("client aborted");
    let mut result = operator_result_with_lean_candidates(1);
    let error = orchestrator
        .verify_operator_result_with_cancellation(&mut result, 30.0, Some(&token))
        .unwrap_err();
    assert!(error.is_cancelled());
    assert_eq!(error.error_code(), "OPERATION_CANCELLED");
}

#[test]
fn promotion_gate_rechecks_the_full_artifact_contract() {
    let cases = [
        (ArtifactDefect::WrongBackend, "backend="),
        (ArtifactDefect::NonZeroExit, "exit_code=1"),
        (ArtifactDefect::Sorry, "has_sorry=true"),
        (ArtifactDefect::ForbiddenConstruct, "forbidden_constructs="),
        (ArtifactDefect::UnintendedAxiom, "unintended_axioms="),
        (ArtifactDefect::NonStandardAxiom, "non_standard_axioms="),
        (ArtifactDefect::WrongTheoremName, "theorem_name="),
        (
            ArtifactDefect::WrongExpectedStatement,
            "expected_statement=",
        ),
        (
            ArtifactDefect::StatementNotMatched,
            "statement_matched=false",
        ),
        (ArtifactDefect::NotVerified, "verified=false"),
    ];
    for (defect, expected) in cases {
        let mut orchestrator = ReasoningOrchestrator::new().with_cancellable_lean_verifier(
            Box::new(MockLeanVerifier::accepting().with_defect(defect)),
        );
        let mut result = operator_result_with_lean_candidates(1);
        let artifacts = orchestrator
            .verify_operator_result(&mut result, 10.0)
            .unwrap();
        assert_eq!(artifacts.len(), 1, "the artifact is still returned");
        assert_ne!(
            result.verification_status(),
            VerificationStatus::Verified,
            "defect {defect:?} must not promote"
        );
        assert!(
            result
                .candidates()
                .iter()
                .all(|candidate| candidate.verification_status != VerificationStatus::Verified),
            "defect {defect:?} promoted a candidate"
        );
        assert!(
            result.limitations().iter().any(|limitation| {
                limitation.contains("Lean verification rejected") && limitation.contains(expected)
            }),
            "defect {defect:?}: {:?}",
            result.limitations()
        );
    }
}

#[test]
fn pre_verified_candidate_is_downgraded_before_lean_verification() {
    let mut orchestrator = ReasoningOrchestrator::new()
        .with_cancellable_lean_verifier(Box::new(MockLeanVerifier::rejecting()));
    let mut result = operator_result_with_lean_candidates(1);
    for candidate in result.output_mut().candidates.iter_mut() {
        candidate.verification_status = VerificationStatus::Verified;
    }
    result.output_mut().verification_status = VerificationStatus::Verified;
    orchestrator
        .verify_operator_result(&mut result, 10.0)
        .unwrap();
    assert_eq!(
        result.candidates()[0].verification_status,
        VerificationStatus::Candidate
    );
    assert_eq!(
        result.verification_status(),
        VerificationStatus::Candidate,
        "the aggregate label must be downgraded too"
    );
    assert!(
        result
            .limitations()
            .iter()
            .any(|limitation| limitation.contains("claimed VERIFIED before this Lean check")),
        "{:?}",
        result.limitations()
    );
    assert!(
        result
            .limitations()
            .iter()
            .any(|limitation| limitation.contains("Aggregate output claimed VERIFIED")),
        "{:?}",
        result.limitations()
    );
}

#[test]
fn orchestration_caps_cumulative_iterations() {
    let mut orchestrator = ReasoningOrchestrator::new();
    let mut request = request("x^2 - 1");
    request.max_steps = 5;
    request.budget.max_iterations = 1;
    match orchestrator.orchestrate(&request) {
        Ok(response) => {
            assert!(response.steps.len() <= 1);
            assert_eq!(
                response.reproducibility.output["budget_exhausted"],
                json!(true)
            );
        }
        Err(error) => assert!(error.is_budget_exceeded(), "{error}"),
    }
}

#[test]
fn operator_output_bytes_are_enforced() {
    let context = mathmind_orchestrator::OperatorContext::new().with_budget(ResourceBudget {
        max_output_bytes: 1024,
        ..Default::default()
    });
    let error = execute_operator(
        &OperatorCall::RankReasoningPaths(RankReasoningPathsInput {
            problem: problem(json!({"expression": "x^2 - 1"})),
            ..Default::default()
        }),
        &context,
    )
    .unwrap_err();
    assert!(error.is_budget_exceeded());
    assert!(error.to_string().contains("output_bytes"), "{error}");
}

#[test]
fn knowledge_queries_never_return_rejected_tier_hits() {
    let mut repository = KnowledgeRepository::open_in_memory().unwrap();
    create_knowledge_item(
        &mut repository,
        KnowledgeTier::CandidateKnowledge,
        VerificationStatus::Candidate,
        "x + 0 = x",
    );
    create_knowledge_item(
        &mut repository,
        KnowledgeTier::RejectedOrInvalidResults,
        VerificationStatus::Refuted,
        "x + 0 = x",
    );
    let orchestrator = ReasoningOrchestrator::new().with_repository(repository);
    let hits = orchestrator.query_knowledge("x + 0 = x", 10).unwrap();
    assert!(!hits.is_empty());
    assert!(
        hits.iter()
            .all(|hit| hit.tier != "REJECTED_OR_INVALID_RESULTS")
    );
    assert!(
        hits.iter()
            .all(|hit| hit.verification_status != VerificationStatus::Refuted)
    );
}

#[test]
fn finding_merge_keys_distinguish_domains_and_statements() {
    let candidate =
        |id: &str, domain: &str, canonical: &str, expression: &str, artifact: Option<&str>| {
            let mut metadata = JsonMap::new();
            if let Some(artifact) = artifact {
                metadata.insert("artifact_id".to_owned(), json!(artifact));
            }
            CandidateResult {
                id: id.to_owned(),
                title: id.to_owned(),
                domain: domain.to_owned(),
                expression: expression.to_owned(),
                canonical_form: canonical.to_owned(),
                score: 0.5,
                verification_status: VerificationStatus::Candidate,
                holding_conditions: Vec::new(),
                formalizable_lean: None,
                metadata,
            }
        };
    let step = |index: u32, candidates: Vec<CandidateResult>| OrchestrationStep {
        step_index: index,
        operator_name: "analyze_structure".to_owned(),
        rationale_breakdown: Vec::new(),
        output: OperatorOutput {
            operation_id: format!("op-{index}"),
            operator_name: "analyze_structure".to_owned(),
            input_summary: String::new(),
            candidates,
            mathematical_explanations: Vec::new(),
            verification_status: VerificationStatus::Candidate,
            evidence: Vec::new(),
            computational_cost: ComputationalCost {
                wall_ms: 0.0,
                cpu_ms: 0.0,
                iterations: 1,
                memory_peak_mb: 0.0,
            },
            known_limitations: Vec::new(),
            reproducibility: reproducibility(VerificationStatus::Candidate),
            suggested_next_operations: Vec::new(),
        },
    };
    let steps = vec![
        step(
            0,
            vec![candidate("a", "algebra", "x^2", "x*x", Some("artifact-a"))],
        ),
        step(
            1,
            vec![candidate("b", "geometry", "x^2", "x*x", Some("artifact-b"))],
        ),
        step(2, vec![candidate("c", "algebra", "x^2", "x + x - x", None)]),
        step(
            3,
            vec![candidate("d", "algebra", "x^2", "x*x", Some("artifact-d"))],
        ),
    ];
    let combined = combine_step_findings(&steps);
    assert_eq!(
        combined.candidates.len(),
        3,
        "different domains or statements must not merge: {:?}",
        combined.candidates
    );
    let merged = combined
        .candidates
        .iter()
        .find(|candidate| candidate.domain == "algebra" && candidate.expression == "x*x")
        .unwrap();
    assert_eq!(merged.metadata["artifact_id"], json!("artifact-a"));
    assert_eq!(
        merged.metadata["merged_artifact_ids"],
        json!(["artifact-d"])
    );
}

// ---------------------------------------------------------------------------
// Checkpoint / resume (Evolution Wave 3)
// ---------------------------------------------------------------------------

#[test]
fn checkpoint_resume_skips_completed_steps_and_rejects_mismatch() {
    let mut orchestrator = ReasoningOrchestrator::new();

    let mut first = request("x^2 - 1");
    first.max_steps = 1;
    let first_response = orchestrator.orchestrate(&first).unwrap();
    assert_eq!(first_response.steps.len(), 1);
    let checkpoint = first_response
        .checkpoint
        .clone()
        .expect("checkpoint emitted after completed step");
    assert_eq!(checkpoint.steps.len(), 1);
    assert_eq!(checkpoint.executed_signatures.len(), 1);

    let mut resumed = request("x^2 - 1");
    resumed.max_steps = 3;
    resumed.checkpoint = Some(checkpoint.clone());
    let resumed_response = orchestrator.orchestrate(&resumed).unwrap();
    assert!(
        resumed_response.steps.len() > 1,
        "resume should execute additional steps, got {}",
        resumed_response.steps.len()
    );
    // The completed step is carried over verbatim, not re-executed.
    assert_eq!(
        resumed_response.steps[0].operator_name,
        first_response.steps[0].operator_name
    );
    assert_eq!(
        resumed_response.steps[0].output.operation_id,
        first_response.steps[0].output.operation_id
    );
    assert!(
        resumed_response
            .summary
            .contains("Resumed from a checkpoint")
    );
    let final_checkpoint = resumed_response
        .checkpoint
        .expect("checkpoint emitted on resumed run");
    assert_eq!(
        final_checkpoint.executed_signatures.len(),
        resumed_response.steps.len()
    );
    assert!(
        final_checkpoint
            .executed_signatures
            .contains(&checkpoint.executed_signatures[0])
    );

    // A checkpoint from a different problem must be refused.
    let mut mismatched = request("y^2 - 1");
    mismatched.max_steps = 2;
    mismatched.checkpoint = Some(checkpoint);
    let error = orchestrator.orchestrate(&mismatched).unwrap_err();
    assert!(
        error.to_string().contains("fingerprint"),
        "unexpected error: {error}"
    );
}

#[test]
fn checkpoint_sink_receives_snapshot_after_each_step() {
    let captured: Arc<Mutex<Vec<OrchestrationCheckpoint>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_capture = captured.clone();
    let mut orchestrator = ReasoningOrchestrator::new().with_checkpoint_sink(Arc::new(
        move |checkpoint: &OrchestrationCheckpoint| {
            sink_capture.lock().unwrap().push(checkpoint.clone());
        },
    ));

    let mut req = request("x^2 - 1");
    req.max_steps = 2;
    let response = orchestrator.orchestrate(&req).unwrap();

    let snapshots = captured.lock().unwrap();
    assert_eq!(snapshots.len(), response.steps.len());
    assert_eq!(snapshots.last().unwrap().steps.len(), response.steps.len());
    assert_eq!(snapshots[0].steps.len(), 1);
}
