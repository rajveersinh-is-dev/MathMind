import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { mockHealth, mockMetrics } from "./testFixtures";

function okJson(body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { "Content-Type": "application/json" },
  });
}

function mockBaselineEndpoints() {
  return vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
    const url = typeof input === "string" ? input : input.toString();
    if (url.startsWith("/api/v1/health")) return okJson(mockHealth);
    if (url.startsWith("/api/v1/metrics")) return okJson(mockMetrics);
    if (url.startsWith("/api/v1/jobs")) return okJson([]);
    if (url.startsWith("/api/v1/operators")) return okJson({ operators: [] });
    if (url.startsWith("/api/v1/experiments")) return okJson([]);
    if (url.startsWith("/api/v1/knowledge")) return okJson([]);
    if (url.startsWith("/api/v1/orchestrator/learning")) {
      return okJson({ total_executions: 0, stats: [] });
    }
    if (url.startsWith("/api/v1/verify/artifacts")) return okJson([]);
    if (url.startsWith("/api/v1/benchmarks/datasets")) return okJson([]);
    if (url.startsWith("/api/v1/benchmarks/results")) return okJson([]);
    if (url.startsWith("/api/v1/demos")) return okJson([]);
    return okJson({});
  });
}

describe("App Navigation across all 10 views", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("navigates across all 10 views via <nav aria-label='Primary'>", async () => {
    mockBaselineEndpoints();
    const user = userEvent.setup();
    render(<App />);

    const nav = screen.getByRole("navigation", { name: "Primary" });
    expect(nav).toBeInTheDocument();
    expect(screen.getByRole("main")).toBeInTheDocument();

    const expectedViews: Array<[string, RegExp]> = [
      ["Dashboard", /System Dashboard/i],
      ["Problem Explorer", /Problem & Representation Explorer/i],
      ["Invariant Explorer", /Invariant Explorer/i],
      ["Analogy Explorer", /Cross-Domain Analogy Explorer/i],
      ["Conjecture Laboratory", /Conjecture Laboratory/i],
      ["Experiment Laboratory", /Experiment Laboratory/i],
      ["Knowledge Graph", /Knowledge Graph & Epistemic Memory/i],
      ["Agent Playground", /Agent & Orchestrator Playground/i],
      ["Verification Center", /Lean 4 Formal Verification Center/i],
      ["Benchmark Center", /Benchmark & Live Demo Center/i],
    ];

    for (const [buttonLabel, headingRegex] of expectedViews) {
      const navBtn = screen.getByRole("button", { name: new RegExp(buttonLabel, "i") });
      await user.click(navBtn);
      await waitFor(() => {
        expect(
          screen.getByRole("heading", { level: 2, name: headingRegex })
        ).toBeInTheDocument();
      });
      expect(navBtn).toHaveAttribute("aria-current", "page");
    }
  });

  it("displays explicit error notice when backend is offline (never fakes data)", async () => {
    vi.spyOn(globalThis, "fetch").mockRejectedValue(
      new TypeError("Connection refused")
    );
    render(<App />);

    await waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent(
        /Cannot reach MathMind API/i
      );
    });
    expect(screen.getByText(/Offline \/ unreachable/i)).toBeInTheDocument();
  });
});
