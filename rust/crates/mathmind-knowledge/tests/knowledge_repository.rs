//! Integration tests for the knowledge repository: four tiers,
//! anti-conflation, statement binding, dedup/versioning, DAG traversal, hybrid
//! search, checksummed export/import, and auxiliary CRUD.

use mathmind_core::schemas::{DependencyEdgeInput, DuplicatePolicy, ExecutionEnvironment, JsonMap};
use mathmind_core::{
    KnowledgeCreateRequest, KnowledgeItemDTO, KnowledgeTier, LeanVerifyRequest,
    ReproducibilityMetadata, VerificationArtifactDTO, VerificationStatus,
};
use mathmind_knowledge::{
    JobStatus, KnowledgeDependencyEdge, KnowledgeError, KnowledgeExportBundle, KnowledgeRepository,
    KnowledgeSearchRequest, NewExperiment, NewOperatorExecution, compute_bundle_checksum,
    compute_structural_fingerprint, reconcile_orphaned_jobs,
};
use serde_json::json;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn reproducibility() -> ReproducibilityMetadata {
    ReproducibilityMetadata {
        input: json!({"expression": "x + 0"}),
        algorithm: "test_algorithm".to_owned(),
        algorithm_version: "0.1.0".to_owned(),
        parameters: JsonMap::new(),
        random_seed: Some(42),
        output: json!({"ok": true}),
        execution_environment: ExecutionEnvironment {
            python_version: "3.12.0".to_owned(),
            platform: "test".to_owned(),
            sympy_version: "1.14.0".to_owned(),
            numpy_version: "2.0.0".to_owned(),
            scipy_version: "1.14.0".to_owned(),
            networkx_version: "3.3".to_owned(),
            lean_version: None,
            mathlib_available: false,
            sandboxed: true,
        },
        verification_status: VerificationStatus::Candidate,
        intermediate_artifacts: Vec::new(),
        timestamp: "2026-12-20T00:00:00.000000+00:00".to_owned(),
        duration_ms: 1.5,
    }
}

fn base_request(
    tier: KnowledgeTier,
    status: VerificationStatus,
    statement: &str,
) -> KnowledgeCreateRequest {
    KnowledgeCreateRequest {
        title: format!("item {statement}"),
        domain: "algebra".to_owned(),
        tier,
        verification_status: status,
        statement_text: statement.to_owned(),
        canonical_form: None,
        structural_fingerprint: None,
        payload: JsonMap::new(),
        reproducibility: reproducibility(),
        verification_artifact_id: None,
        dependencies: Vec::new(),
        on_duplicate: DuplicatePolicy::ReturnExisting,
    }
}

fn candidate_request(statement: &str) -> KnowledgeCreateRequest {
    base_request(
        KnowledgeTier::CandidateKnowledge,
        VerificationStatus::Candidate,
        statement,
    )
}

fn artifact(id: &str, expected_statement: &str) -> VerificationArtifactDTO {
    VerificationArtifactDTO {
        id: id.to_owned(),
        knowledge_item_id: None,
        backend: "lean4".to_owned(),
        theorem_name: "test_theorem".to_owned(),
        expected_statement: expected_statement.to_owned(),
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
        created_at: "2026-12-20T00:00:00.000000+00:00".to_owned(),
    }
}

fn verified_request(
    statement: &str,
    artifact_id: &str,
    canonical_form: Option<&str>,
) -> KnowledgeCreateRequest {
    KnowledgeCreateRequest {
        tier: KnowledgeTier::VerifiedKnowledge,
        verification_status: VerificationStatus::Verified,
        canonical_form: canonical_form.map(str::to_owned),
        verification_artifact_id: Some(artifact_id.to_owned()),
        ..base_request(
            KnowledgeTier::VerifiedKnowledge,
            VerificationStatus::Verified,
            statement,
        )
    }
}

fn repo() -> KnowledgeRepository {
    KnowledgeRepository::open_in_memory().unwrap()
}

fn assert_domain_code(error: &KnowledgeError, code: &str) {
    assert_eq!(
        error
            .as_domain()
            .map(mathmind_core::MathMindError::error_code),
        Some(code),
        "{error}"
    );
}

// ---------------------------------------------------------------------------
// Anti-conflation and the four tiers
// ---------------------------------------------------------------------------

#[test]
fn anti_conflation_and_four_tiers() {
    let mut repo = repo();

    // CANDIDATE cannot be stored in VERIFIED_KNOWLEDGE.
    let error = repo
        .create_item(&base_request(
            KnowledgeTier::VerifiedKnowledge,
            VerificationStatus::Candidate,
            "x + 0 = x",
        ))
        .unwrap_err();
    assert_domain_code(&error, "TIER_PROMOTION_ERROR");

    // VERIFIED without an artifact cannot be stored.
    let error = repo
        .create_item(&base_request(
            KnowledgeTier::VerifiedKnowledge,
            VerificationStatus::Verified,
            "x + 0 = x",
        ))
        .unwrap_err();
    assert_domain_code(&error, "TIER_PROMOTION_ERROR");

    // A failing artifact cannot unlock VERIFIED_KNOWLEDGE.
    let mut bad = artifact("va_bad_1", "1 = 2");
    bad.verified = false;
    bad.has_sorry = true;
    bad.forbidden_constructs = vec!["sorry".to_owned()];
    bad.statement_matched = false;
    bad.exit_code = 1;
    repo.save_verification_artifact(&bad).unwrap();
    let error = repo
        .create_item(&verified_request("1 = 2", &bad.id, None))
        .unwrap_err();
    assert_domain_code(&error, "TIER_PROMOTION_ERROR");

    // A non-standard axiom also blocks the verified tier.
    let mut axiomed = artifact("va_axiom_1", "x + 0 = x");
    axiomed.axioms_used = vec!["propext".to_owned(), "Classical.em".to_owned()];
    repo.save_verification_artifact(&axiomed).unwrap();
    let error = repo
        .create_item(&verified_request("x + 0 = x", &axiomed.id, None))
        .unwrap_err();
    assert_domain_code(&error, "TIER_PROMOTION_ERROR");

    // All four tiers accept their compatible status.
    let candidate = repo
        .create_item(&candidate_request("a + b = b + a"))
        .unwrap();
    let experimental = repo
        .create_item(&base_request(
            KnowledgeTier::ExperimentalEvidence,
            VerificationStatus::Experimental,
            "n^2 >= n",
        ))
        .unwrap();
    let refuted = repo
        .create_item(&base_request(
            KnowledgeTier::RejectedOrInvalidResults,
            VerificationStatus::Refuted,
            "x^2 > x",
        ))
        .unwrap();

    let good = artifact("va_pass_1", "forall (n : Nat), n + 0 = n");
    repo.save_verification_artifact(&good).unwrap();
    let verified = repo
        .create_item(&verified_request(
            "forall (n : Nat), n + 0 = n",
            &good.id,
            None,
        ))
        .unwrap();
    assert_eq!(
        [
            candidate.tier,
            experimental.tier,
            refuted.tier,
            verified.tier
        ]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len(),
        4
    );

    // The artifact was bound to the item that used it.
    assert_eq!(
        repo.get_verification_artifact(&good.id)
            .unwrap()
            .knowledge_item_id,
        Some(verified.id.clone())
    );
}

