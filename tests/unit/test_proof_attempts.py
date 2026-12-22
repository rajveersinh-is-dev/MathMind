"""Proof-attempt v1 (Python parity with the Rust promotion path).

Fake-verifier contract tests pin the semantics without Lean; one
real-Lean test exercises the full kernel gate when Lean is available.
"""

from __future__ import annotations

from pathlib import Path

import pytest

from mathmind.core.enums import VerificationStatus
from mathmind.core.schemas import (
    CandidateResult,
    LeanVerifyRequest,
    VerificationArtifactDTO,
)
from mathmind.verification.proof_attempts import (
    artifact_contract_violations,
    bare_header_expected_statement,
    extract_theorem_name,
    verify_candidates_with_proof_attempts,
)


def _artifact(
    request: LeanVerifyRequest,
    *,
    verified: bool = True,
    axioms: list[str] | None = None,
) -> VerificationArtifactDTO:
    return VerificationArtifactDTO(
        id="va_test",
        backend="lean4",
        theorem_name=request.theorem_name,
        expected_statement=request.expected_statement,
        exit_code=0 if verified else 1,
        stdout="",
        stderr="",
        has_sorry=False,
        axioms_used=list(axioms or ["propext"]),
        statement_matched=True,
        verified=verified,
        created_at="2026-12-22T00:00:00Z",
    )


def _candidate(
    source: str,
    *,
    name: str = "t",
    status: VerificationStatus = VerificationStatus.CANDIDATE,
    canonical: str = "a + b = b + a",
) -> CandidateResult:
    return CandidateResult(
        id=f"cand-{name}",
        title="test candidate",
        domain="algebra",
        expression=canonical,
        canonical_form=canonical,
        score=0.5,
        verification_status=status,
        formalizable_lean=source,
    )


def _accepting(request, **_kwargs):
    return _artifact(request)


def _rejecting(request, **_kwargs):
    return _artifact(request, verified=False)


def _only_simp(request, **_kwargs):
    if "by simp" in request.lean_source:
        return _artifact(request)
    return _artifact(request, verified=False)


def test_bare_header_parsing() -> None:
    source = "theorem t (a : Int) (b : Int) : a + b = b + a"
    assert extract_theorem_name(source) == "t"
    assert bare_header_expected_statement(source, "t") == "(a : Int) (b : Int) : a + b = b + a"
    assert bare_header_expected_statement("theorem t2 : True", "t2") == "True"
    assert bare_header_expected_statement("no theorem here", "t") is None


def test_bare_candidate_promoted_only_by_passing_artifact() -> None:
    cand = _candidate("theorem t (a b : Int) : a + b = b + a")
    new, artifacts, limitations, evidence = verify_candidates_with_proof_attempts(
        [cand], verify_fn=_accepting
    )
    assert new[0].verification_status == VerificationStatus.VERIFIED
    assert new[0].metadata["proof_tactic"] == "omega"
    assert new[0].metadata["artifact_id"] == "va_test"
    assert any(item.kind == "lean_kernel_verification" for item in evidence)
    assert len(artifacts) == 1 and artifacts[0].verified


def test_bare_candidate_attempts_fall_through_to_simp() -> None:
    cand = _candidate("theorem t (a b : Int) : a + b = b + a")
    new, _artifacts, _limitations, _evidence = verify_candidates_with_proof_attempts(
        [cand], verify_fn=_only_simp
    )
    assert new[0].verification_status == VerificationStatus.VERIFIED
    assert new[0].metadata["proof_tactic"] == "simp"


def test_bare_candidate_all_attempts_rejected_never_promotes() -> None:
    cand = _candidate("theorem t (a b : Int) : a = b", canonical="a = b")
    new, artifacts, limitations, _evidence = verify_candidates_with_proof_attempts(
        [cand], verify_fn=_rejecting
    )
    assert new[0].verification_status == VerificationStatus.CANDIDATE
    assert any("Proof attempts for 't' failed" in line for line in limitations)
    assert any("omega rejected" in line for line in limitations)
    # Last failed attempt artifact is returned for inspection (Rust parity).
    assert len(artifacts) == 1 and not artifacts[0].verified


def test_complete_proof_single_attempt_and_rejection_wording() -> None:
    cand = _candidate("theorem t (a b : Int) : a + b = b + a := by omega")
    new, artifacts, limitations, _evidence = verify_candidates_with_proof_attempts(
        [cand], verify_fn=_rejecting
    )
    assert new[0].verification_status == VerificationStatus.CANDIDATE
    assert any("Lean verification rejected 't'" in line for line in limitations)
    assert len(artifacts) == 1


def test_preclaimed_verified_is_downgraded() -> None:
    cand = _candidate(
        "theorem t (a b : Int) : a + b = b + a",
        status=VerificationStatus.VERIFIED,
    )
    new, _a, limitations, _e = verify_candidates_with_proof_attempts(
        [cand], verify_fn=_rejecting
    )
    assert new[0].verification_status == VerificationStatus.CANDIDATE
    assert any("downgraded to CANDIDATE" in line for line in limitations)


def test_contract_rejects_sorry_and_nonstandard_axioms() -> None:
    request = LeanVerifyRequest(
        lean_source="theorem t : True := by sorry",
        theorem_name="t",
        expected_statement="True",
    )
    bad = _artifact(request).model_copy(update={"has_sorry": True, "axioms_used": ["sorryAx"]})
    violations = artifact_contract_violations(bad, "t", "True")
    assert "has_sorry=true" in violations
    assert any(v.startswith("non_standard_axioms") for v in violations)
    choice = _artifact(request, axioms=["propext", "Classical.choice", "Quot.sound"])
    assert artifact_contract_violations(choice, "t", "True") == []


@pytest.mark.skipif(
    not Path("lean_workspace/lakefile.toml").exists(),
    reason="Lean workspace not present",
)
def test_real_lean_omega_proof_attempt_promotes() -> None:
    cand = _candidate(
        "theorem t_retry_ok (a b : Int) : a + b = b + a",
        name="t_retry_ok",
    )
    new, artifacts, limitations, _e = verify_candidates_with_proof_attempts(
        [cand], timeout_s=60.0, lean_workspace=Path("lean_workspace")
    )
    assert any(a.verified for a in artifacts), limitations
    assert new[0].verification_status == VerificationStatus.VERIFIED
    assert new[0].metadata["proof_tactic"] == "omega"
