import { useCallback, useEffect, useState } from "react";
import { mathmindApi } from "../api/client";
import { StateNotice } from "../components/StateNotice";
import { StatusBadge } from "../components/StatusBadge";
import {
  BenchmarkComparisonSvg,
  type BenchmarkBarSeries,
} from "../components/SvgCharts";
import type {
  BenchmarkConfigId,
  BenchmarkDatasetSummary,
  BenchmarkReportDTO,
  DemoDescriptor,
  DemoRunResultDTO,
} from "../types/mathmind";

function extractBenchmarkSeries(
  report: BenchmarkReportDTO | null
): BenchmarkBarSeries[] {
  if (!report) return [];
  const metrics = report.summary_metrics as Record<string, unknown>;
  const out: BenchmarkBarSeries[] = [];
  for (const cfg of report.configurations) {
    const entry = metrics[cfg];
    if (entry && typeof entry === "object") {
      const rec = entry as Record<string, unknown>;
      const acc = Number(rec.accuracy ?? rec.solve_rate ?? 0);
      const ver = Number(
        rec.verified_rate ?? rec.verification_yield ?? rec.lean_verified_rate ?? 0
      );
      out.push({
        config: cfg,
        accuracy: Number.isFinite(acc) ? acc : 0,
        verifiedRate: Number.isFinite(ver) ? ver : 0,
      });
    }
  }
  return out;
}

