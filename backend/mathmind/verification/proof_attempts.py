"""Proof-attempt v1 for Python operator candidates (parity with Rust).

Mirror of the Rust ``verify_result_candidates`` promotion path in
``mathmind-orchestrator``: candidates carrying a Lean source are verified
through the full artifact contract; bare theorem-header skeletons (no
proof term) are first completed with a bounded ordered tactic set. A
candidate is promoted to ``VERIFIED`` *only* when the Lean artifact
passes every contract check — tactic success without a passing kernel
artifact never promotes. ``ring`` is deliberately excluded: the bundled
workspace is core-only and ``ring`` is unavailable there (the attempt
fails elaboration and surfaces a synthetic ``sorryAx``, which the
contract then rejects).
"""

from __future__ import annotations

from collections.abc import Callable
from pathlib import Path

from mathmind.core.cancellation import CancellationToken
from mathmind.core.enums import VerificationStatus
from mathmind.core.schemas import (
    CandidateResult,
    EvidenceItem,
    LeanVerifyRequest,
    VerificationArtifactDTO,
)

PROOF_ATTEMPT_TACTICS: tuple[str, ...] = ("omega", "simp", "decide")

STANDARD_LEAN_AXIOMS: frozenset[str] = frozenset(
    {"propext", "Classical.choice", "Quot.sound"}
)

VerifyFn = Callable[..., VerificationArtifactDTO]


def extract_theorem_name(lean_source: str) -> str | None:
    tokens = lean_source.split()
    for index, token in enumerate(tokens):
        if token == "theorem" and index + 1 < len(tokens):
            return tokens[index + 1]
    return None


def bare_header_expected_statement(lean_source: str, theorem_name: str) -> str | None:
    """Expected statement from a bare header's own binders + body."""
    search_from = 0
    while True:
        idx = lean_source.find("theorem", search_from)
        if idx < 0:
            return None
        after_keyword = lean_source[idx + len("theorem") :].lstrip()
        if after_keyword.startswith(theorem_name):
            after_name = after_keyword[len(theorem_name) :]
            separator_ok = (
                not after_name
                or after_name[0].isspace()
                or after_name[0] in "(:"
            )
            if separator_ok:
                tail = after_name.strip()
                expected = tail[1:].strip() if tail.startswith(":") else tail
                return expected or None
        search_from = idx + len("theorem")


def _normalized_theorem_name(name: str) -> str:
    normalized = name.strip()
    if normalized.startswith("@"):
        normalized = normalized[1:]
    if normalized.startswith("_root_."):
        normalized = normalized[len("_root_.") :]
    return normalized.strip()


def artifact_contract_violations(
    artifact: VerificationArtifactDTO, theorem_name: str, expected_statement: str
) -> list[str]:
    """Every way ``artifact`` fails the full Lean contract for the request."""
    violations: list[str] = []
    if not artifact.verified:
        violations.append("verified=false")
    if artifact.backend != "lean4":
        violations.append(f"backend={artifact.backend!r} (expected \"lean4\")")
    if artifact.exit_code != 0:
        violations.append(f"exit_code={artifact.exit_code}")
    if artifact.has_sorry:
        violations.append("has_sorry=true")
    if artifact.forbidden_constructs:
        violations.append(f"forbidden_constructs={artifact.forbidden_constructs!r}")
    if artifact.unintended_axioms:
        violations.append(f"unintended_axioms={artifact.unintended_axioms!r}")
    unexpected = [a for a in artifact.axioms_used if a not in STANDARD_LEAN_AXIOMS]
    if unexpected:
        violations.append(f"non_standard_axioms={unexpected!r}")
    if not artifact.statement_matched:
        violations.append("statement_matched=false")
    if _normalized_theorem_name(artifact.theorem_name) != _normalized_theorem_name(
        theorem_name
    ):
        violations.append(
            f"theorem_name={artifact.theorem_name!r} (expected {theorem_name!r})"
        )
    if artifact.expected_statement.strip() != expected_statement.strip():
        violations.append(
            f"expected_statement={artifact.expected_statement!r} "
            f"(expected {expected_statement.strip()!r})"
        )
    return violations


def _default_verify(
    request: LeanVerifyRequest,
    *,
    lean_workspace: str | Path | None,
    cancellation_token: CancellationToken | None,
) -> VerificationArtifactDTO:
    from mathmind.verification.lean_backend import verify_lean_code

    return verify_lean_code(
        request,
        lean_workspace=lean_workspace,
        cancellation_token=cancellation_token,
    )


