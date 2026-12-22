"""Integration tests for KnowledgeRepository: 4 tiers, anti-conflation, dedup, DAG, export/import."""

from __future__ import annotations

import pytest
from sqlalchemy.orm import Session

from mathmind.core.enums import KnowledgeTier, VerificationStatus
from mathmind.core.errors import (
    DuplicateKnowledgeError,
    TierPromotionError,
    VerificationError,
)
from mathmind.core.reproducibility import utc_now_iso
from mathmind.core.schemas import (
    DependencyEdgeInput,
    KnowledgeCreateRequest,
    LeanVerifyRequest,
    ReproducibilityMetadata,
    VerificationArtifactDTO,
)
from mathmind.knowledge.db import init_db
from mathmind.knowledge.repository import KnowledgeRepository


def _passing_artifact(artifact_id: str = "va_test_pass_1") -> VerificationArtifactDTO:
    return VerificationArtifactDTO(
        id=artifact_id,
        knowledge_item_id=None,
        backend="lean4",
        theorem_name="nat_add_zero_test",
        expected_statement="forall (n : Nat), n + 0 = n",
        exit_code=0,
        stdout="",
        stderr="",
        has_sorry=False,
        forbidden_constructs=[],
        axioms_used=[],
        unintended_axioms=[],
        statement_matched=True,
        verified=True,
        environment={"lean_version": "4.37.0"},
        created_at=utc_now_iso(),
    )


def test_anti_conflation_and_four_tiers(
    repo: KnowledgeRepository,
    sample_reproducibility: ReproducibilityMetadata,
) -> None:
    # Cannot store CANDIDATE in VERIFIED_KNOWLEDGE or without artifact
    with pytest.raises(TierPromotionError):
        repo.create_item(
            KnowledgeCreateRequest(
                title="Unverified candidate",
                domain="algebra",
                tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
                verification_status=VerificationStatus.CANDIDATE,
                statement_text="x + 0 = x",
                reproducibility=sample_reproducibility,
            )
        )

    with pytest.raises(TierPromotionError):
        repo.create_item(
            KnowledgeCreateRequest(
                title="Verified without artifact",
                domain="algebra",
                tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
                verification_status=VerificationStatus.VERIFIED,
                statement_text="x + 0 = x",
                reproducibility=sample_reproducibility,
                verification_artifact_id=None,
            )
        )

    # Failing artifact cannot unlock VERIFIED_KNOWLEDGE
    bad_art = VerificationArtifactDTO(
        id="va_bad_1",
        backend="lean4",
        theorem_name="t",
        expected_statement="1 = 2",
        exit_code=1,
        stdout="",
        stderr="sorry",
        has_sorry=True,
        forbidden_constructs=["sorry"],
        axioms_used=[],
        unintended_axioms=[],
        statement_matched=False,
        verified=False,
        environment={},
        created_at=utc_now_iso(),
    )
    repo.save_verification_artifact(bad_art)
    with pytest.raises(TierPromotionError):
        repo.create_item(
            KnowledgeCreateRequest(
                title="Bad artifact claim",
                domain="algebra",
                tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
                verification_status=VerificationStatus.VERIFIED,
                statement_text="1 = 2",
                reproducibility=sample_reproducibility,
                verification_artifact_id=bad_art.id,
            )
        )

    # All 4 tiers work when compatible
    cand = repo.create_item(
        KnowledgeCreateRequest(
            title="Candidate item",
            domain="algebra",
            tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
            verification_status=VerificationStatus.CANDIDATE,
            statement_text="a + b = b + a",
            reproducibility=sample_reproducibility,
        )
    )
    exp = repo.create_item(
        KnowledgeCreateRequest(
            title="Experimental item",
            domain="experiment",
            tier=KnowledgeTier.EXPERIMENTAL_EVIDENCE,
            verification_status=VerificationStatus.EXPERIMENTAL,
            statement_text="n^2 >= n",
            reproducibility=sample_reproducibility,
        )
    )
    rej = repo.create_item(
        KnowledgeCreateRequest(
            title="Refuted item",
            domain="integers",
            tier=KnowledgeTier.REJECTED_OR_INVALID_RESULTS,
            verification_status=VerificationStatus.REFUTED,
            statement_text="x^2 > x",
            reproducibility=sample_reproducibility,
        )
    )
    good_art = repo.save_verification_artifact(_passing_artifact())
    ver = repo.create_item(
        KnowledgeCreateRequest(
            title="Verified Nat identity",
            domain="naturals",
            tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
            verification_status=VerificationStatus.VERIFIED,
            statement_text="forall (n : Nat), n + 0 = n",
            payload={
                "lean_source": "theorem nat_add_zero_test (n : Nat) : n + 0 = n := Nat.add_zero n",
                "theorem_name": "nat_add_zero_test",
                "expected_statement": "forall (n : Nat), n + 0 = n",
            },
            reproducibility=sample_reproducibility,
            verification_artifact_id=good_art.id,
        )
    )
    assert {cand.tier, exp.tier, rej.tier, ver.tier} == set(KnowledgeTier)


