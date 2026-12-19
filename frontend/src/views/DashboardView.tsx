import { useCallback, useEffect, useState } from "react";
import { mathmindApi } from "../api/client";
import { StateNotice } from "../components/StateNotice";
import { KnowledgeTierBadge } from "../components/StatusBadge";
import {
  KNOWLEDGE_TIERS,
  type HealthResponse,
  type JobStatusResponse,
  type MetricsResponse,
  type OperatorDescriptor,
  type ViewId,
} from "../types/mathmind";

interface DashboardViewProps {
  health: HealthResponse | null;
  onNavigate: (view: ViewId) => void;
  onRefreshHealth: () => void;
}

const QUICK_NAV: Array<{ view: ViewId; title: string; desc: string }> = [
  {
    view: "problem-explorer",
    title: "Problem & Representation Explorer",
    desc: "Parse expressions, matrices, graphs & explore alternative forms.",
  },
  {
    view: "invariant-explorer",
    title: "Invariant Explorer",
    desc: "Discover transition, recurrence, matrix & graph invariants.",
  },
  {
    view: "conjecture-laboratory",
    title: "Conjecture Laboratory",
    desc: "Hunt minimal counterexamples & decompose statements into sub-lemmas.",
  },
  {
    view: "verification-center",
    title: "Lean 4 Verification Center",
    desc: "4-stage comment-aware, kernel, axiom & signature audit.",
  },
  {
    view: "knowledge-graph",
    title: "Knowledge Graph",
    desc: "4-tier epistemic memory, hybrid search & dependency DAG.",
  },
  {
    view: "benchmark-center",
    title: "Benchmark & Demo Center",
    desc: "Run Config (A)/(B)/(C), ablations & 5 live end-to-end demos.",
  },
];