def verify_candidates_with_proof_attempts(
    candidates: list[CandidateResult],
    *,
    timeout_s: float = 30.0,
    lean_workspace: str | Path | None = None,
    cancellation_token: CancellationToken | None = None,
    verify_fn: VerifyFn | None = None,
) -> tuple[list[CandidateResult], list[VerificationArtifactDTO], list[str], list[EvidenceItem]]:
    """Verify candidates, completing bare skeletons with tactic attempts.

    Returns ``(candidates, artifacts, limitations, evidence)`` with new
    candidate objects (inputs are frozen and never mutated). The last
    failed bare attempt's artifact is returned for inspection, matching
    the Rust path; successful attempts return their passing artifact.
    """
    verify = verify_fn or _default_verify
    new_candidates: list[CandidateResult] = []
    artifacts: list[VerificationArtifactDTO] = []
    limitations: list[str] = []
    evidence: list[EvidenceItem] = []

    for candidate in candidates:
        metadata = dict(candidate.metadata)
        status = candidate.verification_status
        if status == VerificationStatus.VERIFIED:
            status = VerificationStatus.CANDIDATE
            if "artifact_id" in metadata:
                metadata["downgraded_artifact_id"] = metadata.pop("artifact_id")
            limitations.append(
                f"Candidate '{candidate.id}' claimed VERIFIED before this Lean "
                "check; downgraded to CANDIDATE (operators cannot mint VERIFIED)."
            )
        if status == VerificationStatus.REFUTED or not candidate.formalizable_lean:
            new_candidates.append(
                candidate.model_copy(update={"verification_status": status, "metadata": metadata})
            )
            continue

        lean_source = candidate.formalizable_lean
        theorem_name = extract_theorem_name(lean_source)
        if theorem_name is None:
            limitations.append(
                f"Skipped Lean verification of candidate '{candidate.id}': "
                "skeleton declares no named theorem."
            )
            new_candidates.append(
                candidate.model_copy(update={"verification_status": status, "metadata": metadata})
            )
            continue

        canonical_expected = (
            candidate.canonical_form or candidate.expression
        )
        bare_header = ":=" not in lean_source
        attempts: list[tuple[str | None, str, str]] = []
        header_expected = (
            bare_header_expected_statement(lean_source, theorem_name) if bare_header else None
        )
        if bare_header and header_expected is not None:
            attempts = [
                (tactic, f"{lean_source} := by {tactic}", header_expected)
                for tactic in PROOF_ATTEMPT_TACTICS
            ]
        else:
            attempts = [(None, lean_source, canonical_expected)]

        attempt_failures: list[str] = []
        last_failed: VerificationArtifactDTO | None = None
        for tactic, attempt_source, expected_statement in attempts:
            if cancellation_token is not None and cancellation_token.is_cancelled():
                limitations.append(
                    "Lean verification stopped: orchestration was cancelled."
                )
                break
            try:
                request = LeanVerifyRequest(
                    lean_source=attempt_source,
                    theorem_name=theorem_name,
                    expected_statement=expected_statement,
                    timeout_s=max(0.5, min(120.0, float(timeout_s))),
                )
                artifact = verify(
                    request,
                    lean_workspace=lean_workspace,
                    cancellation_token=cancellation_token,
                )
            except Exception as error:  # verifier infra failure: stop attempts
                limitations.append(
                    f"Lean verification of '{theorem_name}' could not run: {error}"
                )
                break
            violations = artifact_contract_violations(
                artifact, theorem_name, expected_statement
            )
            if not violations:
                status = VerificationStatus.VERIFIED
                metadata["artifact_id"] = artifact.id
                metadata["theorem_name"] = theorem_name
                if tactic is not None:
                    metadata["proof_tactic"] = tactic
                tactic_note = (
                    f" Proof completed by attempted tactic '{tactic}'."
                    if tactic is not None
                    else ""
                )
                evidence.append(
                    EvidenceItem(
                        kind="lean_kernel_verification",
                        description=(
                            f"Lean 4 kernel check passed for theorem '{theorem_name}' "
                            f"(axioms: {artifact.axioms_used}).{tactic_note}"
                        ),
                        symbolic_check=True,
                        data={
                            "artifact_id": artifact.id,
                            "theorem_name": theorem_name,
                            "axioms_used": list(artifact.axioms_used),
                            "statement_matched": artifact.statement_matched,
                            "unintended_axioms": list(artifact.unintended_axioms),
                        },
                    )
                )
                artifacts.append(artifact)
                last_failed = None
                break
            if tactic is not None:
                attempt_failures.append(f"{tactic} rejected: {', '.join(violations)}")
                last_failed = artifact
            else:
                limitations.append(
                    f"Lean verification rejected '{theorem_name}': {', '.join(violations)}."
                )
                artifacts.append(artifact)
                break

        if last_failed is not None:
            limitations.append(
                f"Proof attempts for '{theorem_name}' failed: {'; '.join(attempt_failures)}"
            )
            artifacts.append(last_failed)

        new_candidates.append(
            candidate.model_copy(update={"verification_status": status, "metadata": metadata})
        )

    return new_candidates, artifacts, limitations, evidence