#[test]
fn verified_canonical_form_is_derived_from_the_statement() {
    let mut repo = repo();
    let good = artifact("va_canon", "x + 0 = x");
    repo.save_verification_artifact(&good).unwrap();
    // A misleading client alias must not be stored for a verified item.
    let item = repo
        .create_item(&verified_request(
            "x + 0 = x",
            &good.id,
            Some("Riemann hypothesis"),
        ))
        .unwrap();
    assert_eq!(item.canonical_form, "x + 0 = x");
    // Non-verified items keep the (trimmed) alias.
    let candidate = repo
        .create_item(&KnowledgeCreateRequest {
            canonical_form: Some("  alias form  ".to_owned()),
            ..candidate_request("a = a")
        })
        .unwrap();
    assert_eq!(candidate.canonical_form, "alias form");
}

// ---------------------------------------------------------------------------
// Artifact-to-claim binding
// ---------------------------------------------------------------------------

#[test]
fn artifact_must_prove_the_claim_statement() {
    let mut repo = repo();
    let one_equals_one = artifact("va_trivial", "1 = 1");
    repo.save_verification_artifact(&one_equals_one).unwrap();

    // A genuine 1 = 1 artifact must not certify an unrelated claim, even when
    // the client supplies 1 = 1 as the canonical alias.
    let error = repo
        .create_item(&verified_request(
            "forall n : Nat, n + n = 2 * n",
            &one_equals_one.id,
            Some("1 = 1"),
        ))
        .unwrap_err();
    assert_domain_code(&error, "TIER_PROMOTION_ERROR");

    // Matching after whitespace normalization is accepted.
    let spaced = artifact("va_spaced", "forall (n : Nat),   n + 0 = n");
    repo.save_verification_artifact(&spaced).unwrap();
    repo.create_item(&verified_request(
        "forall (n : Nat), n + 0 = n",
        &spaced.id,
        None,
    ))
    .unwrap();

    // An artifact already bound to another item cannot certify this one.
    let mut bound = artifact("va_bound", "p = p");
    bound.knowledge_item_id = Some("ki_someone_else".to_owned());
    repo.save_verification_artifact(&bound).unwrap();
    let error = repo
        .create_item(&verified_request("p = p", &bound.id, None))
        .unwrap_err();
    assert_domain_code(&error, "TIER_PROMOTION_ERROR");

    // A statement recorded as a Lean declaration matches its proposition body.
    let declaration = artifact("va_decl", "n + 0 = n");
    repo.save_verification_artifact(&declaration).unwrap();
    repo.create_item(&verified_request(
        "theorem nat_add_zero : n + 0 = n",
        &declaration.id,
        None,
    ))
    .unwrap();
}

#[test]
fn verified_artifact_must_be_lean4_and_strictly_bound() {
    let mut repo = repo();

    // A non-Lean backend can never certify VERIFIED_KNOWLEDGE. It may only
    // persist an unverified diagnostic artifact (W22-K-02).
    let mut foreign = artifact("va_foreign", "x + 0 = x");
    foreign.backend = "sympy".to_owned();
    foreign.verified = false;
    repo.save_verification_artifact(&foreign).unwrap();
    let error = repo
        .create_item(&verified_request("x + 0 = x", &foreign.id, None))
        .unwrap_err();
    assert_domain_code(&error, "TIER_PROMOTION_ERROR");

    // An artifact recorded as a declaration is not a substitute for a bare
    // claim: binding is strict and one-way.
    let declaration = artifact("va_decl_strict", "theorem t : x + 0 = x");
    repo.save_verification_artifact(&declaration).unwrap();
    let error = repo
        .create_item(&verified_request("x + 0 = x", &declaration.id, None))
        .unwrap_err();
    assert_domain_code(&error, "TIER_PROMOTION_ERROR");
}

// ---------------------------------------------------------------------------
// Deduplication, versioning, DAG traversal
// ---------------------------------------------------------------------------

#[test]
fn deduplication_versioning_and_dag_traversal() {
    let mut repo = repo();
    let request = candidate_request("a*(b + c) = a*b + a*c");

    let (first, created) = repo.create_item_with_status(&request).unwrap();
    assert!(created);
    assert_eq!(first.version, 1);

    // return_existing is the default policy.
    let (existing, created) = repo.create_item_with_status(&request).unwrap();
    assert!(!created);
    assert_eq!(existing.id, first.id);

    // error policy.
    let error = repo
        .create_item_with_status(&KnowledgeCreateRequest {
            on_duplicate: DuplicatePolicy::Error,
            ..request.clone()
        })
        .unwrap_err();
    assert_domain_code(&error, "DUPLICATE_KNOWLEDGE");
    assert_eq!(
        error.as_domain().unwrap().detail("existing_id"),
        Some(&json!(first.id))
    );

    // create_version links to the parent.
    let (second, created) = repo
        .create_item_with_status(&KnowledgeCreateRequest {
            on_duplicate: DuplicatePolicy::CreateVersion,
            ..request.clone()
        })
        .unwrap();
    assert!(created);
    assert_eq!(second.version, 2);
    assert_eq!(second.parent_version_id, Some(first.id.clone()));

    // Dependency traversal child -> parent and parent -> child.
    let child = repo
        .create_item(&KnowledgeCreateRequest {
            dependencies: vec![DependencyEdgeInput {
                target_id: first.id.clone(),
                relation_type: mathmind_core::RelationType::DependsOn,
                metadata: JsonMap::new(),
            }],
            ..candidate_request("(a + b)^2 = a^2 + 2*a*b + b^2")
        })
        .unwrap();
    let child_graph = repo.get_dependency_graph(&child.id).unwrap();
    assert_eq!(child_graph.root_id, child.id);
    assert_eq!(
        child_graph
            .ancestors
            .iter()
            .map(|i| i.id.clone())
            .collect::<Vec<_>>(),
        vec![first.id.clone()]
    );
    let parent_graph = repo.get_dependency_graph(&first.id).unwrap();
    assert_eq!(
        parent_graph
            .descendants
            .iter()
            .map(|i| i.id.clone())
            .collect::<Vec<_>>(),
        vec![child.id.clone()]
    );

    // A cycle is traversed once and terminates.
    repo.add_dependency(&first.id, &child.id, "REFINES", JsonMap::new())
        .unwrap();
    let cyclic = repo.get_dependency_graph(&first.id).unwrap();
    assert_eq!(cyclic.edges.len(), 2);
    assert!(cyclic.nodes.iter().any(|node| node.id == first.id));
    assert!(cyclic.nodes.iter().any(|node| node.id == child.id));

    // Missing dependency target is rejected.
    let error = repo
        .create_item(&KnowledgeCreateRequest {
            dependencies: vec![DependencyEdgeInput {
                target_id: "ki_missing".to_owned(),
                relation_type: mathmind_core::RelationType::DependsOn,
                metadata: JsonMap::new(),
            }],
            ..candidate_request("orphan claim")
        })
        .unwrap_err();
    assert_domain_code(&error, "NOT_FOUND");
}