def test_deduplication_versioning_and_dag_traversal(
    repo: KnowledgeRepository,
    sample_reproducibility: ReproducibilityMetadata,
) -> None:
    req = KnowledgeCreateRequest(
        title="Distributivity",
        domain="algebra",
        tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
        verification_status=VerificationStatus.CANDIDATE,
        statement_text="a*(b + c) = a*b + a*c",
        reproducibility=sample_reproducibility,
    )
    item1, created1 = repo.create_item_with_status(req)
    assert created1 is True
    assert item1.version == 1

    # return_existing
    item_dup, created_dup = repo.create_item_with_status(req)
    assert created_dup is False
    assert item_dup.id == item1.id

    # error -> DuplicateKnowledgeError
    with pytest.raises(DuplicateKnowledgeError):
        repo.create_item_with_status(req.model_copy(update={"on_duplicate": "error"}))

    # create_version -> version 2 linked to parent_version_id
    item2, created2 = repo.create_item_with_status(
        req.model_copy(update={"on_duplicate": "create_version"})
    )
    assert created2 is True
    assert item2.version == 2
    assert item2.parent_version_id == item1.id

    # DAG dependency traversal (child -> parent)
    child = repo.create_item(
        KnowledgeCreateRequest(
            title="Square expansion",
            domain="algebra",
            tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
            verification_status=VerificationStatus.CANDIDATE,
            statement_text="(a + b)^2 = a^2 + 2*a*b + b^2",
            reproducibility=sample_reproducibility,
            dependencies=[
                DependencyEdgeInput(target_id=item1.id, relation_type="DEPENDS_ON")
            ],
        )
    )
    dag = repo.get_dependency_graph(child.id)
    assert [a.id for a in dag.ancestors] == [item1.id]
    parent_dag = repo.get_dependency_graph(item1.id)
    assert [d.id for d in parent_dag.descendants] == [child.id]


def test_export_checksum_and_import_reverification_downgrade(
    tmp_path,
    db_session: Session,
    sample_reproducibility: ReproducibilityMetadata,
) -> None:
    repo = KnowledgeRepository(db_session)
    art = repo.save_verification_artifact(_passing_artifact("va_exp_1"))
    ver_item = repo.create_item(
        KnowledgeCreateRequest(
            title="Verified Nat Theorem",
            domain="naturals",
            tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
            verification_status=VerificationStatus.VERIFIED,
            statement_text="forall (n : Nat), n + 0 = n",
            payload={
                "lean_source": "theorem nat_add_zero_test (n : Nat) : n + 0 = n := Nat.add_zero n",
                "theorem_name": "nat_add_zero_test",
                "expected_statement": "forall (n : Nat), n + 0 = n",
            },
            reproducibility=sample_reproducibility,
            verification_artifact_id=art.id,
        )
    )
    bundle = repo.export_bundle()
    assert len(bundle.items) == 1
    assert len(bundle.checksum_sha256) == 64

    # Tampered checksum raises VerificationError
    tampered = bundle.model_copy(update={"checksum_sha256": "0" * 64})
    with pytest.raises(VerificationError, match="checksum"):
        repo.import_bundle(tampered)

    # Import into fresh DB with failing/unavailable Lean verifier -> downgraded to CANDIDATE_KNOWLEDGE
    eng2, sf2 = init_db(tmp_path / "target_import.db")
    try:
        with sf2() as s2:
            repo2 = KnowledgeRepository(s2)

            def _failing_lean_verifier(_req: LeanVerifyRequest) -> VerificationArtifactDTO:
                return VerificationArtifactDTO(
                    id="va_local_fail",
                    backend="lean4",
                    theorem_name="nat_add_zero_test",
                    expected_statement="forall (n : Nat), n + 0 = n",
                    exit_code=127,
                    stdout="",
                    stderr="Lean unavailable",
                    has_sorry=False,
                    forbidden_constructs=[],
                    axioms_used=[],
                    unintended_axioms=[],
                    statement_matched=False,
                    verified=False,
                    environment={},
                    created_at=utc_now_iso(),
                )

            imp_res = repo2.import_bundle(bundle, lean_verifier=_failing_lean_verifier)
            assert imp_res.imported_count == 1
            assert ver_item.id in imp_res.downgraded_ids
            assert len(imp_res.warnings) >= 1

            stored = repo2.get_item(ver_item.id)
            assert stored.tier == KnowledgeTier.CANDIDATE_KNOWLEDGE
            assert stored.verification_status == VerificationStatus.CANDIDATE
            assert stored.payload.get("downgraded_from") == KnowledgeTier.VERIFIED_KNOWLEDGE.value
    finally:
        eng2.dispose()


