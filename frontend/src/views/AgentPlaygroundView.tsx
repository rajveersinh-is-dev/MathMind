import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { mathmindApi } from "../api/client";
import { OperatorOutputPanel } from "../components/OperatorOutputPanel";
import { StateNotice } from "../components/StateNotice";
import { StatusBadge } from "../components/StatusBadge";
import {
  isJobSubmittedResponse,
  type JobStatusResponse,
  type LearningTelemetryResponse,
  type OperatorOutput,
  type OrchestrateRequest,
  type OrchestrateResponse,
  type PathObjective,
  type RankReasoningPathsInput,
} from "../types/mathmind";

export function AgentPlaygroundView() {
  const [problemJson, setProblemJson] = useState(
    JSON.stringify(
      {
        expression: "(x + y)**2 - (x**2 + 2*x*y + y**2)",
        domain: "algebra",
      },
      null,
      2
    )
  );
  const [goal, setGoal] = useState(
    "Simplify, check equivalence, and verify structural properties"
  );
  const [maxSteps, setMaxSteps] = useState(3);
  const [asyncMode, setAsyncMode] = useState(false);
  const [objective, setObjective] = useState<PathObjective>("balanced");

  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [orchestration, setOrchestration] =
    useState<OrchestrateResponse | null>(null);
  const [rankedPathsOut, setRankedPathsOut] = useState<OperatorOutput | null>(
    null
  );
  const [activeJob, setActiveJob] = useState<JobStatusResponse | null>(null);
  const [learning, setLearning] = useState<LearningTelemetryResponse | null>(
    null
  );

  const pollTimerRef = useRef<number | null>(null);

  const stopPolling = () => {
    if (pollTimerRef.current !== null) {
      window.clearInterval(pollTimerRef.current);
      pollTimerRef.current = null;
    }
  };

  const loadLearning = useCallback(async () => {
    try {
      const res = await mathmindApi.getLearningTelemetry();
      setLearning(res);
    } catch {
      // Learning stats panel reports softly if offline until user triggers action
    }
  }, []);

  useEffect(() => {
    void loadLearning();
    return () => stopPolling();
  }, [loadLearning]);

  const pollJobStatus = useCallback(
    (jobId: string) => {
      stopPolling();
      const checkOnce = async () => {
        try {
          const st = await mathmindApi.getJob(jobId);
          setActiveJob(st);
          if (
            st.status === "COMPLETED" ||
            st.status === "FAILED" ||
            st.status === "CANCELLED"
          ) {
            stopPolling();
            if (st.status === "COMPLETED" && st.result) {
              setOrchestration(st.result as unknown as OrchestrateResponse);
              void loadLearning();
            } else if (st.error) {
              setError(st.error);
            }
          }
        } catch (err) {
          stopPolling();
          setError(
            err instanceof Error ? err.message : "Failed to poll job status."
          );
        }
      };
      void checkOnce();
      pollTimerRef.current = window.setInterval(() => {
        void checkOnce();
      }, 600);
    },
    [loadLearning]
  );

  const buildProblem = (): Record<string, unknown> => {
    const parsed = JSON.parse(problemJson);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new Error("Problem payload must be a JSON object.");
    }
    return parsed as Record<string, unknown>;
  };

  const handleOrchestrate = async (e: FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);
    setActiveJob(null);
    stopPolling();

    try {
      const problem = buildProblem();
      const req: OrchestrateRequest = {
        problem,
        goal: goal.trim() || null,
        max_steps: maxSteps,
        async_mode: asyncMode,
        seed: 20261215,
      };
      const res = await mathmindApi.orchestrate(req);
      if (isJobSubmittedResponse(res)) {
        setActiveJob({
          job_id: res.job_id,
          kind: res.kind,
          status: res.status,
          progress: 0,
          result: null,
          error: null,
          created_at: res.created_at,
          updated_at: res.created_at,
        });
        pollJobStatus(res.job_id);
      } else {
        setOrchestration(res);
        void loadLearning();
      }
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Orchestration execution failed."
      );
    } finally {
      setLoading(false);
    }
  };

  const handleRankPaths = async () => {
    setLoading(true);
    setError(null);
    try {
      const problem = buildProblem();
      const input: RankReasoningPathsInput = {
        problem,
        objective,
        max_paths: 5,
      };
      const res = await mathmindApi.invokeOperator("rank_reasoning_paths", {
        input,
        async_mode: false,
      });
      if (!isJobSubmittedResponse(res)) {
        setRankedPathsOut(res);
      }
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Failed to rank reasoning paths."
      );
    } finally {
      setLoading(false);
    }
  };

  const handleCancelJob = async () => {
    if (!activeJob) return;
    try {
      const cancelled = await mathmindApi.cancelJob(activeJob.job_id);
      setActiveJob(cancelled);
      stopPolling();
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Failed to cancel background job."
      );
    }
  };

  return (
    <div className="stack">
      <header className="view-header">
        <div>
          <h2 className="view-title">Agent &amp; Orchestrator Playground</h2>
          <p className="view-desc">
            Adaptive UCB1 + domain-fit orchestrator, reasoning path ranker,
            background job polling/cancellation, Learning Layer telemetry, and
            REST/MCP payload inspector.
          </p>
        </div>
      </header>

      <form className="card stack" onSubmit={handleOrchestrate}>
        <div className="grid-2">
          <div className="field">
            <label className="field-label" htmlFor="ag-problem">
              Problem Payload JSON
            </label>
            <textarea
              id="ag-problem"
              rows={5}
              className="textarea mono"
              value={problemJson}
              onChange={(e) => setProblemJson(e.target.value)}
            />
          </div>

          <div className="stack">
            <div className="field">
              <label className="field-label" htmlFor="ag-goal">
                Goal (optional)
              </label>
              <input
                id="ag-goal"
                className="input"
                value={goal}
                onChange={(e) => setGoal(e.target.value)}
              />
            </div>

            <div className="grid-2">
              <div className="field">
                <label className="field-label" htmlFor="ag-steps">
                  Max Steps
                </label>
                <input
                  id="ag-steps"
                  type="number"
                  min={1}
                  max={15}
                  className="input mono"
                  value={maxSteps}
                  onChange={(e) => setMaxSteps(Number(e.target.value))}
                />
              </div>

              <div className="field">
                <label className="field-label" htmlFor="ag-objective">
                  Path Ranker Objective
                </label>
                <select
                  id="ag-objective"
                  className="select"
                  value={objective}
                  onChange={(e) =>
                    setObjective(e.target.value as PathObjective)
                  }
                >
                  <option value="balanced">balanced</option>
                  <option value="accuracy">accuracy</option>
                  <option value="verification_yield">verification_yield</option>
                  <option value="low_cost">low_cost</option>
                </select>
              </div>
            </div>

            <label className="row" style={{ fontSize: "0.85rem", cursor: "pointer" }}>
              <input
                type="checkbox"
                checked={asyncMode}
                onChange={(e) => setAsyncMode(e.target.checked)}
              />
              <span>Execute asynchronously (background job + polling)</span>
            </label>
          </div>
        </div>

        <div className="row">
          <button type="submit" className="btn btn-primary" disabled={loading}>
            {loading ? "Running Orchestrator..." : "Run Orchestrate"}
          </button>
          <button
            type="button"
            className="btn"
            disabled={loading}
            onClick={() => void handleRankPaths()}
          >
            Rank Reasoning Paths
          </button>
        </div>
      </form>

      {activeJob && (
        <section className="card row" style={{ justifyContent: "space-between" }}>
          <div>
            <strong>Job {activeJob.job_id}</strong> ·{" "}
            <code className="mono">{activeJob.status}</code> ·{" "}
            <code className="mono">{Math.round(activeJob.progress * 100)}%</code>
          </div>
          {(activeJob.status === "PENDING" ||
            activeJob.status === "RUNNING") && (
            <button
              type="button"
              className="btn btn-danger btn-sm"
              onClick={() => void handleCancelJob()}
            >
              Cancel Job
            </button>
          )}
        </section>
      )}

      {error && <StateNotice kind="error" message={error} />}

      {orchestration && (
        <section className="card stack">
          <div className="card-title">
            <span>
              Orchestration Trace:{" "}
              <code className="mono">{orchestration.problem_class}</code>
            </span>
            <StatusBadge status={orchestration.final_verification_status} />
          </div>
          <p style={{ margin: 0 }}>{orchestration.summary}</p>

          <div className="stack">
            {orchestration.steps.map((step) => (
              <div
                key={step.step_index}
                style={{
                  border: "1px solid var(--border-subtle)",
                  borderRadius: "8px",
                  padding: "0.75rem",
                  background: "var(--bg-input)",
                }}
              >
                <div className="row" style={{ justifyContent: "space-between" }}>
                  <strong>
                    Step {step.step_index + 1}:{" "}
                    <code className="mono">{step.operator_name}</code>
                  </strong>
                  <StatusBadge status={step.output.verification_status} />
                </div>

                {step.rationale_breakdown.length > 0 && (
                  <div className="table-wrap" style={{ marginTop: "0.55rem" }}>
                    <table className="table">
                      <thead>
                        <tr>
                          <th>Score Factor</th>
                          <th>Value</th>
                          <th>Weight</th>
                          <th>Explanation</th>
                        </tr>
                      </thead>
                      <tbody>
                        {step.rationale_breakdown.map((sf, idx) => (
                          <tr key={idx}>
                            <td className="mono">{sf.factor}</td>
                            <td className="mono">{sf.value.toFixed(3)}</td>
                            <td className="mono">{sf.weight.toFixed(2)}</td>
                            <td>{sf.explanation}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}

                <details style={{ marginTop: "0.5rem" }}>
                  <summary style={{ cursor: "pointer", fontSize: "0.82rem" }}>
                    Inspect step operator output
                  </summary>
                  <div style={{ marginTop: "0.5rem" }}>
                    <OperatorOutputPanel output={step.output} />
                  </div>
                </details>
              </div>
            ))}
          </div>

          <details>
            <summary style={{ cursor: "pointer", fontSize: "0.84rem" }}>
              MCP / REST JSON Payload Inspector
            </summary>
            <pre className="code-block" style={{ marginTop: "0.5rem" }}>
              {JSON.stringify(orchestration, null, 2)}
            </pre>
          </details>
        </section>
      )}

      {rankedPathsOut && (
        <section className="card stack">
          <h3 className="card-title">Ranked Reasoning Paths</h3>
          <OperatorOutputPanel output={rankedPathsOut} />
        </section>
      )}

      <section className="card stack">
        <div className="card-title">
          <span>Learning Layer Telemetry</span>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void loadLearning()}
          >
            Refresh Telemetry
          </button>
        </div>
        {!learning || learning.stats.length === 0 ? (
          <StateNotice
            kind="empty"
            message="No empirical learning executions recorded yet."
          />
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Operator</th>
                  <th>Problem Class</th>
                  <th>Trials</th>
                  <th>Success Rate</th>
                  <th>Verified Yields</th>
                  <th>Refutations</th>
                  <th>UCB Score</th>
                </tr>
              </thead>
              <tbody>
                {learning.stats.map((st, idx) => (
                  <tr key={idx}>
                    <td className="mono">{st.operator_name}</td>
                    <td className="mono">{st.problem_class}</td>
                    <td className="mono">{st.trials}</td>
                    <td className="mono">
                      {(st.success_rate * 100).toFixed(1)}%
                    </td>
                    <td className="mono">{st.verified_yields}</td>
                    <td className="mono">{st.refutations}</td>
                    <td className="mono">{st.ucb_preview_score.toFixed(3)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}