// ---------------------------------------------------------------------------
// Promotion
// ---------------------------------------------------------------------------

#[test]
fn promotion_creates_a_verified_version() {
    let mut repo = repo();
    let source = repo
        .create_item(&KnowledgeCreateRequest {
            // A stale alias and client fingerprint must not survive promotion.
            canonical_form: Some("q alias".to_owned()),
            structural_fingerprint: Some("client-supplied".to_owned()),
            ..candidate_request("q + 0 = q")
        })
        .unwrap();
    let good = artifact("va_promote", "q + 0 = q");
    repo.save_verification_artifact(&good).unwrap();

    let promoted = repo.promote_to_verified(&source.id, &good.id).unwrap();
    assert_ne!(promoted.id, source.id);
    assert_eq!(promoted.tier, KnowledgeTier::VerifiedKnowledge);
    assert_eq!(promoted.verification_status, VerificationStatus::Verified);
    assert_eq!(promoted.version, source.version + 1);
    assert_eq!(promoted.parent_version_id, Some(source.id.clone()));
    assert_eq!(promoted.canonical_form, "q + 0 = q");
    assert_eq!(promoted.verification_artifact_id, Some(good.id.clone()));
    // The fingerprint is recomputed from the verified statement and the
    // reproducibility record reflects the promoted status (W22-K-09).
    assert_eq!(
        promoted.structural_fingerprint,
        compute_structural_fingerprint("q + 0 = q", "algebra")
    );
    assert_eq!(
        promoted.reproducibility.verification_status,
        VerificationStatus::Verified
    );
    // The artifact is rebound to the new verified item, not left on the parent.
    assert_eq!(
        repo.get_verification_artifact(&good.id)
            .unwrap()
            .knowledge_item_id,
        Some(promoted.id.clone())
    );

    let graph = repo.get_dependency_graph(&promoted.id).unwrap();
    assert_eq!(
        graph
            .ancestors
            .iter()
            .map(|i| i.id.clone())
            .collect::<Vec<_>>(),
        vec![source.id.clone()]
    );

    // A mismatching artifact cannot promote.
    let other = artifact("va_other", "1 = 2");
    repo.save_verification_artifact(&other).unwrap();
    let error = repo.promote_to_verified(&source.id, &other.id).unwrap_err();
    assert_domain_code(&error, "TIER_PROMOTION_ERROR");

    // Missing items and artifacts are NOT_FOUND / TIER_PROMOTION.
    let error = repo
        .promote_to_verified("ki_missing", &good.id)
        .unwrap_err();
    assert_domain_code(&error, "NOT_FOUND");
}

// ---------------------------------------------------------------------------
// Hybrid search
// ---------------------------------------------------------------------------