def test_detect_contradictions_hard_and_soft(
    repo: KnowledgeRepository,
    sample_reproducibility: ReproducibilityMetadata,
) -> None:
    stmt = "forall (n : Nat), n + 0 = n"
    good_art = repo.save_verification_artifact(_passing_artifact("va_contra_py"))
    verified = repo.create_item(
        KnowledgeCreateRequest(
            title="Verified claim",
            domain="naturals",
            tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
            verification_status=VerificationStatus.VERIFIED,
            statement_text=stmt,
            reproducibility=sample_reproducibility,
            verification_artifact_id=good_art.id,
        )
    )
    refuted_same = repo.create_item(
        KnowledgeCreateRequest(
            title="Refuted same claim",
            domain="naturals",
            tier=KnowledgeTier.REJECTED_OR_INVALID_RESULTS,
            verification_status=VerificationStatus.REFUTED,
            statement_text=stmt,
            canonical_form=stmt,
            reproducibility=sample_reproducibility,
        )
    )
    candidate = repo.create_item(
        KnowledgeCreateRequest(
            title="Candidate claim",
            domain="integers",
            tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
            verification_status=VerificationStatus.CANDIDATE,
            statement_text="x^2 > x",
            canonical_form="x^2 > x",
            reproducibility=sample_reproducibility,
        )
    )
    refuted_other = repo.create_item(
        KnowledgeCreateRequest(
            title="Refuted other claim",
            domain="integers",
            tier=KnowledgeTier.REJECTED_OR_INVALID_RESULTS,
            verification_status=VerificationStatus.REFUTED,
            statement_text="x^2 > x",
            canonical_form="x^2 > x",
            reproducibility=sample_reproducibility,
        )
    )
    repo.create_item(
        KnowledgeCreateRequest(
            title="Consistent claim",
            domain="algebra",
            tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
            verification_status=VerificationStatus.CANDIDATE,
            statement_text="a + b = b + a",
            reproducibility=sample_reproducibility,
        )
    )

    # Stale-dependent chain onto the hard-contradicted verified item.
    dependent = repo.create_item(
        KnowledgeCreateRequest(
            title="Dependent claim",
            domain="naturals",
            tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
            verification_status=VerificationStatus.CANDIDATE,
            statement_text="dependent on the Nat identity",
            reproducibility=sample_reproducibility,
        )
    )
    repo.add_dependency(dependent.id, verified.id, "DEPENDS_ON", {})
    grandchild = repo.create_item(
        KnowledgeCreateRequest(
            title="Grandchild claim",
            domain="naturals",
            tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
            verification_status=VerificationStatus.CANDIDATE,
            statement_text="depends on the dependent",
            reproducibility=sample_reproducibility,
        )
    )
    repo.add_dependency(grandchild.id, dependent.id, "DERIVED_FROM", {})

    report = repo.detect_contradictions()
    assert report["items_scanned"] == 7
    assert report["duplicate_groups"] == []
    stale = report["stale_dependents"]
    assert [entry["item_id"] for entry in stale] == [dependent.id, grandchild.id]
    assert stale[0]["depth"] == 1 and stale[0]["via_item_id"] == verified.id
    assert stale[1]["depth"] == 2 and stale[1]["via_item_id"] == dependent.id
    assert all(entry["item_id"] != candidate.id for entry in stale)
    hard = next(g for g in report["contradictions"] if g["severity"] == "hard")
    assert hard["verified_ids"] == [verified.id]
    assert hard["refuted_ids"] == [refuted_same.id]
    soft = next(g for g in report["contradictions"] if g["severity"] == "soft")
    assert soft["refuted_ids"] == [refuted_other.id]
    assert soft["unverified_ids"] == [candidate.id]
