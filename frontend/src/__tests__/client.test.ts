import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, mathmindApi } from "../api/client";
import { mockHealth, mockKnowledgeItem, mockVerificationArtifact } from "./testFixtures";

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

describe("mathmindApi REST client", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("calls /api/v1/health and /health cleanly", async () => {
    const fetchSpy = vi
      .spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(jsonResponse(mockHealth))
      .mockResolvedValueOnce(jsonResponse(mockHealth));

    const v1 = await mathmindApi.getHealth();
    const root = await mathmindApi.getHealth({ rootEndpoint: true });

    expect(v1.lean_available).toBe(true);
    expect(root.db_ok).toBe(true);
    expect(fetchSpy).toHaveBeenNthCalledWith(
      1,
      "/api/v1/health",
      expect.any(Object)
    );
    expect(fetchSpy).toHaveBeenNthCalledWith(
      2,
      "/health",
      expect.any(Object)
    );
  });

  it("throws typed ApiError with HTTP 422 details on TierPromotionError", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      jsonResponse(
        {
          error_code: "TIER_PROMOTION_ERROR",
          message: "Cannot enter VERIFIED_KNOWLEDGE without valid Lean artifact",
          details: { tier: "VERIFIED_KNOWLEDGE" },
        },
        422
      )
    );

    await expect(
      mathmindApi.createKnowledge({
        title: "Unproven",
        domain: "algebra",
        tier: "VERIFIED_KNOWLEDGE",
        verification_status: "VERIFIED",
        statement_text: "x = x",
        reproducibility: mockKnowledgeItem.reproducibility,
      })
    ).rejects.toMatchObject({
      name: "ApiError",
      status: 422,
      errorCode: "TIER_PROMOTION_ERROR",
    });
  });

  it("throws NETWORK_ERROR ApiError when fetch rejects (backend offline)", async () => {
    vi.spyOn(globalThis, "fetch").mockRejectedValueOnce(
      new TypeError("Failed to fetch")
    );

    try {
      await mathmindApi.getMetrics();
      expect.fail("Expected ApiError");
    } catch (err) {
      expect(err).toBeInstanceOf(ApiError);
      expect((err as ApiError).errorCode).toBe("NETWORK_ERROR");
      expect((err as ApiError).status).toBe(0);
    }
  });

  it("encodes query params for knowledge listing and handles verifyLean", async () => {
    const fetchSpy = vi
      .spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(jsonResponse([mockKnowledgeItem]))
      .mockResolvedValueOnce(jsonResponse(mockVerificationArtifact));

    const items = await mathmindApi.listKnowledge({
      tier: "VERIFIED_KNOWLEDGE",
      limit: 25,
    });
    expect(items).toHaveLength(1);
    expect(fetchSpy).toHaveBeenNthCalledWith(
      1,
      "/api/v1/knowledge?tier=VERIFIED_KNOWLEDGE&limit=25",
      expect.any(Object)
    );

    const art = await mathmindApi.verifyLean({
      lean_source: "theorem add_zero_right_check (n : Nat) : n + 0 = n := Nat.add_zero n",
      theorem_name: "add_zero_right_check",
      expected_statement: "forall (n : Nat), n + 0 = n",
    });
    expect(art.verified).toBe(true);
    expect(fetchSpy).toHaveBeenNthCalledWith(
      2,
      "/api/v1/verify/lean",
      expect.objectContaining({ method: "POST" })
    );
  });
});