#[test]
fn hybrid_search_ranks_fingerprint_features_tokens_and_text() {
    let mut repo = repo();
    let trig = repo
        .create_item(&candidate_request("sin(x)^2 + cos(x)^2 = 1"))
        .unwrap();
    let pythagoras = repo
        .create_item(&candidate_request("a^2 + b^2 = c^2"))
        .unwrap();
    // An item with precomputed payload features/tokens is scored from them.
    let payload_item = repo
        .create_item(&KnowledgeCreateRequest {
            payload: JsonMap::from_iter([
                (
                    "features".to_owned(),
                    json!({"token_count": 5.0, "op:+": 2.0}),
                ),
                ("ast_tokens".to_owned(), json!(["x", "+", "y"])),
            ]),
            ..candidate_request("payload-carried structure")
        })
        .unwrap();

    // Exact fingerprint match ranks first with score 1.0.
    let fingerprint = compute_structural_fingerprint(&pythagoras.canonical_form, "algebra");
    let response = repo
        .search_knowledge(&KnowledgeSearchRequest {
            structural_fingerprint: Some(fingerprint),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(response.total, 3);
    assert_eq!(response.results[0].item.id, pythagoras.id);
    assert!(response.results[0].exact_fingerprint_match);
    assert_eq!(response.results[0].score, 1.0);
    // Parity quirk: a non-matching row with no other query criteria gets the
    // neutral score 1.0 too, but sorts after the exact match.
    assert!(!response.results[1].exact_fingerprint_match);
    assert_eq!(response.results[1].score, 1.0);

    // Textual query ranks the trig identity first. With the FTS5 index the
    // text query prefilters candidates (the trig identity plus any item
    // sharing an indexed term, here `2`); without it every item is scored in
    // memory.
    let fts_active = mathmind_knowledge::fts_index_available(repo.connection());
    let response = repo
        .search_knowledge(&KnowledgeSearchRequest {
            query: Some("sin(x)^2 + cos(x)^2".to_owned()),
            limit: 2,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(response.total, if fts_active { 2 } else { 3 });
    assert_eq!(response.results.len(), 2);
    assert_eq!(response.results[0].item.id, trig.id);
    assert!(response.results[0].text_match_score > 0.0);

    // Query features matching the payload features give cosine 1.0.
    let response = repo
        .search_knowledge(&KnowledgeSearchRequest {
            features: std::iter::once(("token_count".to_owned(), 5.0))
                .chain(std::iter::once(("op:+".to_owned(), 2.0)))
                .collect(),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    let payload_match = response
        .results
        .iter()
        .find(|m| m.item.id == payload_item.id)
        .unwrap();
    assert_eq!(payload_match.cosine_similarity, 1.0);

    // Filters restrict the candidate set.
    let response = repo
        .search_knowledge(&KnowledgeSearchRequest {
            tier: Some(KnowledgeTier::CandidateKnowledge),
            domain: Some("algebra".to_owned()),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(response.total, 3);

    // No criteria -> neutral score 1.0 for every item.
    let response = repo
        .search_knowledge(&KnowledgeSearchRequest {
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert!(response.results.iter().all(|m| m.score == 1.0));

    // Limit validation.
    let error = repo
        .search_knowledge(&KnowledgeSearchRequest {
            limit: 0,
            ..Default::default()
        })
        .unwrap_err();
    assert_domain_code(&error, "VALIDATION_ERROR");
}

// ---------------------------------------------------------------------------
// Export / import
// ---------------------------------------------------------------------------

fn export_fixture() -> (
    KnowledgeRepository,
    KnowledgeItemDTO,
    VerificationArtifactDTO,
) {
    let mut repo = repo();
    let artifact = artifact("va_export", "forall (n : Nat), n + 0 = n");
    repo.save_verification_artifact(&artifact).unwrap();
    let mut payload = JsonMap::new();
    payload.insert(
        "lean_source".to_owned(),
        json!("theorem nat_add_zero (n : Nat) : n + 0 = n := Nat.add_zero n"),
    );
    payload.insert("theorem_name".to_owned(), json!("nat_add_zero"));
    payload.insert(
        "expected_statement".to_owned(),
        json!("forall (n : Nat), n + 0 = n"),
    );
    let item = repo
        .create_item(&KnowledgeCreateRequest {
            payload,
            ..verified_request("forall (n : Nat), n + 0 = n", &artifact.id, None)
        })
        .unwrap();
    (repo, item, artifact)
}

#[test]
fn export_is_checksummed_and_import_is_never_trusted() {
    let (source_repo, item, _artifact) = export_fixture();
    let bundle = source_repo.export_bundle(None).unwrap();
    assert_eq!(bundle.bundle_version, "1.0");
    assert_eq!(bundle.items.len(), 1);
    assert_eq!(bundle.verification_artifacts.len(), 1);
    assert_eq!(bundle.checksum_sha256.len(), 64);
    assert_eq!(
        bundle.checksum_sha256,
        compute_bundle_checksum(
            &bundle.bundle_version,
            &bundle.items,
            &bundle.dependencies,
            &bundle.verification_artifacts
        )
        .unwrap()
    );

    // Tier filtering.
    assert!(
        source_repo
            .export_bundle(Some(KnowledgeTier::CandidateKnowledge))
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        source_repo
            .export_bundle(Some(KnowledgeTier::VerifiedKnowledge))
            .unwrap()
            .items
            .len(),
        1
    );

    // A tampered bundle is rejected before any write.
    let mut tampered = bundle.clone();
    tampered.checksum_sha256 = "0".repeat(64);
    let mut target = repo();
    let error = target.import_bundle(&tampered, None).unwrap_err();
    assert_domain_code(&error, "VERIFICATION_ERROR");
    assert!(
        target
            .list_items(None, None, None, 100, 0)
            .unwrap()
            .is_empty()
    );

    // Without (or with a failing) local verifier the item is downgraded, the
    // bundle artifact is discarded, and the payload records the downgrade.
    let failing = |_request: &LeanVerifyRequest| {
        let mut local = artifact("va_local_fail", "forall (n : Nat), n + 0 = n");
        local.verified = false;
        local.statement_matched = false;
        local.exit_code = 127;
        Ok(local)
    };
    let response = target.import_bundle(&bundle, Some(&failing)).unwrap();
    assert_eq!(response.imported_count, 1);
    assert_eq!(response.skipped_count, 0);
    assert_eq!(response.downgraded_ids, vec![item.id.clone()]);
    assert!(!response.warnings.is_empty());
    let stored = target.get_item(&item.id).unwrap();
    assert_eq!(stored.tier, KnowledgeTier::CandidateKnowledge);
    assert_eq!(stored.verification_status, VerificationStatus::Candidate);
    assert_eq!(
        stored.payload.get("downgraded_from"),
        Some(&json!("VERIFIED_KNOWLEDGE"))
    );
    assert_eq!(stored.verification_artifact_id, None);

    // A second import skips the already-present item.
    let response = target.import_bundle(&bundle, None).unwrap();
    assert_eq!(response.imported_count, 0);
    assert_eq!(response.skipped_count, 1);

    // With a passing local verifier the item stays verified and points at the
    // locally produced artifact (never the bundle-supplied one).
    let mut trusted = repo();
    let passing = |request: &LeanVerifyRequest| {
        let mut local = artifact("va_local_pass", &request.expected_statement);
        local.knowledge_item_id = request.knowledge_item_id.clone();
        Ok(local)
    };
    let response = trusted.import_bundle(&bundle, Some(&passing)).unwrap();
    assert_eq!(response.imported_count, 1);
    assert!(response.downgraded_ids.is_empty());
    let stored = trusted.get_item(&item.id).unwrap();
    assert_eq!(stored.tier, KnowledgeTier::VerifiedKnowledge);
    assert_eq!(stored.verification_status, VerificationStatus::Verified);
    assert_eq!(
        stored.verification_artifact_id.as_deref(),
        Some("va_local_pass")
    );
    assert_eq!(stored.canonical_form, "forall (n : Nat), n + 0 = n");
}

#[test]
fn import_never_injects_dependency_edges_between_preexisting_items() {
    let mut target = repo();
    let a = target.create_item(&candidate_request("a = a")).unwrap();
    let b = target.create_item(&candidate_request("b = b")).unwrap();

    // A bundle that merely *names* existing items plus a REFUTES edge passes
    // the (unkeyed) checksum, but must not rewrite their provenance graph.
    let mut malicious = KnowledgeExportBundle {
        bundle_version: "1.0".to_owned(),
        exported_at: "2026-12-20T00:00:00.000000+00:00".to_owned(),
        checksum_sha256: String::new(),
        signature_hmac_sha256: None,
        items: vec![a.clone(), b.clone()],
        dependencies: vec![KnowledgeDependencyEdge {
            id: "kd_injected".to_owned(),
            source_id: a.id.clone(),
            target_id: b.id.clone(),
            relation_type: "REFUTES".to_owned(),
            metadata: JsonMap::new(),
            created_at: "2026-12-20T00:00:00.000000+00:00".to_owned(),
        }],
        verification_artifacts: Vec::new(),
    };
    malicious.checksum_sha256 = compute_bundle_checksum(
        &malicious.bundle_version,
        &malicious.items,
        &malicious.dependencies,
        &malicious.verification_artifacts,
    )
    .unwrap();

    let response = target.import_bundle(&malicious, None).unwrap();
    assert_eq!(response.imported_count, 0);
    assert_eq!(response.skipped_count, 2);
    assert!(
        response
            .warnings
            .iter()
            .any(|warning| warning.contains("kd_injected")),
        "expected a warning about the skipped edge: {:?}",
        response.warnings
    );
    let injected: i64 = target
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM knowledge_dependencies WHERE id = 'kd_injected'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(injected, 0);

    // Edges between items that ARE imported by this call are still accepted.
    let mut source = repo();
    let c = source.create_item(&candidate_request("c = c")).unwrap();
    let d = source.create_item(&candidate_request("d = d")).unwrap();
    let mut legitimate = source.export_bundle(None).unwrap();
    legitimate.dependencies.push(KnowledgeDependencyEdge {
        id: "kd_legit".to_owned(),
        source_id: c.id.clone(),
        target_id: d.id.clone(),
        relation_type: "DEPENDS_ON".to_owned(),
        metadata: JsonMap::new(),
        created_at: "2026-12-20T00:00:00.000000+00:00".to_owned(),
    });
    legitimate.checksum_sha256 = compute_bundle_checksum(
        &legitimate.bundle_version,
        &legitimate.items,
        &legitimate.dependencies,
        &legitimate.verification_artifacts,
    )
    .unwrap();
    let response = target.import_bundle(&legitimate, None).unwrap();
    assert_eq!(response.imported_count, 2);
    let imported_edge: i64 = target
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM knowledge_dependencies WHERE id = 'kd_legit'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(imported_edge, 1);
}

#[test]
fn verified_artifact_claims_must_be_internally_consistent() {
    let mut repo = repo();

    // Unverified artifacts are diagnostics: they may record sorry, a failing
    // exit code, or a forbidden construct.
    let mut diagnostic = artifact("va_diagnostic", "1 = 2");
    diagnostic.verified = false;
    diagnostic.has_sorry = true;
    diagnostic.exit_code = 1;
    diagnostic.statement_matched = false;
    repo.save_verification_artifact(&diagnostic).unwrap();

    // `verified = true` together with any contradicting flag is rejected.
    type ArtifactMutation = fn(&mut VerificationArtifactDTO);
    let inconsistent: Vec<(&str, ArtifactMutation)> = vec![
        ("va_bad_exit", |a| a.exit_code = 1),
        ("va_bad_sorry", |a| a.has_sorry = true),
        ("va_bad_backend", |a| a.backend = "sympy".to_owned()),
        ("va_bad_statement", |a| a.statement_matched = false),
        ("va_bad_forbidden", |a| {
            a.forbidden_constructs = vec!["sorry".to_owned()];
        }),
        ("va_bad_axioms", |a| {
            a.unintended_axioms = vec!["sorryAx".to_owned()];
        }),
    ];
    for (id, mutate) in inconsistent {
        let mut bad = artifact(id, "1 = 1");
        mutate(&mut bad);
        let error = repo.save_verification_artifact(&bad).unwrap_err();
        assert_domain_code(&error, "VERIFICATION_ERROR");
    }

    // The clean artifact still persists.
    repo.save_verification_artifact(&artifact("va_clean", "1 = 1"))
        .unwrap();
}

#[test]
fn bundle_checksum_matches_python_canonical_json() {
    // Fixed DTO content, fully deterministic (including timestamps). The
    // expected digest was computed with CPython's
    // json.dumps(payload, sort_keys=True, separators=(",", ":")) + sha256 over
    // the same DTO JSON.
    let item = KnowledgeItemDTO {
        id: "ki_fixture".to_owned(),
        title: "Fixture item".to_owned(),
        domain: "algebra".to_owned(),
        tier: KnowledgeTier::CandidateKnowledge,
        verification_status: VerificationStatus::Candidate,
        statement_text: "sin(x)^2 + cos(x)^2 = 1".to_owned(),
        canonical_form: "sin(x)^2 + cos(x)^2".to_owned(),
        structural_fingerprint: "abc123".to_owned(),
        payload: JsonMap::from_iter([
            ("note".to_owned(), json!("plain note")),
            (
                "features".to_owned(),
                json!({"token_count": 13.0, "op:+": 1.0}),
            ),
        ]),
        reproducibility: ReproducibilityMetadata {
            execution_environment: ExecutionEnvironment {
                lean_version: Some("4.37.0".to_owned()),
                mathlib_available: true,
                ..reproducibility().execution_environment
            },
            duration_ms: 1.5,
            ..reproducibility()
        },
        verification_artifact_id: Some("va_fixture".to_owned()),
        version: 1,
        parent_version_id: None,
        created_at: "2026-12-20T00:00:00.000000+00:00".to_owned(),
        updated_at: "2026-12-20T00:00:00.000000+00:00".to_owned(),
    };
    let dependency = mathmind_knowledge::KnowledgeDependencyEdge {
        id: "kd_fixture".to_owned(),
        source_id: "ki_fixture".to_owned(),
        target_id: "ki_other".to_owned(),
        relation_type: "DEPENDS_ON".to_owned(),
        metadata: JsonMap::from_iter([("weight".to_owned(), json!(0.5))]),
        created_at: "2026-12-20T00:00:00.000000+00:00".to_owned(),
    };
    let artifact = artifact("va_fixture", "forall (n : Nat), n + 0 = n");
    let checksum = compute_bundle_checksum(
        "1.0",
        std::slice::from_ref(&item),
        std::slice::from_ref(&dependency),
        std::slice::from_ref(&artifact),
    )
    .unwrap();
    let payload = json!({
        "bundle_version": "1.0",
        "items": [item],
        "dependencies": [dependency],
        "verification_artifacts": [artifact],
    });
    // Exercise serde on the payload as well (the digest above is over the
    // Python-canonicalized form of exactly this JSON document).
    serde_json::to_string(&payload).unwrap();
    assert_eq!(
        checksum,
        "3d738b25b88d104c2c020914068db6ac352902bfa72dd408b88bec808b4bc4fd"
    );
}

// ---------------------------------------------------------------------------
// Jobs, experiments, operator executions
// ---------------------------------------------------------------------------

#[test]
fn job_experiment_and_operator_crud() {
    let mut repo = repo();

    // Jobs.
    let job = repo
        .create_job(
            "lean_verify",
            &JsonMap::from_iter([("theorem".to_owned(), json!("t"))]),
            None,
            JobStatus::Pending,
        )
        .unwrap();
    assert_eq!(job.status, JobStatus::Pending);
    assert_eq!(repo.get_job(&job.job_id).unwrap().job_id, job.job_id);
    let updated = repo
        .update_job(
            &job.job_id,
            Some(JobStatus::Running),
            Some(0.5),
            Some(&json!({"step": 1})),
            None,
        )
        .unwrap();
    assert_eq!(updated.status, JobStatus::Running);
    assert_eq!(updated.progress, 0.5);
    assert_eq!(updated.result, Some(json!({"step": 1})));
    assert_eq!(repo.list_jobs(10).unwrap().len(), 1);
    let counts = repo.get_job_status_counts().unwrap();
    assert_eq!(counts.get("RUNNING"), Some(&1));
    assert_eq!(counts.get("PENDING"), Some(&0));

    // Out-of-range progress is rejected.
    let error = repo
        .update_job(&job.job_id, None, Some(1.5), None, None)
        .unwrap_err();
    assert_domain_code(&error, "VALIDATION_ERROR");

    // A job owned by a dead process is reconciled to FAILED.
    repo.connection()
        .execute(
            "UPDATE jobs SET owner_pid = 999999999 WHERE id = ?1",
            [&job.job_id],
        )
        .unwrap();
    assert_eq!(reconcile_orphaned_jobs(repo.connection()).unwrap(), 1);
    let reconciled = repo.get_job(&job.job_id).unwrap();
    assert_eq!(reconciled.status, JobStatus::Failed);
    assert!(reconciled.error.unwrap().contains("Orphaned"));

    // Experiments.
    let experiment = repo
        .save_experiment(&NewExperiment {
            experiment_type: "symbolic_sweep".to_owned(),
            expression: "x^2 - 1".to_owned(),
            parameters: JsonMap::from_iter([("x".to_owned(), json!([1, 2, 3]))]),
            predicate: Some("result >= 0".to_owned()),
            seed: Some(7),
            verification_status: VerificationStatus::Experimental,
            summary: JsonMap::from_iter([("trials".to_owned(), json!(3))]),
            reproducibility: reproducibility(),
            experiment_id: None,
        })
        .unwrap();
    assert!(experiment.id.starts_with("exp_"));
    let experiments = repo.list_experiments(10).unwrap();
    assert_eq!(experiments.len(), 1);
    assert_eq!(experiments[0], experiment);

    // Operator executions.
    let execution_id = repo
        .record_operator_execution(&NewOperatorExecution {
            operator_name: "analyze_structure".to_owned(),
            problem_class: "polynomial_algebra".to_owned(),
            verification_status: VerificationStatus::Candidate,
            success: true,
            verified_yield: false,
            refuted: false,
            duration_ms: 12.5,
            cost_score: 0.25,
            input_summary: "x^2 + 1".to_owned(),
            reproducibility: reproducibility(),
        })
        .unwrap();
    assert!(execution_id.starts_with("opx_"));
    let executions = repo.list_operator_executions(10).unwrap();
    assert_eq!(executions.len(), 1);
    assert_eq!(executions[0].id, execution_id);
    assert!(executions[0].success);
    assert!(!executions[0].verified_yield);
    assert_eq!(executions[0].duration_ms, 12.5);

    // SQL aggregates summarize telemetry without loading the execution rows.
    let execution =
        |operator: &str, class: &str, success, duration_ms, refuted| NewOperatorExecution {
            operator_name: operator.to_owned(),
            problem_class: class.to_owned(),
            verification_status: VerificationStatus::Experimental,
            success,
            verified_yield: false,
            refuted,
            duration_ms,
            cost_score: 0.5,
            input_summary: "summary".to_owned(),
            reproducibility: reproducibility(),
        };
    repo.record_operator_execution(&execution(
        "analyze_structure",
        "polynomial_algebra",
        false,
        7.5,
        true,
    ))
    .unwrap();
    repo.record_operator_execution(&execution(
        "search_representations",
        "linear_algebra",
        true,
        3.0,
        false,
    ))
    .unwrap();
    let aggregates = repo.operator_execution_aggregates().unwrap();
    assert_eq!(aggregates.len(), 2);
    let structure = aggregates
        .iter()
        .find(|aggregate| aggregate.operator_name == "analyze_structure")
        .unwrap();
    assert_eq!(structure.problem_class, "polynomial_algebra");
    assert_eq!(structure.executions, 2);
    assert_eq!(structure.successes, 1);
    assert_eq!(structure.verified_yields, 0);
    assert_eq!(structure.refuted, 1);
    assert!((structure.mean_duration_ms - 10.0).abs() < 1e-9);
    assert!((structure.mean_cost_score - 0.375).abs() < 1e-9);

    // Tier counts include every tier.
    let counts = repo.get_tier_counts().unwrap();
    assert_eq!(counts.len(), 4);
    assert!(counts.values().all(|count| *count == 0));
}

#[test]
fn history_pruning_keeps_newest_rows_and_referenced_artifacts() {
    let mut repo = repo();

    // One artifact referenced by a verified item, two unbound ones.
    let bound = artifact("va_bound", "s = s");
    repo.save_verification_artifact(&bound).unwrap();
    repo.create_item(&verified_request("s = s", &bound.id, None))
        .unwrap();
    repo.save_verification_artifact(&artifact("va_unbound_old", "1 = 1"))
        .unwrap();
    repo.save_verification_artifact(&artifact("va_unbound_new", "2 = 2"))
        .unwrap();

    let experiment = |id: &str| NewExperiment {
        experiment_type: "symbolic_sweep".to_owned(),
        expression: id.to_owned(),
        parameters: JsonMap::new(),
        predicate: None,
        seed: None,
        verification_status: VerificationStatus::Experimental,
        summary: JsonMap::new(),
        reproducibility: reproducibility(),
        experiment_id: Some(id.to_owned()),
    };
    repo.save_experiment(&experiment("exp_old")).unwrap();
    repo.save_experiment(&experiment("exp_new")).unwrap();

    for index in 0..3 {
        repo.record_operator_execution(&NewOperatorExecution {
            operator_name: format!("op{index}"),
            problem_class: "class".to_owned(),
            verification_status: VerificationStatus::Experimental,
            success: true,
            verified_yield: false,
            refuted: false,
            duration_ms: 1.0,
            cost_score: 0.1,
            input_summary: "s".to_owned(),
            reproducibility: reproducibility(),
        })
        .unwrap();
    }

    let report = repo.prune_history(1).unwrap();
    assert_eq!(report.operator_executions, 2);
    assert_eq!(report.experiments, 1);
    // The bound artifact is protected; only the oldest unbound one is pruned.
    assert_eq!(report.verification_artifacts, 1);

    let executions = repo.list_operator_executions(10).unwrap();
    assert_eq!(executions.len(), 1);
    assert_eq!(executions[0].operator_name, "op2");
    let experiments = repo.list_experiments(10).unwrap();
    assert_eq!(experiments.len(), 1);
    assert_eq!(experiments[0].id, "exp_new");
    assert!(repo.get_verification_artifact("va_bound").is_ok());
    assert!(repo.get_verification_artifact("va_unbound_new").is_ok());
    assert!(repo.get_verification_artifact("va_unbound_old").is_err());

    // Nothing left to prune.
    assert!(repo.prune_history(10).unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Persistence, constraints, cascades
// ---------------------------------------------------------------------------

#[test]
fn file_backed_repository_persists_across_connections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("knowledge.db");
    let item_id = {
        let mut repo = KnowledgeRepository::open(&path).unwrap();
        repo.create_item(&candidate_request("persisted claim"))
            .unwrap()
            .id
    };
    let repo = KnowledgeRepository::open(&path).unwrap();
    assert_eq!(
        repo.get_item(&item_id).unwrap().statement_text,
        "persisted claim"
    );

    // Foreign keys are enforced on reopened connections.
    let error = repo
        .connection()
        .execute(
            "INSERT INTO knowledge_dependencies
                (id, source_id, target_id, relation_type, metadata_json, created_at)
             VALUES ('kd_bad', 'missing', 'missing', 'DEPENDS_ON', '{}', 'now')",
            [],
        )
        .unwrap_err();
    assert!(matches!(error, rusqlite::Error::SqliteFailure(_, _)));
}

#[test]
fn duplicate_ids_and_missing_items_are_reported() {
    let mut repo = repo();
    let good = artifact("va_dup", "x = x");
    repo.save_verification_artifact(&good).unwrap();
    let error = repo.save_verification_artifact(&good).unwrap_err();
    assert!(matches!(error, KnowledgeError::Sqlite(_)));

    let error = repo.get_item("ki_missing").unwrap_err();
    assert_domain_code(&error, "NOT_FOUND");
    let error = repo.get_job("job_missing").unwrap_err();
    assert_domain_code(&error, "NOT_FOUND");
    let error = repo.get_verification_artifact("va_missing").unwrap_err();
    assert_domain_code(&error, "NOT_FOUND");

    // Deleting an item cascades its dependency edges.
    let parent = repo.create_item(&candidate_request("parent")).unwrap();
    let child = repo
        .create_item(&KnowledgeCreateRequest {
            dependencies: vec![DependencyEdgeInput {
                target_id: parent.id.clone(),
                relation_type: mathmind_core::RelationType::DependsOn,
                metadata: JsonMap::new(),
            }],
            ..candidate_request("child")
        })
        .unwrap();
    assert_eq!(repo.get_dependency_graph(&child.id).unwrap().edges.len(), 1);
    repo.connection()
        .execute("DELETE FROM knowledge_items WHERE id = ?1", [&parent.id])
        .unwrap();
    let count: i64 = repo
        .connection()
        .query_row("SELECT COUNT(*) FROM knowledge_dependencies", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn list_items_filters_and_orders() {
    let mut repo = repo();
    repo.create_item(&candidate_request("first")).unwrap();
    repo.create_item(&base_request(
        KnowledgeTier::ExperimentalEvidence,
        VerificationStatus::Experimental,
        "second",
    ))
    .unwrap();
    repo.create_item(&candidate_request("third")).unwrap();

    let all = repo.list_items(None, None, None, 10, 0).unwrap();
    assert_eq!(all.len(), 3);
    // Newest first.
    assert_eq!(all[0].statement_text, "third");
    assert_eq!(all[2].statement_text, "first");

    let candidates = repo
        .list_items(Some(KnowledgeTier::CandidateKnowledge), None, None, 10, 0)
        .unwrap();
    assert_eq!(candidates.len(), 2);
    let experimental = repo
        .list_items(
            None,
            Some("algebra"),
            Some(VerificationStatus::Experimental),
            10,
            0,
        )
        .unwrap();
    assert_eq!(experimental.len(), 1);
    let paged = repo.list_items(None, None, None, 1, 1).unwrap();
    assert_eq!(paged.len(), 1);
    assert_eq!(paged[0].statement_text, "second");
}

// ---------------------------------------------------------------------------
// Cross-language checksum fixture
// ---------------------------------------------------------------------------

/// Values used by the cross-language checksum test; the expected canonical
/// payload digest is asserted in [`bundle_checksum_matches_python_canonical_json`].
#[test]
fn canonical_json_of_fixture_is_python_compatible() {
    let value = json!({
        "z": [0.1, 1e20, 1e-7, -0.0, 123.456],
        "a": {"unicode": "café 😀", "control": "line\nbreak\ttab"},
        "int": 7,
        "big": 18446744073709551615u64,
    });
    let canonical = mathmind_knowledge::canonical::canonical_json(&value);
    assert_eq!(
        canonical,
        r#"{"a":{"control":"line\nbreak\ttab","unicode":"caf\u00e9 \ud83d\ude00"},"big":18446744073709551615,"int":7,"z":[0.1,1e+20,1e-07,-0.0,123.456]}"#
    );
}

// ---------------------------------------------------------------------------
// FTS5 full-text pushdown
// ---------------------------------------------------------------------------

#[test]
fn fts5_search_ranks_text_matches_and_excludes_unrelated_items() {
    let mut repo = repo();
    let title_match = repo
        .create_item(&KnowledgeCreateRequest {
            title: "spectral theorem proof".to_owned(),
            ..candidate_request("spectral theorem")
        })
        .unwrap();
    let statement_match = repo
        .create_item(&KnowledgeCreateRequest {
            title: "misc".to_owned(),
            ..candidate_request("spectral analysis")
        })
        .unwrap();
    let unrelated = repo
        .create_item(&candidate_request("banana split"))
        .unwrap();

    let fts_active = mathmind_knowledge::fts_index_available(repo.connection());
    let response = repo
        .search_knowledge(&KnowledgeSearchRequest {
            query: Some("spectral theorem".to_owned()),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    // The title match shares every query word, so it ranks first either way.
    assert_eq!(response.results[0].item.id, title_match.id);
    let ids: Vec<&str> = response
        .results
        .iter()
        .map(|entry| entry.item.id.as_str())
        .collect();
    if fts_active {
        // Only rows indexed as matching the text query are candidates.
        assert_eq!(response.total, 2);
        assert!(ids.contains(&statement_match.id.as_str()));
        assert!(!ids.contains(&unrelated.id.as_str()));
    } else {
        assert_eq!(response.total, 3);
    }

    // Domain/tier/status filters still apply alongside the FTS prefilter.
    let other_domain = repo
        .create_item(&KnowledgeCreateRequest {
            domain: "geometry".to_owned(),
            ..candidate_request("spectral geometry")
        })
        .unwrap();
    let filtered = repo
        .search_knowledge(&KnowledgeSearchRequest {
            query: Some("spectral".to_owned()),
            domain: Some("algebra".to_owned()),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert!(
        !filtered
            .results
            .iter()
            .any(|entry| entry.item.id == other_domain.id),
        "domain filter must exclude {other_domain:?}"
    );
    assert!(!filtered.results.is_empty());
}

#[test]
fn search_falls_back_to_in_memory_scoring_without_the_fts_index() {
    let mut repo = repo();
    repo.create_item(&candidate_request("sin(x)^2 + cos(x)^2 = 1"))
        .unwrap();
    repo.create_item(&candidate_request("a^2 + b^2 = c^2"))
        .unwrap();
    repo.connection()
        .execute_batch(
            "DROP TRIGGER IF EXISTS knowledge_items_fts_ai;
             DROP TRIGGER IF EXISTS knowledge_items_fts_ad;
             DROP TRIGGER IF EXISTS knowledge_items_fts_au;
             DROP TABLE IF EXISTS knowledge_items_fts;",
        )
        .unwrap();
    assert!(!mathmind_knowledge::fts_index_available(repo.connection()));

    let response = repo
        .search_knowledge(&KnowledgeSearchRequest {
            query: Some("sin(x)^2 + cos(x)^2".to_owned()),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    // Without the index every item is scored in memory, exactly as before.
    assert_eq!(response.total, 2);
    assert_eq!(
        response.results[0].item.statement_text,
        "sin(x)^2 + cos(x)^2 = 1"
    );
}

// ---------------------------------------------------------------------------
// Signed export / verified import
// ---------------------------------------------------------------------------

#[test]
fn signed_bundle_roundtrips_and_rejects_tampering() {
    let mut source = repo();
    source
        .create_item(&candidate_request("signed claim"))
        .unwrap();
    let key: &[u8] = b"correct horse battery staple";
    let signed = source.export_bundle_signed(key).unwrap();
    let signature = signed
        .signature_hmac_sha256
        .clone()
        .expect("signed bundle carries a tag");
    assert_eq!(signature.len(), 64);

    // Wire roundtrip keeps the signature; unsigned bundles omit the field.
    let restored: KnowledgeExportBundle =
        serde_json::from_value(serde_json::to_value(&signed).unwrap()).unwrap();
    assert_eq!(restored, signed);
    let unsigned_json = serde_json::to_value(source.export_bundle(None).unwrap()).unwrap();
    assert!(unsigned_json.get("signature_hmac_sha256").is_none());

    // Right key verifies and imports.
    let mut target = repo();
    let response = target.import_bundle_verified(&signed, key, None).unwrap();
    assert_eq!(response.imported_count, 1);

    // Wrong key is rejected before any write.
    let mut wrong_key = repo();
    let error = wrong_key
        .import_bundle_verified(&signed, b"wrong key", None)
        .unwrap_err();
    assert_domain_code(&error, "VERIFICATION_ERROR");
    assert!(error.to_string().contains("HMAC"));
    assert!(
        wrong_key
            .list_items(None, None, None, 10, 0)
            .unwrap()
            .is_empty()
    );

    // Tampered content with a recomputed (unkeyed) checksum still fails the HMAC.
    let mut tampered = signed.clone();
    tampered.items[0].statement_text = "tampered claim".to_owned();
    tampered.checksum_sha256 = compute_bundle_checksum(
        &tampered.bundle_version,
        &tampered.items,
        &tampered.dependencies,
        &tampered.verification_artifacts,
    )
    .unwrap();
    let mut victim = repo();
    let error = victim
        .import_bundle_verified(&tampered, key, None)
        .unwrap_err();
    assert_domain_code(&error, "VERIFICATION_ERROR");
    assert!(error.to_string().contains("HMAC"));
    assert!(
        victim
            .list_items(None, None, None, 10, 0)
            .unwrap()
            .is_empty()
    );

    // Missing signature.
    let unsigned = source.export_bundle(None).unwrap();
    let error = victim
        .import_bundle_verified(&unsigned, key, None)
        .unwrap_err();
    assert_domain_code(&error, "VERIFICATION_ERROR");
    assert!(error.to_string().contains("not signed"));

    // Malformed signature.
    let mut malformed = signed.clone();
    malformed.signature_hmac_sha256 = Some("not-a-tag".to_owned());
    let error = victim
        .import_bundle_verified(&malformed, key, None)
        .unwrap_err();
    assert_domain_code(&error, "VERIFICATION_ERROR");
    assert!(error.to_string().contains("malformed"));

    // An empty key would authenticate nothing.
    let error = victim
        .import_bundle_verified(&signed, b"", None)
        .unwrap_err();
    assert_domain_code(&error, "VALIDATION_ERROR");
}

// ---------------------------------------------------------------------------
// Contradiction / duplicate detection (Evolution Wave 2)
// ---------------------------------------------------------------------------

#[test]
fn detect_contradictions_groups_hard_and_soft_conflicts() {
    let mut repo = repo();

    // Hard: the same canonical claim is both VERIFIED and REFUTED.
    let good = artifact("va_contra", "forall (n : Nat), n + 0 = n");
    repo.save_verification_artifact(&good).unwrap();
    let verified = repo
        .create_item(&verified_request(
            "forall (n : Nat), n + 0 = n",
            &good.id,
            None,
        ))
        .unwrap();
    let refuted_same = repo
        .create_item(&base_request(
            KnowledgeTier::RejectedOrInvalidResults,
            VerificationStatus::Refuted,
            "forall (n : Nat), n + 0 = n",
        ))
        .unwrap();

    // Soft: REFUTED coexists with an unverified CANDIDATE for one claim.
    let candidate = repo.create_item(&candidate_request("x^2 > x")).unwrap();
    let refuted_other = repo
        .create_item(&base_request(
            KnowledgeTier::RejectedOrInvalidResults,
            VerificationStatus::Refuted,
            "x^2 > x",
        ))
        .unwrap();

    // A consistent claim reports nothing.
    repo.create_item(&candidate_request("a + b = b + a"))
        .unwrap();

    // Stale dependents: a chain depending on the hard-contradicted item.
    let dependent = repo
        .create_item(&candidate_request("dependent on the Nat identity"))
        .unwrap();
    repo.add_dependency(&dependent.id, &verified.id, "DEPENDS_ON", JsonMap::new())
        .unwrap();
    let grandchild = repo
        .create_item(&candidate_request("depends on the dependent"))
        .unwrap();
    repo.add_dependency(
        &grandchild.id,
        &dependent.id,
        "DERIVED_FROM",
        JsonMap::new(),
    )
    .unwrap();

    let report = repo.detect_contradictions().unwrap();
    assert_eq!(report.items_scanned, 7);
    let stale_ids: Vec<&str> = report
        .stale_dependents
        .iter()
        .map(|entry| entry.item_id.as_str())
        .collect();
    assert_eq!(
        stale_ids,
        vec![dependent.id.as_str(), grandchild.id.as_str()]
    );
    assert_eq!(report.stale_dependents[0].depth, 1);
    assert_eq!(report.stale_dependents[0].via_item_id, verified.id);
    assert_eq!(report.stale_dependents[1].depth, 2);
    assert_eq!(report.stale_dependents[1].via_item_id, dependent.id);
    // Soft-conflict items are reported but do not stale dependents.
    assert!(!stale_ids.contains(&candidate.id.as_str()));
    assert!(
        report.duplicate_groups.is_empty(),
        "{:?}",
        report.duplicate_groups
    );

    let hard = report
        .contradictions
        .iter()
        .find(|group| group.severity == "hard")
        .expect("hard VERIFIED+REFUTED group");
    assert_eq!(hard.verified_ids, vec![verified.id.clone()]);
    assert_eq!(hard.refuted_ids, vec![refuted_same.id.clone()]);
    assert!(hard.unverified_ids.is_empty());

    let soft = report
        .contradictions
        .iter()
        .find(|group| group.severity == "soft")
        .expect("soft REFUTED+CANDIDATE group");
    assert_eq!(soft.refuted_ids, vec![refuted_other.id.clone()]);
    assert_eq!(soft.unverified_ids, vec![candidate.id.clone()]);
    assert!(soft.verified_ids.is_empty());
}
