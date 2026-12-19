import { useState, type FormEvent } from "react";
import { mathmindApi } from "../api/client";
import { OperatorOutputPanel } from "../components/OperatorOutputPanel";
import { StateNotice } from "../components/StateNotice";
import {
  isJobSubmittedResponse,
  type DiscoverInvariantsInput,
  type InvariantSystemType,
  type LeanPrefillPayload,
  type OperatorOutput,
} from "../types/mathmind";

interface InvariantExplorerViewProps {
  onSendToVerification: (payload: LeanPrefillPayload) => void;
}

export function InvariantExplorerView({
  onSendToVerification,
}: InvariantExplorerViewProps) {
  const [systemType, setSystemType] =
    useState<InvariantSystemType>("transition");
  const [transitionsJson, setTransitionsJson] = useState(
    '{"x": "x + 2", "y": "y - 2"}'
  );
  const [initialStateJson, setInitialStateJson] = useState(
    '{"x": 3, "y": 5}'
  );
  const [matrixJson, setMatrixJson] = useState("[[2, 1], [0, 3]]");
  const [edgesJson, setEdgesJson] = useState("[[0, 1], [1, 2], [2, 0]]");
  const [expression, setExpression] = useState("");
  const [maxDegree, setMaxDegree] = useState(2);
  const [modulus, setModulus] = useState<string>("");

  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [output, setOutput] = useState<OperatorOutput | null>(null);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);

    try {
      const transitions = JSON.parse(transitionsJson || "{}") as Record<
        string,
        string
      >;
      const initial_state = JSON.parse(initialStateJson || "{}") as Record<
        string,
        unknown
      >;
      const matrix =
        systemType === "matrix"
          ? (JSON.parse(matrixJson) as Array<Array<number | string>>)
          : null;
      const edges =
        systemType === "graph"
          ? (JSON.parse(edgesJson) as Array<[number, number]>)
          : null;

      const input: DiscoverInvariantsInput = {
        system_type: systemType,
        transitions,
        initial_state,
        matrix,
        edges,
        expression: expression.trim() || null,
        max_degree: maxDegree,
        modulus: modulus.trim() ? Number(modulus) : null,
      };

      const res = await mathmindApi.invokeOperator("discover_invariants", {
        input,
        async_mode: false,
      });

      if (!isJobSubmittedResponse(res)) {
        setOutput(res);
      }
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : "Failed to discover invariants."
      );
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="stack">
      <header className="view-header">
        <div>
          <h2 className="view-title">Invariant Explorer</h2>
          <p className="view-desc">
            Module C: Discover linear, polynomial, modular, spectral, and graph
            invariants with holding conditions and one-click Lean 4 verification.
          </p>
        </div>
      </header>

      <form className="card stack" onSubmit={handleSubmit}>
        <div className="grid-3">
          <div className="field">
            <label className="field-label" htmlFor="inv-system-type">
              System Type
            </label>
            <select
              id="inv-system-type"
              className="select"
              value={systemType}
              onChange={(e) =>
                setSystemType(e.target.value as InvariantSystemType)
              }
            >
              <option value="transition">transition</option>
              <option value="recurrence">recurrence</option>
              <option value="matrix">matrix</option>
              <option value="graph">graph</option>
              <option value="algebraic">algebraic</option>
            </select>
          </div>

          <div className="field">
            <label className="field-label" htmlFor="inv-max-deg">
              Max Polynomial Degree
            </label>
            <input
              id="inv-max-deg"
              type="number"
              min={1}
              max={4}
              className="input mono"
              value={maxDegree}
              onChange={(e) => setMaxDegree(Number(e.target.value))}
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="inv-modulus">
              Modulus (optional, 2..10007)
            </label>
            <input
              id="inv-modulus"
              type="number"
              min={2}
              max={10007}
              className="input mono"
              value={modulus}
              onChange={(e) => setModulus(e.target.value)}
              placeholder="e.g. 2"
            />
          </div>
        </div>

        {(systemType === "transition" || systemType === "recurrence") && (
          <div className="grid-2">
            <div className="field">
              <label className="field-label" htmlFor="inv-transitions">
                Transitions JSON
              </label>
              <textarea
                id="inv-transitions"
                rows={3}
                className="textarea mono"
                value={transitionsJson}
                onChange={(e) => setTransitionsJson(e.target.value)}
              />
            </div>
            <div className="field">
              <label className="field-label" htmlFor="inv-initial">
                Initial State JSON
              </label>
              <textarea
                id="inv-initial"
                rows={3}
                className="textarea mono"
                value={initialStateJson}
                onChange={(e) => setInitialStateJson(e.target.value)}
              />
            </div>
          </div>
        )}

        {systemType === "matrix" && (
          <div className="field">
            <label className="field-label" htmlFor="inv-matrix">
              Matrix JSON
            </label>
            <textarea
              id="inv-matrix"
              rows={3}
              className="textarea mono"
              value={matrixJson}
              onChange={(e) => setMatrixJson(e.target.value)}
            />
          </div>
        )}

        {systemType === "graph" && (
          <div className="field">
            <label className="field-label" htmlFor="inv-edges">
              Graph Edge List JSON
            </label>
            <textarea
              id="inv-edges"
              rows={3}
              className="textarea mono"
              value={edgesJson}
              onChange={(e) => setEdgesJson(e.target.value)}
            />
          </div>
        )}

        {systemType === "algebraic" && (
          <div className="field">
            <label className="field-label" htmlFor="inv-expr">
              Algebraic Expression
            </label>
            <input
              id="inv-expr"
              className="input mono"
              value={expression}
              onChange={(e) => setExpression(e.target.value)}
              placeholder="x**2 + y**2"
            />
          </div>
        )}

        <div className="row">
          <button type="submit" className="btn btn-primary" disabled={loading}>
            {loading ? "Discovering Invariants..." : "Discover Invariants"}
          </button>
        </div>
      </form>

      {loading && (
        <StateNotice
          kind="loading"
          message="Executing discover_invariants operator..."
        />
      )}

      {error && <StateNotice kind="error" message={error} />}

      {!loading && !output && !error && (
        <StateNotice
          kind="empty"
          message="Configure a transition system, recurrence, matrix, or graph and run discover_invariants."
        />
      )}

      {output && (
        <OperatorOutputPanel
          output={output}
          onSendToVerification={onSendToVerification}
        />
      )}
    </div>
  );
}
