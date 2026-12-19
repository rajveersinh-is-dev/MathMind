import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import {
  makeOperatorOutput,
  makeRepro,
  mockEnv,
  mockHealth,
  mockKnowledgeItem,
  mockMetrics,
  mockVerificationArtifact,
} from "./testFixtures";

function okJson(body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { "Content-Type": "application/json" },
  });
}

describe("Live-API View Flows", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("Problem Explorer submits analyze_structure + search_representations and renders SVG graph", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.startsWith("/api/v1/health")) return okJson(mockHealth);
      if (url.includes("/operators/analyze_structure")) {
        return okJson(
          makeOperatorOutput("analyze_structure", {
            candidates: [
              {
                id: "ast_1",
                title: "Parsed AST",
                domain: "algebra",
                expression: "3*x*(x + 1)",
                canonical_form: "3*x**2 + 3*x",
                score: 1.0,
                verification_status: "CANDIDATE",
                holding_conditions: [],
                formalizable_lean: null,
                metadata: {
                  structural_fingerprint: "fp_123",
                  symmetries: ["identity"],
                  operation_histogram: { Add: 1, Mul: 2 },
                },
              },
            ],
          })
        );
      }
      if (url.includes("/operators/search_representations")) {
        return okJson(makeOperatorOutput("search_representations"));
      }
      return okJson({});
    });

    const user = userEvent.setup();
    render(<App initialView="problem-explorer" />);

    await user.click(
      screen.getByRole("button", {
        name: /Analyze Structure & Search Representations/i,
      })
    );

    await waitFor(() => {
      expect(screen.getByText(/fp_123/i)).toBeInTheDocument();
      expect(
        screen.getByRole("img", {
          name: /Interactive representation transformation graph/i,
        })
      ).toBeInTheDocument();
    });
  });

  it("Invariant Explorer sends formalizable Lean theorem directly to Verification Center and audits it", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.startsWith("/api/v1/health")) return okJson(mockHealth);
      if (url.includes("/operators/discover_invariants")) {
        return okJson(makeOperatorOutput("discover_invariants"));
      }
      if (url.startsWith("/api/v1/verify/artifacts")) return okJson([]);
      if (url.startsWith("/api/v1/verify/lean")) {
        return okJson(mockVerificationArtifact);
      }
      return okJson({});
    });

    const user = userEvent.setup();
    render(<App initialView="invariant-explorer" />);

    await user.click(
      screen.getByRole("button", { name: /Discover Invariants/i })
    );

    const sendBtn = await screen.findByRole("button", {
      name: /Send to Verification Center/i,
    });
    await user.click(sendBtn);

    await waitFor(() => {
      expect(
        screen.getByRole("heading", {
          level: 2,
          name: /Lean 4 Formal Verification Center/i,
        })
      ).toBeInTheDocument();
    });

    expect(screen.getByLabelText(/Theorem Name/i)).toHaveValue("inv_sum");

    await user.click(
      screen.getByRole("button", { name: /Verify with Lean 4/i })
    );

    await waitFor(() => {
      const audit = screen.getByTestId("verification-audit-result");
      expect(audit).toHaveTextContent("VERIFIED");
      expect(audit).toHaveTextContent("MATCHED");
      expect(audit).toHaveTextContent("has_sorry=false");
    });
  });

  it("Knowledge Graph filters across 4 tiers, renders DAG, and imports bundle with downgrade warnings", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.startsWith("/api/v1/health")) return okJson(mockHealth);
      if (url.startsWith("/api/v1/knowledge/export")) {
        return okJson({
          bundle_version: "1.0",
          exported_at: "2026-12-15T10:00:00Z",
          checksum_sha256: "abc123",
          items: [mockKnowledgeItem],
          dependencies: [],
          verification_artifacts: [mockVerificationArtifact],
        });
      }
      if (url.startsWith("/api/v1/knowledge/import")) {
        return okJson({
          imported_count: 1,
          skipped_count: 0,
          downgraded_ids: ["ki_bad"],
          warnings: ["Downgraded ki_bad to CANDIDATE_KNOWLEDGE"],
          imported_ids: ["ki_bad"],
        });
      }
      if (url.includes("/dependencies")) {
        return okJson({
          root_id: mockKnowledgeItem.id,
          nodes: [mockKnowledgeItem],
          edges: [],
          ancestors: [],
          descendants: [],
        });
      }
      if (url.startsWith(`/api/v1/knowledge/${mockKnowledgeItem.id}`)) {
        return okJson(mockKnowledgeItem);
      }
      if (url.startsWith("/api/v1/knowledge")) {
        return okJson([mockKnowledgeItem]);
      }
      return okJson({});
    });

    const user = userEvent.setup();
    render(<App initialView="knowledge-graph" />);

    await waitFor(() => {
      expect(
        screen.getByRole("img", { name: /Knowledge dependency DAG/i })
      ).toBeInTheDocument();
    });

    await user.click(
      screen.getByRole("tab", { name: "CANDIDATE_KNOWLEDGE" })
    );
    expect(
      screen.getByRole("tab", { name: "CANDIDATE_KNOWLEDGE" })
    ).toHaveAttribute("aria-selected", "true");

    await user.click(
      screen.getByRole("button", { name: /Export Tier Bundle/i })
    );
    await waitFor(() => {
      expect(screen.getByText(/SHA-256:/i)).toBeInTheDocument();
    });

    await user.click(
      screen.getByRole("button", { name: /Import & Re-Verify Bundle/i })
    );
    await waitFor(() => {
      expect(
        screen.getByText(/Downgraded ki_bad to CANDIDATE_KNOWLEDGE/i)
      ).toBeInTheDocument();
    });
  });

  it("Experiment Laboratory runs experiment and renders SVG plot", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.startsWith("/api/v1/health")) return okJson(mockHealth);
      if (url.startsWith("/api/v1/experiments/run")) {
        return okJson({
          id: "exp_001",
          experiment_type: "symbolic_sweep",
          expression: "n*(n + 1)/2",
          parameters: { n: [1, 2, 3] },
          predicate: null,
          seed: 20261215,
          verification_status: "EXPERIMENTAL",
          summary: {
            points: [
              { x: 1, y: 1 },
              { x: 2, y: 3 },
              { x: 3, y: 6 },
            ],
          },
          reproducibility: makeRepro("experiment", "EXPERIMENTAL"),
          created_at: "2026-12-15T10:10:00Z",
        });
      }
      if (url.startsWith("/api/v1/experiments")) return okJson([]);
      return okJson({});
    });

    const user = userEvent.setup();
    render(<App initialView="experiment-laboratory" />);

    await user.click(screen.getByRole("button", { name: /Run Experiment/i }));

    await waitFor(() => {
      expect(
        screen.getByRole("img", {
          name: /Experiment numeric sweep and scaling plot/i,
        })
      ).toBeInTheDocument();
    });
  });

  it("Agent Playground orchestrates and Benchmark Center runs Configs A/B/C and demos", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.startsWith("/api/v1/health")) return okJson(mockHealth);
      if (url.startsWith("/api/v1/metrics")) return okJson(mockMetrics);
      if (url.startsWith("/api/v1/orchestrate")) {
        return okJson({
          orchestration_id: "orch_1",
          problem_class: "polynomial_algebra",
          steps: [
            {
              step_index: 0,
              operator_name: "analyze_structure",
              rationale_breakdown: [
                {
                  factor: "domain_fit",
                  value: 0.9,
                  weight: 1.0,
                  explanation: "Best match for polynomial_algebra",
                },
              ],
              output: makeOperatorOutput("analyze_structure"),
            },
          ],
          final_verification_status: "CANDIDATE",
          summary: "Completed 1 reasoning step.",
          suggested_next_operations: [],
          reproducibility: makeRepro("orchestrate"),
        });
      }
      if (url.startsWith("/api/v1/orchestrator/learning")) {
        return okJson({ total_executions: 1, stats: [] });
      }
      if (url.startsWith("/api/v1/benchmarks/datasets")) {
        return okJson([
          {
            dataset_id: "public_core",
            name: "Public Core",
            description: "Core math suite",
            task_count: 10,
            domains: ["algebra"],
          },
        ]);
      }
      if (url.startsWith("/api/v1/benchmarks/results")) return okJson([]);
      if (url.startsWith("/api/v1/benchmarks/run")) {
        return okJson({
          report_id: "rep_1",
          created_at: "2026-12-15T10:15:00Z",
          seed: 20261215,
          datasets: ["public_core"],
          configurations: ["A", "B", "C"],
          summary_metrics: {
            A: { accuracy: 0.4, verified_rate: 0.1 },
            B: { accuracy: 0.6, verified_rate: 0.2 },
            C: { accuracy: 0.9, verified_rate: 0.5 },
          },
          ablation_metrics: {},
          failure_analysis: [],
          task_results: [],
          environment: mockEnv,
          notes: [],
        });
      }
      if (url.startsWith("/api/v1/demos/demo_01/run")) {
        return okJson({
          demo_id: "demo_01",
          title: "Invariant Discovery Demo",
          success: true,
          summary: "Discovered and formally verified invariant.",
          verification_status: "VERIFIED",
          duration_ms: 42.1,
          outputs: { invariant: "x + y = 8" },
          artifacts: [],
        });
      }
      if (url.startsWith("/api/v1/demos")) {
        return okJson([
          {
            demo_id: "demo_01",
            title: "Invariant Discovery Demo",
            description: "End-to-end invariant discovery + Lean 4",
            operators_used: ["discover_invariants"],
          },
        ]);
      }
      return okJson({});
    });

    const user = userEvent.setup();
    render(<App initialView="agent-playground" />);

    await user.click(screen.getByRole("button", { name: /Run Orchestrate/i }));
    await waitFor(() => {
      expect(
        screen.getByText("Completed 1 reasoning step.")
      ).toBeInTheDocument();
      expect(screen.getByText("domain_fit")).toBeInTheDocument();
    });

    await user.click(screen.getByRole("button", { name: /Benchmark Center/i }));

    await waitFor(() => {
      expect(screen.getByText(/Public Core/i)).toBeInTheDocument();
    });

    await user.click(
      screen.getByRole("button", { name: /Run Benchmarks \(A vs B vs C\)/i })
    );
    await waitFor(() => {
      expect(
        screen.getByRole("img", {
          name: /Benchmark accuracy and formal verification rate chart/i,
        })
      ).toBeInTheDocument();
    });

    await user.click(screen.getByRole("button", { name: /Run Demo/i }));
    await waitFor(() => {
      expect(
        screen.getByText(/Discovered and formally verified invariant/i)
      ).toBeInTheDocument();
    });
  });

  it("Analogy Explorer classifies correspondence and Conjecture Laboratory shows counterexample + sub-lemmas", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.startsWith("/api/v1/health")) return okJson(mockHealth);
      if (url.includes("/operators/transfer_analogy")) {
        return okJson(
          makeOperatorOutput("transfer_analogy", {
            candidates: [
              {
                id: "an_1",
                title: "Group to Permutation Matrix",
                domain: "cross_domain",
                expression: "Z_3 ~= C_3",
                canonical_form: "Z_3 ~= C_3",
                score: 1.0,
                verification_status: "CANDIDATE",
                holding_conditions: [],
                formalizable_lean: null,
                metadata: { classification: "EXACT_ISOMORPHISM" },
              },
            ],
          })
        );
      }
      if (url.includes("/operators/attack_conjecture")) {
        return okJson(
          makeOperatorOutput("attack_conjecture", {
            verification_status: "REFUTED",
            candidates: [
              {
                id: "rep_1",
                title: "Weakest Repair",
                domain: "integers",
                expression: "n < 40",
                canonical_form: "n < 40",
                score: 0.9,
                verification_status: "CANDIDATE",
                holding_conditions: ["n < 40"],
                formalizable_lean: null,
                metadata: { kind: "repair" },
              },
            ],
            evidence: [
              {
                kind: "counterexample",
                description: "40^2 + 40 + 41 = 41^2 is composite",
                symbolic_check: false,
                numerical_trials: 41,
                counterexample: { n: 40 },
                data: {},
              },
            ],
          })
        );
      }
      if (url.includes("/operators/generate_intermediate_lemmas")) {
        return okJson(makeOperatorOutput("generate_intermediate_lemmas"));
      }
      return okJson({});
    });

    const user = userEvent.setup();
    render(<App initialView="analogy-explorer" />);

    await user.click(
      screen.getByRole("button", { name: /Analyze & Transfer Analogy/i })
    );
    await waitFor(() => {
      expect(screen.getByText("EXACT_ISOMORPHISM")).toBeInTheDocument();
    });

    await user.click(
      screen.getByRole("button", { name: /Conjecture Laboratory/i })
    );
    await user.click(
      screen.getByRole("button", {
        name: /Attack Conjecture & Generate Sub-Lemmas/i,
      })
    );
    await waitFor(() => {
      expect(
        screen.getByText(/Minimal Counterexample Found:/i)
      ).toBeInTheDocument();
      expect(screen.getByText(/Sub-Lemma Decomposition Tree/i)).toBeInTheDocument();
    });
  });

  it("Agent Playground supports async orchestration job polling and cancellation", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.startsWith("/api/v1/health")) return okJson(mockHealth);
      if (url.startsWith("/api/v1/orchestrator/learning")) {
        return okJson({ total_executions: 0, stats: [] });
      }
      if (url.startsWith("/api/v1/orchestrate")) {
        return okJson({
          job_id: "job_async_1",
          kind: "orchestrate",
          status: "RUNNING",
          created_at: "2026-12-15T10:20:00Z",
          poll_url: "/api/v1/jobs/job_async_1",
        });
      }
      if (url === "/api/v1/jobs/job_async_1/cancel") {
        return okJson({
          job_id: "job_async_1",
          kind: "orchestrate",
          status: "CANCELLED",
          progress: 0.4,
          result: null,
          error: "Cancelled by user",
          created_at: "2026-12-15T10:20:00Z",
          updated_at: "2026-12-15T10:20:01Z",
        });
      }
      if (url === "/api/v1/jobs/job_async_1") {
        return okJson({
          job_id: "job_async_1",
          kind: "orchestrate",
          status: "RUNNING",
          progress: 0.4,
          result: null,
          error: null,
          created_at: "2026-12-15T10:20:00Z",
          updated_at: "2026-12-15T10:20:00Z",
        });
      }
      return okJson({});
    });

    const user = userEvent.setup();
    render(<App initialView="agent-playground" />);

    await user.click(
      screen.getByLabelText(/Execute asynchronously/i)
    );
    await user.click(screen.getByRole("button", { name: /Run Orchestrate/i }));

    const cancelBtn = await screen.findByRole("button", {
      name: /Cancel Job/i,
    });
    await user.click(cancelBtn);

    await waitFor(() => {
      expect(screen.getByText("CANCELLED")).toBeInTheDocument();
    });
  });
});