export function BenchmarkCenterView() {
  const [datasets, setDatasets] = useState<BenchmarkDatasetSummary[]>([]);
  const [demos, setDemos] = useState<DemoDescriptor[]>([]);
  const [reports, setReports] = useState<BenchmarkReportDTO[]>([]);
  const [activeReport, setActiveReport] = useState<BenchmarkReportDTO | null>(
    null
  );
  const [demoResult, setDemoResult] = useState<DemoRunResultDTO | null>(null);

  const [selectedDatasets, setSelectedDatasets] = useState<string[]>([
    "public_core",
  ]);
  const [selectedConfigs, setSelectedConfigs] = useState<BenchmarkConfigId[]>([
    "A",
    "B",
    "C",
  ]);
  const [includeAblations, setIncludeAblations] = useState(true);
  const [seed, setSeed] = useState(20261215);

  const [loadingInit, setLoadingInit] = useState(true);
  const [runningBench, setRunningBench] = useState(false);
  const [runningDemoId, setRunningDemoId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const loadCenter = useCallback(async () => {
    setLoadingInit(true);
    setError(null);
    try {
      const [dsRes, demoRes, repRes] = await Promise.allSettled([
        mathmindApi.listBenchmarkDatasets(),
        mathmindApi.listDemos(),
        mathmindApi.listBenchmarkResults(),
      ]);

      if (dsRes.status === "fulfilled") {
        setDatasets(dsRes.value);
        if (dsRes.value.length > 0) {
          setSelectedDatasets([dsRes.value[0].dataset_id]);
        }
      }
      if (demoRes.status === "fulfilled") {
        setDemos(demoRes.value);
      }
      if (repRes.status === "fulfilled") {
        setReports(repRes.value);
        setActiveReport(repRes.value[0] ?? null);
      }

      if (
        dsRes.status === "rejected" &&
        demoRes.status === "rejected" &&
        repRes.status === "rejected"
      ) {
        const msg =
          dsRes.reason instanceof Error
            ? dsRes.reason.message
            : "Failed to load benchmark and demo registries.";
        setError(msg);
      }
    } finally {
      setLoadingInit(false);
    }
  }, []);

  useEffect(() => {
    void loadCenter();
  }, [loadCenter]);

  const toggleDataset = (id: string) => {
    setSelectedDatasets((prev) =>
      prev.includes(id) ? prev.filter((d) => d !== id) : [...prev, id]
    );
  };

  const toggleConfig = (cfg: BenchmarkConfigId) => {
    setSelectedConfigs((prev) =>
      prev.includes(cfg) ? prev.filter((c) => c !== cfg) : [...prev, cfg]
    );
  };

  const handleRunBenchmarks = async () => {
    setRunningBench(true);
    setError(null);
    try {
      const report = await mathmindApi.runBenchmarks({
        dataset_ids:
          selectedDatasets.length > 0 ? selectedDatasets : ["public_core"],
        configurations:
          selectedConfigs.length > 0 ? selectedConfigs : ["A", "B", "C"],
        include_ablations: includeAblations,
        seed,
      });
      setActiveReport(report);
      setReports((prev) => [
        report,
        ...prev.filter((r) => r.report_id !== report.report_id),
      ]);
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Failed to run benchmark suite."
      );
    } finally {
      setRunningBench(false);
    }
  };

  const handleRunDemo = async (demoId: string) => {
    setRunningDemoId(demoId);
    setError(null);
    try {
      const res = await mathmindApi.runDemo(demoId);
      setDemoResult(res);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to run demo.");
    } finally {
      setRunningDemoId(null);
    }
  };

  const barSeries = extractBenchmarkSeries(activeReport);

  return (
    <div className="stack">
      <header className="view-header">
        <div>
          <h2 className="view-title">Benchmark &amp; Live Demo Center</h2>
          <p className="view-desc">
            Reproducible non-leaking evaluation comparing (A) Baseline, (B)
            Retrieval-Augmented, and (C) MathMind-Augmented agents with
            ablations, failure taxonomy, and 5 live end-to-end demos.
          </p>
        </div>
        <button
          type="button"
          className="btn"
          onClick={() => void loadCenter()}
        >
          Refresh Registries
        </button>
      </header>

      {loadingInit && (
        <StateNotice
          kind="loading"
          message="Loading benchmark datasets, reports, and live demos..."
        />
      )}

      {error && <StateNotice kind="error" message={error} />}

      <div className="grid-2">
        <section className="card stack">
          <h3 className="card-title">Run Benchmark Evaluation</h3>
          {datasets.length === 0 ? (
            <StateNotice
              kind="empty"
              message="No benchmark datasets registered or backend unavailable."
            />
          ) : (
            <div className="stack">
              <div className="field">
                <span className="field-label">Datasets</span>
                <div className="row">
                  {datasets.map((ds) => (
                    <label
                      key={ds.dataset_id}
                      className="row"
                      style={{ fontSize: "0.84rem", cursor: "pointer" }}
                    >
                      <input
                        type="checkbox"
                        checked={selectedDatasets.includes(ds.dataset_id)}
                        onChange={() => toggleDataset(ds.dataset_id)}
                      />
                      <span>
                        {ds.name} ({ds.task_count} tasks)
                      </span>
                    </label>
                  ))}
                </div>
              </div>

              <div className="field">
                <span className="field-label">Agent Configurations</span>
                <div className="row">
                  {(["A", "B", "C"] as BenchmarkConfigId[]).map((cfg) => (
                    <label
                      key={cfg}
                      className="row"
                      style={{ fontSize: "0.84rem", cursor: "pointer" }}
                    >
                      <input
                        type="checkbox"
                        checked={selectedConfigs.includes(cfg)}
                        onChange={() => toggleConfig(cfg)}
                      />
                      <span>Config {cfg}</span>
                    </label>
                  ))}
                </div>
              </div>

              <div className="row" style={{ justifyContent: "space-between" }}>
                <label className="row" style={{ fontSize: "0.84rem" }}>
                  <input
                    type="checkbox"
                    checked={includeAblations}
                    onChange={(e) => setIncludeAblations(e.target.checked)}
                  />
                  <span>Include Module B/C/D/F/G Ablations</span>
                </label>
                <div className="row">
                  <label className="field-label" htmlFor="bm-seed">
                    Seed
                  </label>
                  <input
                    id="bm-seed"
                    type="number"
                    className="input mono"
                    style={{ width: "120px" }}
                    value={seed}
                    onChange={(e) => setSeed(Number(e.target.value))}
                  />
                </div>
              </div>

              <button
                type="button"
                className="btn btn-primary"
                disabled={runningBench}
                onClick={() => void handleRunBenchmarks()}
              >
                {runningBench
                  ? "Running Benchmark Suite..."
                  : "Run Benchmarks (A vs B vs C)"}
              </button>
            </div>
          )}
        </section>

        <section className="card stack">
          <h3 className="card-title">Live Interactive Demos ({demos.length})</h3>
          {demos.length === 0 ? (
            <StateNotice
              kind="empty"
              message="No live demos registered or backend unavailable."
            />
          ) : (
            <div className="stack">
              {demos.map((demo) => (
                <div
                  key={demo.demo_id}
                  style={{
                    border: "1px solid var(--border-subtle)",
                    borderRadius: "8px",
                    padding: "0.65rem",
                    background: "var(--bg-input)",
                  }}
                >
                  <div className="row" style={{ justifyContent: "space-between" }}>
                    <strong>{demo.title}</strong>
                    <button
                      type="button"
                      className="btn btn-sm btn-primary"
                      disabled={runningDemoId === demo.demo_id}
                      onClick={() => void handleRunDemo(demo.demo_id)}
                    >
                      {runningDemoId === demo.demo_id ? "Running..." : "Run Demo"}
                    </button>
                  </div>
                  <p
                    style={{
                      margin: "0.3rem 0",
                      fontSize: "0.82rem",
                      color: "var(--text-secondary)",
                    }}
                  >
                    {demo.description}
                  </p>
                  <div className="mono" style={{ fontSize: "0.75rem", color: "#93c5fd" }}>
                    {demo.operators_used.join(" · ")}
                  </div>
                </div>
              ))}
            </div>
          )}
        </section>
      </div>

      {demoResult && (
        <section className="card stack">
          <div className="card-title">
            <span>Demo Result: {demoResult.title}</span>
            <StatusBadge status={demoResult.verification_status} />
          </div>
          <p style={{ margin: 0 }}>{demoResult.summary}</p>
          <div className="mono" style={{ fontSize: "0.8rem" }}>
            success={String(demoResult.success)} · duration=
            {demoResult.duration_ms.toFixed(1)} ms
          </div>
          <pre className="code-block">
            {JSON.stringify(demoResult.outputs, null, 2)}
          </pre>
        </section>
      )}

      {activeReport && (
        <section className="card stack">
          <div className="card-title">
            <span>
              Benchmark Report{" "}
              <code className="mono">{activeReport.report_id}</code>
            </span>
            <span className="mono" style={{ fontSize: "0.8rem" }}>
              seed={activeReport.seed} · datasets=
              {activeReport.datasets.join(", ")}
            </span>
          </div>

          {barSeries.length > 0 && <BenchmarkComparisonSvg series={barSeries} />}

          <div className="grid-2">
            <div>
              <h4 style={{ margin: "0 0 0.4rem" }}>Summary Metrics</h4>
              <pre className="code-block">
                {JSON.stringify(activeReport.summary_metrics, null, 2)}
              </pre>
            </div>
            <div>
              <h4 style={{ margin: "0 0 0.4rem" }}>
                Ablations &amp; Failure Taxonomy
              </h4>
              <pre className="code-block">
                {JSON.stringify(
                  {
                    ablation_metrics: activeReport.ablation_metrics,
                    failure_analysis: activeReport.failure_analysis,
                  },
                  null,
                  2
                )}
              </pre>
            </div>
          </div>
        </section>
      )}

      {reports.length > 1 && (
        <section className="card stack">
          <h3 className="card-title">Saved Benchmark Reports</h3>
          <div className="row">
            {reports.map((rep) => (
              <button
                key={rep.report_id}
                type="button"
                className="btn btn-sm"
                onClick={() => setActiveReport(rep)}
              >
                {rep.report_id} ({rep.datasets.join("+")})
              </button>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
