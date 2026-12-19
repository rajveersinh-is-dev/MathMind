import { useCallback, useEffect, useState, type FormEvent } from "react";
import { mathmindApi } from "../api/client";
import { StateNotice } from "../components/StateNotice";
import { StatusBadge } from "../components/StatusBadge";
import { ExperimentChartSvg, type DataPoint } from "../components/SvgCharts";
import type {
  ExperimentInput,
  ExperimentRecordDTO,
  ExperimentType,
} from "../types/mathmind";

function extractPlotPoints(summary: Record<string, unknown>): DataPoint[] {
  const candidates = [summary.points, summary.samples, summary.series, summary.sweep];
  for (const list of candidates) {
    if (!Array.isArray(list)) continue;
    const pts: DataPoint[] = [];
    for (let i = 0; i < list.length; i++) {
      const item = list[i];
      if (item && typeof item === "object") {
        const rec = item as Record<string, unknown>;
        const xVal = rec.x ?? rec.n ?? rec.input ?? i;
        const yVal = rec.y ?? rec.value ?? rec.result ?? rec.cost;
        if (typeof xVal === "number" && typeof yVal === "number") {
          pts.push({ x: xVal, y: yVal });
        }
      } else if (typeof item === "number") {
        pts.push({ x: i + 1, y: item });
      }
    }
    if (pts.length > 0) return pts;
  }
  return [];
}