export function DashboardView({
  health,
  onNavigate,
  onRefreshHealth,
}: DashboardViewProps) {
  const [metrics, setMetrics] = useState<MetricsResponse | null>(null);
  const [jobs, setJobs] = useState<JobStatusResponse[]>([]);
  const [operators, setOperators] = useState<OperatorDescriptor[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const loadDashboard = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [metricsRes, jobsRes, opsRes] = await Promise.all([
        mathmindApi.getMetrics(),
        mathmindApi.listJobs(10),
        mathmindApi.listOperators(),
      ]);
      setMetrics(metricsRes);
      setJobs(jobsRes);
      setOperators(opsRes.operators);
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Failed to load system telemetry."
      );
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadDashboard();
  }, [loadDashboard]);

  const handleRefreshAll = () => {
    onRefreshHealth();
    void loadDashboard();
  };

  return (
    <div className="stack">
      <header className="view-header">
        <div>
          <h2 className="view-title">System Dashboard</h2>
          <p className="view-desc">
            Live environment diagnostics, epistemic tier counts, active worker
            jobs, and operator learning telemetry.
          </p>
        </div>
        <button
          type="button"
          className="btn btn-primary"
          onClick={handleRefreshAll}
        >
          Refresh Telemetry
        </button>
      </header>

      {loading && (
        <StateNotice
          kind="loading"
          message="Loading system metrics, jobs, and operator catalog..."
        />
      )}

      {error && (
        <StateNotice
          kind="error"
          message={error}
          onRetry={() => void loadDashboard()}
        />
      )}

      <section aria-label="Environment Diagnostics" className="grid-4">
        <div className="stat-tile">
          <div className="stat-label">Database</div>
          <div className="stat-value">
            {health ? (health.db_ok ? "OK" : "ERROR") : "—"}
          </div>
        </div>
        <div className="stat-tile">
          <div className="stat-label">Lean 4 Kernel</div>
          <div className="stat-value">
            {health
              ? health.lean_available
                ? health.lean_version ?? "4.x"
                : "Unavailable"
              : "—"}
          </div>
        </div>
        <div className="stat-tile">
          <div className="stat-label">Mathlib</div>
          <div className="stat-value">
            {health ? (health.mathlib_available ? "Cached" : "Core Only") : "—"}
          </div>
        </div>
        <div className="stat-tile">
          <div className="stat-label">Operator Executions</div>
          <div className="stat-value">
            {metrics ? metrics.total_operator_executions : "—"}
          </div>
        </div>
      </section>

      {metrics && (
        <section className="card">
          <h3 className="card-title">Knowledge Counts by Epistemic Tier</h3>
          <div className="grid-4">
            {KNOWLEDGE_TIERS.map((tier) => (
              <div key={tier} className="stat-tile">
                <KnowledgeTierBadge tier={tier} />
                <div className="stat-value" style={{ marginTop: "0.45rem" }}>
                  {metrics.knowledge_counts_by_tier[tier] ?? 0}
                </div>
              </div>
            ))}
          </div>
        </section>
      )}

      <div className="grid-2">
        <section className="card">
          <h3 className="card-title">Recent Background Jobs</h3>
          {jobs.length === 0 ? (
            <StateNotice
              kind="empty"
              message="No background jobs recorded yet."
            />
          ) : (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th>Job ID</th>
                    <th>Kind</th>
                    <th>Status</th>
                    <th>Progress</th>
                  </tr>
                </thead>
                <tbody>
                  {jobs.map((job) => (
                    <tr key={job.job_id}>
                      <td className="mono">{job.job_id}</td>
                      <td className="mono">{job.kind}</td>
                      <td className="mono">{job.status}</td>
                      <td className="mono">
                        {Math.round(job.progress * 100)}%
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>

        <section className="card">
          <h3 className="card-title">
            Registered Reasoning Operators ({operators.length})
          </h3>
          {operators.length === 0 ? (
            <StateNotice
              kind="empty"
              message="Operator catalog is unavailable or empty."
            />
          ) : (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th>Operator</th>
                    <th>Description</th>
                  </tr>
                </thead>
                <tbody>
                  {operators.map((op) => (
                    <tr key={op.name}>
                      <td className="mono">{op.name}</td>
                      <td>{op.description}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
      </div>

      {metrics && metrics.learning_stats.length > 0 && (
        <section className="card">
          <h3 className="card-title">Operator Execution Telemetry</h3>
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Operator</th>
                  <th>Problem Class</th>
                  <th>Trials</th>
                  <th>Success Rate</th>
                  <th>Verified Yields</th>
                  <th>Avg Duration</th>
                  <th>UCB Score</th>
                </tr>
              </thead>
              <tbody>
                {metrics.learning_stats.map((st, idx) => (
                  <tr key={`${st.operator_name}-${st.problem_class}-${idx}`}>
                    <td className="mono">{st.operator_name}</td>
                    <td className="mono">{st.problem_class}</td>
                    <td className="mono">{st.trials}</td>
                    <td className="mono">
                      {(st.success_rate * 100).toFixed(1)}%
                    </td>
                    <td className="mono">{st.verified_yields}</td>
                    <td className="mono">{st.avg_duration_ms.toFixed(1)} ms</td>
                    <td className="mono">{st.ucb_preview_score.toFixed(3)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>
      )}

      <section className="card">
        <h3 className="card-title">Quick Navigation</h3>
        <div className="grid-3">
          {QUICK_NAV.map((item) => (
            <button
              key={item.view}
              type="button"
              className="stat-tile"
              style={{ textAlign: "left", cursor: "pointer" }}
              onClick={() => onNavigate(item.view)}
            >
              <div style={{ fontWeight: 700, color: "#e0e7ff" }}>
                {item.title}
              </div>
              <div
                style={{
                  marginTop: "0.3rem",
                  fontSize: "0.82rem",
                  color: "var(--text-secondary)",
                }}
              >
                {item.desc}
              </div>
            </button>
          ))}
        </div>
      </section>
    </div>
  );
}
