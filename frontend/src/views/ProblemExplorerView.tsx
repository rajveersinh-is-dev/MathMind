import { useState, type FormEvent } from "react";
import { mathmindApi } from "../api/client";
import { OperatorOutputPanel } from "../components/OperatorOutputPanel";
import { StateNotice } from "../components/StateNotice";
import {
  RepresentationGraphSvg,
  type RepresentationGraphEdge,
} from "../components/SvgCharts";
import {
  isJobSubmittedResponse,
  type AnalyzeStructureDomain,
  type AnalyzeStructureInput,
  type OperatorOutput,
  type SearchRepresentationsInput,
} from "../types/mathmind";

const DOMAINS: AnalyzeStructureDomain[] = [
  "auto",
  "expression",
  "equation",
  "sequence",
  "recurrence",
  "matrix",
  "graph",
  "set_relation",
  "combinatorics",
];

export function ProblemExplorerView() {
  const [expression, setExpression] = useState("(x + 1)**3 - (x**3 + 1)");
  const [domain, setDomain] = useState<AnalyzeStructureDomain>("auto");
  const [compareWith, setCompareWith] = useState("3*x*(x + 1)");
  const [payloadJson, setPayloadJson] = useState("{}");
  const [targetForms, setTargetForms] = useState("factored, expanded, horner");
  const [maxDepth, setMaxDepth] = useState(2);

  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [structureOut, setStructureOut] = useState<OperatorOutput | null>(null);
  const [reprOut, setReprOut] = useState<OperatorOutput | null>(null);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);

    let parsedPayload: Record<string, unknown> = {};
    try {
      const p = JSON.parse(payloadJson || "{}");
      if (p && typeof p === "object" && !Array.isArray(p)) {
        parsedPayload = p as Record<string, unknown>;
      } else {
        throw new Error("Payload must be a JSON object.");
      }
    } catch (err) {
      setLoading(false);
      setError(err instanceof Error ? err.message : "Invalid JSON payload.");
      return;
    }

    try {
      const analyzeInput: AnalyzeStructureInput = {
        expression: expression.trim() || null,
        domain,
        payload: parsedPayload,
        compare_with: compareWith.trim() || null,
      };
      const searchInput: SearchRepresentationsInput = {
        expression: expression.trim() || null,
        domain,
        payload: parsedPayload,
        target_forms: targetForms
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean),
        max_depth: maxDepth,
      };

      const [structRes, reprRes] = await Promise.all([
        mathmindApi.invokeOperator("analyze_structure", {
          input: analyzeInput,
          async_mode: false,
        }),
        mathmindApi.invokeOperator("search_representations", {
          input: searchInput,
          async_mode: false,
        }),
      ]);

      if (!isJobSubmittedResponse(structRes)) {
        setStructureOut(structRes);
      }
      if (!isJobSubmittedResponse(reprRes)) {
        setReprOut(reprRes);
      }
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : "Failed to execute structure and representation analysis."
      );
    } finally {
      setLoading(false);
    }
  };

  const structMeta = (structureOut?.candidates[0]?.metadata ?? {}) as Record<
    string,
    unknown
  >;
  const graphEdgesRaw = (reprOut?.evidence.find((ev) =>
    Array.isArray(ev.data?.edges)
  )?.data?.edges ?? []) as Array<Record<string, unknown>>;

  const graphEdges: RepresentationGraphEdge[] = graphEdgesRaw.map((e) => ({
    source: String(e.source ?? "root"),
    target: String(e.target ?? ""),
    relation: String(e.relation ?? e.relation_type ?? "EQUIVALENT"),
  }));

  return (
    <div className="stack">
      <header className="view-header">
        <div>
          <h2 className="view-title">Problem &amp; Representation Explorer</h2>
          <p className="view-desc">
            Modules A &amp; B: Parse expressions, equations, matrices, graphs, or
            sequences into canonical AST fingerprints, symmetries, and an
            interactive representation graph.
          </p>
        </div>
      </header>

      <form className="card stack" onSubmit={handleSubmit}>
        <div className="grid-2">
          <div className="field">
            <label className="field-label" htmlFor="pe-expression">
              Expression / Equation / Sequence
            </label>
            <input
              id="pe-expression"
              className="input mono"
              value={expression}
              onChange={(e) => setExpression(e.target.value)}
              placeholder="(x + 1)**2 - x**2"
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="pe-domain">
              Domain
            </label>
            <select
              id="pe-domain"
              className="select"
              value={domain}
              onChange={(e) =>
                setDomain(e.target.value as AnalyzeStructureDomain)
              }
            >
              {DOMAINS.map((d) => (
                <option key={d} value={d}>
                  {d}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div className="grid-3">
          <div className="field">
            <label className="field-label" htmlFor="pe-compare">
              Compare Equivalence With (optional)
            </label>
            <input
              id="pe-compare"
              className="input mono"
              value={compareWith}
              onChange={(e) => setCompareWith(e.target.value)}
              placeholder="3*x**2 + 3*x"
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="pe-targets">
              Target Forms (comma-separated)
            </label>
            <input
              id="pe-targets"
              className="input mono"
              value={targetForms}
              onChange={(e) => setTargetForms(e.target.value)}
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="pe-depth">
              Representation Max Depth
            </label>
            <input
              id="pe-depth"
              type="number"
              min={1}
              max={6}
              className="input mono"
              value={maxDepth}
              onChange={(e) => setMaxDepth(Number(e.target.value))}
            />
          </div>
        </div>

        <div className="field">
          <label className="field-label" htmlFor="pe-payload">
            Structured Payload JSON (optional: matrix, edges, sequence)
          </label>
          <textarea
            id="pe-payload"
            rows={2}
            className="textarea mono"
            value={payloadJson}
            onChange={(e) => setPayloadJson(e.target.value)}
          />
        </div>

        <div className="row">
          <button type="submit" className="btn btn-primary" disabled={loading}>
            {loading
              ? "Analyzing Structure & Representations..."
              : "Analyze Structure & Search Representations"}
          </button>
        </div>
      </form>

      {loading && (
        <StateNotice
          kind="loading"
          message="Running analyze_structure and search_representations..."
        />
      )}

      {error && <StateNotice kind="error" message={error} />}

      {!loading && !structureOut && !reprOut && !error && (
        <StateNotice
          kind="empty"
          message="Submit an expression, matrix, graph, or sequence to inspect its AST fingerprint, symmetries, and alternative representations."
        />
      )}

      {structureOut && (
        <section className="card stack">
          <h3 className="card-title">Structural Analysis Summary</h3>
          <div className="grid-3">
            <div className="stat-tile">
              <div className="stat-label">Structural Fingerprint</div>
              <div className="mono" style={{ fontSize: "0.78rem", wordBreak: "break-all" }}>
                {String(
                  structMeta.structural_fingerprint ??
                    structureOut.candidates[0]?.canonical_form ??
                    "n/a"
                )}
              </div>
            </div>
            <div className="stat-tile">
              <div className="stat-label">Symmetries</div>
              <div className="mono" style={{ fontSize: "0.82rem" }}>
                {JSON.stringify(structMeta.symmetries ?? [])}
              </div>
            </div>
            <div className="stat-tile">
              <div className="stat-label">Operation Histogram</div>
              <div className="mono" style={{ fontSize: "0.8rem" }}>
                {JSON.stringify(structMeta.operation_histogram ?? {})}
              </div>
            </div>
          </div>
          <OperatorOutputPanel output={structureOut} />
        </section>
      )}

      {reprOut && (
        <section className="card stack">
          <h3 className="card-title">Interactive Representation Graph</h3>
          <RepresentationGraphSvg
            rootLabel={expression || "structured_payload"}
            candidates={reprOut.candidates}
            rawEdges={graphEdges}
          />
          <OperatorOutputPanel output={reprOut} />
        </section>
      )}
    </div>
  );
}
