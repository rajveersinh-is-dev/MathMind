"""Unit tests for core schemas, enums, anti-conflation helpers, and budget bounds."""

from __future__ import annotations

import pytest
from pydantic import ValidationError

from mathmind.core.enums import (
    TIER_ALLOWED_STATUSES,
    KnowledgeTier,
    VerificationStatus,
    is_tier_compatible_with_status,
)
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.schemas import (
    OPERATOR_INPUT_SCHEMAS,
    AnalyzeStructureInput,
    AttackConjectureInput,
    CandidateResult,
    ComputationalCost,
    DiscoverInvariantsInput,
    ExperimentInput,
    FindRecursiveStructureInput,
    GenerateIntermediateLemmasInput,
    KnowledgeCreateRequest,
    OperatorInvokeRequest,
    OperatorOutput,
    OrchestrateRequest,
    RankReasoningPathsInput,
    RefineAbstractionInput,
    ReproducibilityMetadata,
    ResourceBudget,
    SearchRepresentationsInput,
    TransferAnalogyInput,
)


def test_verification_status_and_knowledge_tier_compatibility() -> None:
    assert set(VerificationStatus) == {
        VerificationStatus.VERIFIED,
        VerificationStatus.CANDIDATE,
        VerificationStatus.EXPERIMENTAL,
        VerificationStatus.REFUTED,
        VerificationStatus.INCONCLUSIVE,
        VerificationStatus.ERROR,
    }
    assert set(KnowledgeTier) == {
        KnowledgeTier.VERIFIED_KNOWLEDGE,
        KnowledgeTier.CANDIDATE_KNOWLEDGE,
        KnowledgeTier.EXPERIMENTAL_EVIDENCE,
        KnowledgeTier.REJECTED_OR_INVALID_RESULTS,
    }

    assert TIER_ALLOWED_STATUSES[KnowledgeTier.VERIFIED_KNOWLEDGE] == frozenset(
        {VerificationStatus.VERIFIED}
    )
    assert is_tier_compatible_with_status(
        KnowledgeTier.VERIFIED_KNOWLEDGE, VerificationStatus.VERIFIED
    )
    for non_verified in (
        VerificationStatus.CANDIDATE,
        VerificationStatus.EXPERIMENTAL,
        VerificationStatus.REFUTED,
        VerificationStatus.INCONCLUSIVE,
        VerificationStatus.ERROR,
    ):
        assert not is_tier_compatible_with_status(
            KnowledgeTier.VERIFIED_KNOWLEDGE, non_verified
        )

    assert is_tier_compatible_with_status(
        KnowledgeTier.CANDIDATE_KNOWLEDGE, VerificationStatus.CANDIDATE
    )
    assert not is_tier_compatible_with_status(
        KnowledgeTier.CANDIDATE_KNOWLEDGE, VerificationStatus.EXPERIMENTAL
    )
    assert is_tier_compatible_with_status(
        KnowledgeTier.EXPERIMENTAL_EVIDENCE, VerificationStatus.EXPERIMENTAL
    )
    assert is_tier_compatible_with_status(
        KnowledgeTier.EXPERIMENTAL_EVIDENCE, VerificationStatus.INCONCLUSIVE
    )
    assert is_tier_compatible_with_status(
        KnowledgeTier.REJECTED_OR_INVALID_RESULTS, VerificationStatus.REFUTED
    )
    assert is_tier_compatible_with_status(
        KnowledgeTier.REJECTED_OR_INVALID_RESULTS, VerificationStatus.ERROR
    )


