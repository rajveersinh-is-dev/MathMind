"""Core enumerations for verification status and knowledge tiers."""

from __future__ import annotations

from enum import Enum


class VerificationStatus(str, Enum):
    """Formal and empirical verification states for mathematical outputs."""

    VERIFIED = "VERIFIED"
    CANDIDATE = "CANDIDATE"
    EXPERIMENTAL = "EXPERIMENTAL"
    REFUTED = "REFUTED"
    INCONCLUSIVE = "INCONCLUSIVE"
    ERROR = "ERROR"


class KnowledgeTier(str, Enum):
    """Epistemic storage tiers enforcing strict anti-conflation."""

    VERIFIED_KNOWLEDGE = "VERIFIED_KNOWLEDGE"
    CANDIDATE_KNOWLEDGE = "CANDIDATE_KNOWLEDGE"
    EXPERIMENTAL_EVIDENCE = "EXPERIMENTAL_EVIDENCE"
    REJECTED_OR_INVALID_RESULTS = "REJECTED_OR_INVALID_RESULTS"


TIER_ALLOWED_STATUSES: dict[KnowledgeTier, frozenset[VerificationStatus]] = {
    KnowledgeTier.VERIFIED_KNOWLEDGE: frozenset({VerificationStatus.VERIFIED}),
    KnowledgeTier.CANDIDATE_KNOWLEDGE: frozenset({VerificationStatus.CANDIDATE}),
    KnowledgeTier.EXPERIMENTAL_EVIDENCE: frozenset(
        {VerificationStatus.EXPERIMENTAL, VerificationStatus.INCONCLUSIVE}
    ),
    KnowledgeTier.REJECTED_OR_INVALID_RESULTS: frozenset(
        {VerificationStatus.REFUTED, VerificationStatus.ERROR}
    ),
}


def is_tier_compatible_with_status(
    tier: KnowledgeTier, status: VerificationStatus
) -> bool:
    """Return True if verification status is permitted in the target knowledge tier."""
    return status in TIER_ALLOWED_STATUSES.get(tier, frozenset())
