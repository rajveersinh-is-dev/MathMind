import type { KnowledgeTier, VerificationStatus } from "../types/mathmind";

const STATUS_CLASS: Record<VerificationStatus, string> = {
  VERIFIED: "badge-verified",
  CANDIDATE: "badge-candidate",
  EXPERIMENTAL: "badge-experimental",
  REFUTED: "badge-refuted",
  INCONCLUSIVE: "badge-inconclusive",
  ERROR: "badge-error",
};

const TIER_CLASS: Record<KnowledgeTier, string> = {
  VERIFIED_KNOWLEDGE: "badge-verified",
  CANDIDATE_KNOWLEDGE: "badge-candidate",
  EXPERIMENTAL_EVIDENCE: "badge-experimental",
  REJECTED_OR_INVALID_RESULTS: "badge-refuted",
};

export function StatusBadge({ status }: { status: VerificationStatus }) {
  return (
    <span
      className={`badge ${STATUS_CLASS[status]}`}
      data-status={status}
      aria-label={`Verification status: ${status}`}
    >
      {status}
    </span>
  );
}

export function KnowledgeTierBadge({ tier }: { tier: KnowledgeTier }) {
  return (
    <span
      className={`badge ${TIER_CLASS[tier]}`}
      data-tier={tier}
      aria-label={`Knowledge tier: ${tier}`}
    >
      {tier}
    </span>
  );
}