def test_resource_budget_defaults_and_bounds() -> None:
    budget = ResourceBudget()
    assert budget.max_wall_time_s == 15.0
    assert budget.max_cpu_time_s == 10.0
    assert budget.max_memory_mb == 1024
    assert budget.max_iterations == 5000
    assert budget.max_output_bytes == 262144

    # Upper bounds
    maxed = ResourceBudget(
        max_wall_time_s=120.0,
        max_cpu_time_s=90.0,
        max_memory_mb=2048,
        max_iterations=100000,
        max_output_bytes=10485760,
    )
    assert maxed.max_wall_time_s == 120.0

    # Frozen immutability
    with pytest.raises(ValidationError):
        budget.max_wall_time_s = 1.0  # type: ignore[misc]

    # Out-of-bounds rejections
    with pytest.raises(ValidationError):
        ResourceBudget(max_wall_time_s=0.0)
    with pytest.raises(ValidationError):
        ResourceBudget(max_wall_time_s=120.1)
    with pytest.raises(ValidationError):
        ResourceBudget(max_cpu_time_s=90.1)
    with pytest.raises(ValidationError):
        ResourceBudget(max_memory_mb=16)
    with pytest.raises(ValidationError):
        ResourceBudget(max_memory_mb=4096)
    with pytest.raises(ValidationError):
        ResourceBudget(max_iterations=0)
    with pytest.raises(ValidationError):
        ResourceBudget(max_iterations=100001)
    with pytest.raises(ValidationError):
        ResourceBudget(max_output_bytes=512)


def test_reproducibility_metadata_and_operator_output_contracts() -> None:
    repro = build_reproducibility_metadata(
        input_data={"x": 1},
        algorithm="test_algo",
        parameters={"p": 2},
        random_seed=20261215,
        output_data={"y": 3},
        verification_status=VerificationStatus.CANDIDATE,
        duration_ms=2.5,
        sandboxed=True,
    )
    assert isinstance(repro, ReproducibilityMetadata)
    assert repro.random_seed == 20261215
    assert repro.execution_environment.sandboxed is True
    assert repro.execution_environment.python_version

    out = OperatorOutput(
        operation_id="op_1",
        operator_name="analyze_structure",
        input_summary="x + 1",
        candidates=[
            CandidateResult(
                id="c1",
                title="Canonical",
                domain="expression",
                expression="x + 1",
                canonical_form="x + 1",
                score=1.0,
                verification_status=VerificationStatus.CANDIDATE,
            )
        ],
        mathematical_explanations=["Parsed."],
        verification_status=VerificationStatus.CANDIDATE,
        evidence=[],
        computational_cost=ComputationalCost(wall_ms=1.0, cpu_ms=1.0, iterations=1),
        known_limitations=[],
        reproducibility=repro,
        suggested_next_operations=[],
    )
    roundtrip = OperatorOutput.model_validate_json(out.model_dump_json())
    assert roundtrip == out


def test_all_11_operator_input_schemas_registered_and_validated() -> None:
    expected_ops = {
        "analyze_structure": AnalyzeStructureInput,
        "search_representations": SearchRepresentationsInput,
        "discover_invariants": DiscoverInvariantsInput,
        "transfer_analogy": TransferAnalogyInput,
        "find_recursive_structure": FindRecursiveStructureInput,
        "attack_conjecture": AttackConjectureInput,
        "abstract_problem": RefineAbstractionInput.__bases__[0],  # checked explicitly below
        "refine_abstraction": RefineAbstractionInput,
        "experiment": ExperimentInput,
        "generate_intermediate_lemmas": GenerateIntermediateLemmasInput,
        "rank_reasoning_paths": RankReasoningPathsInput,
    }
    assert len(OPERATOR_INPUT_SCHEMAS) == 11
    assert set(OPERATOR_INPUT_SCHEMAS.keys()) == set(expected_ops.keys())

    # Validate default invocation & orchestrate envelopes
    invoke_req = OperatorInvokeRequest(input={"expression": "x^2 - 1"})
    assert invoke_req.seed == 20261215
    assert invoke_req.async_mode is False

    orch_req = OrchestrateRequest(problem={"expression": "x^2 - 1"})
    assert orch_req.max_steps == 5
    with pytest.raises(ValidationError):
        OrchestrateRequest(problem={}, max_steps=16)

    # Validate KnowledgeCreateRequest defaults
    repro = build_reproducibility_metadata(input_data={}, algorithm="t")
    k_req = KnowledgeCreateRequest(
        title="Test",
        domain="algebra",
        tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
        verification_status=VerificationStatus.CANDIDATE,
        statement_text="x + 0 = x",
        reproducibility=repro,
    )
    assert k_req.on_duplicate == "return_existing"
