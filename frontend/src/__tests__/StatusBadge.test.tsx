import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { KnowledgeTierBadge, StatusBadge } from "../components/StatusBadge";
import {
  isTierCompatibleWithStatus,
  KNOWLEDGE_TIERS,
  VERIFICATION_STATUSES,
} from "../types/mathmind";

describe("StatusBadge & KnowledgeTierBadge", () => {
  it("renders distinct accessible badges for all 6 VerificationStatus values", () => {
    const expectedClass: Record<string, string> = {
      VERIFIED: "badge-verified",
      CANDIDATE: "badge-candidate",
      EXPERIMENTAL: "badge-experimental",
      REFUTED: "badge-refuted",
      INCONCLUSIVE: "badge-inconclusive",
      ERROR: "badge-error",
    };

    render(
      <div>
        {VERIFICATION_STATUSES.map((status) => (
          <StatusBadge key={status} status={status} />
        ))}
      </div>
    );

    for (const status of VERIFICATION_STATUSES) {
      const el = screen.getByLabelText(`Verification status: ${status}`);
      expect(el).toHaveTextContent(status);
      expect(el).toHaveClass("badge", expectedClass[status]);
    }
  });

  it("renders all 4 KnowledgeTier badges and enforces epistemic tier compatibility", () => {
    render(
      <div>
        {KNOWLEDGE_TIERS.map((tier) => (
          <KnowledgeTierBadge key={tier} tier={tier} />
        ))}
      </div>
    );

    for (const tier of KNOWLEDGE_TIERS) {
      expect(screen.getByLabelText(`Knowledge tier: ${tier}`)).toHaveTextContent(
        tier
      );
    }

    expect(isTierCompatibleWithStatus("VERIFIED_KNOWLEDGE", "VERIFIED")).toBe(
      true
    );
    expect(isTierCompatibleWithStatus("VERIFIED_KNOWLEDGE", "CANDIDATE")).toBe(
      false
    );
    expect(
      isTierCompatibleWithStatus("EXPERIMENTAL_EVIDENCE", "EXPERIMENTAL")
    ).toBe(true);
    expect(
      isTierCompatibleWithStatus("REJECTED_OR_INVALID_RESULTS", "REFUTED")
    ).toBe(true);
  });
});