export function ExperimentLaboratoryView() {
  const [experimentType, setExperimentType] =
    useState<ExperimentType>("symbolic_sweep");
  const [expression, setExpression] = useState("n*(n + 1)/2");
  const [parametersJson, setParametersJson] = useState(
    '{"n": [1, 2, 3, 4, 5, 10, 20]}'
  );
  const [predicate, setPredicate] = useState("");
  const [trials, setTrials] = useState(100);
  const [seed, setSeed] = useState(20261215);

  const [running, setRunning] = useState(false);
  const [loadingHistory, setLoadingHistory] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [activeRecord, setActiveRecord] = useState<ExperimentRecordDTO | null>(
    null
  );
  const [history, setHistory] = useState<ExperimentRecordDTO[]>([]);

  const loadHistory = useCallback(async () => {
    setLoadingHistory(true);
    try {
      const items = await mathmindApi.listExperiments(25);
      setHistory(items);
      setActiveRecord((prev) => prev ?? items[0] ?? null);
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : "Failed to load persisted experiment history."
      );
    } finally {
      setLoadingHistory(false);
    }
  }, []);

  useEffect(() => {
    void loadHistory();
  }, [loadHistory]);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setRunning(true);
    setError(null);

    try {
      const parameters = JSON.parse(parametersJson || "{}") as Record<
        string,
        unknown[] | Record<string, unknown>
      >;
      const payload: ExperimentInput & { seed?: number | null } = {
        experiment_type: experimentType,
        expression: expression.trim(),
        parameters,
        predicate: predicate.trim() || null,
        trials,
        seed,
      };
      const record = await mathmindApi.runExperiment(payload);
      setActiveRecord(record);
      setHistory((prev) => [record, ...prev.filter((r) => r.id !== record.id)]);
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Failed to run experiment."
      );
    } finally {
      setRunning(false);
    }
  };

  const points = activeRecord ? extractPlotPoints(activeRecord.summary) : [];

  return (
    <div className="stack">
      <header className="view-header">
        <div>
          <h2 className="view-title">Experiment Laboratory</h2>
          <p className="view-desc">
            Module H: Run seeded symbolic sweeps, numerical evaluations, Monte
            Carlo trials, bounded exhaustive checks, and asymptotic scaling
            regressions (never auto-promoted to VERIFIED).
          </p>
        </div>
      </header>

      <form className="card stack" onSubmit={handleSubmit}>
        <div className="grid-3">
          <div className="field">
            <label className="field-label" htmlFor="exp-type">
              Experiment Type
            </label>
            <select
              id="exp-type"
              className="select"
              value={experimentType}
              onChange={(e) =>
                setExperimentType(e.target.value as ExperimentType)
              }
            >
              <option value="symbolic_sweep">symbolic_sweep</option>
              <option value="numerical_eval">numerical_eval</option>
              <option value="monte_carlo">monte_carlo</option>
              <option value="bounded_exhaustive">bounded_exhaustive</option>
              <option value="asymptotic_scaling">asymptotic_scaling</option>
            </select>
          </div>

          <div className="field">
            <label className="field-label" htmlFor="exp-trials">
              Trials
            </label>
            <input
              id="exp-trials"
              type="number"
              min={1}
              max={50000}
              className="input mono"
              value={trials}
              onChange={(e) => setTrials(Number(e.target.value))}
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="exp-seed">
              Deterministic Seed
            </label>
            <input
              id="exp-seed"
              type="number"
              className="input mono"
              value={seed}
              onChange={(e) => setSeed(Number(e.target.value))}
            />
          </div>
        </div>

        <div className="grid-2">
          <div className="field">
            <label className="field-label" htmlFor="exp-expr">
              Mathematical Expression
            </label>
            <input
              id="exp-expr"
              className="input mono"
              value={expression}
              onChange={(e) => setExpression(e.target.value)}
              required
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="exp-pred">
              Sandboxed Predicate (optional Python expr)
            </label>
            <input
              id="exp-pred"
              className="input mono"
              value={predicate}
              onChange={(e) => setPredicate(e.target.value)}
              placeholder="val > 0"
            />
          </div>
        </div>

        <div className="field">
          <label className="field-label" htmlFor="exp-params">
            Parameters JSON
          </label>
          <textarea
            id="exp-params"
            rows={2}
            className="textarea mono"
            value={parametersJson}
            onChange={(e) => setParametersJson(e.target.value)}
          />
        </div>

        <div className="row">
          <button type="submit" className="btn btn-primary" disabled={running}>
            {running ? "Running Experiment..." : "Run Experiment"}
          </button>
        </div>
      </form>

      {error && <StateNotice kind="error" message={error} />}

      {activeRecord && (
        <section className="card stack">
          <div className="card-title">
            <span>
              Experiment Record <code className="mono">{activeRecord.id}</code>
            </span>
            <StatusBadge status={activeRecord.verification_status} />
          </div>

          <div className="row" style={{ fontSize: "0.85rem", color: "var(--text-secondary)" }}>
            <span>
              Type: <code className="mono">{activeRecord.experiment_type}</code>
            </span>
            <span>
              Seed: <code className="mono">{activeRecord.seed ?? "none"}</code>
            </span>
            <span>
              Expression: <code className="mono">{activeRecord.expression}</code>
            </span>
          </div>

          {points.length > 0 && <ExperimentChartSvg points={points} />}

          <pre className="code-block">
            {JSON.stringify(activeRecord.summary, null, 2)}
          </pre>
        </section>
      )}

      <section className="card stack">
        <div className="card-title">
          <span>Persisted Experiment History</span>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void loadHistory()}
          >
            Reload
          </button>
        </div>

        {loadingHistory && (
          <StateNotice kind="loading" message="Loading experiment history..." />
        )}

        {!loadingHistory && history.length === 0 && (
          <StateNotice
            kind="empty"
            message="No persisted experiments yet. Run an experiment above."
          />
        )}

        {history.length > 0 && (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>ID</th>
                  <th>Type</th>
                  <th>Expression</th>
                  <th>Seed</th>
                  <th>Status</th>
                  <th>Inspect</th>
                </tr>
              </thead>
              <tbody>
                {history.map((rec) => (
                  <tr key={rec.id}>
                    <td className="mono">{rec.id}</td>
                    <td className="mono">{rec.experiment_type}</td>
                    <td className="mono">{rec.expression}</td>
                    <td className="mono">{rec.seed ?? "—"}</td>
                    <td>
                      <StatusBadge status={rec.verification_status} />
                    </td>
                    <td>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => setActiveRecord(rec)}
                      >
                        Inspect
                      </button>
                    </td>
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
