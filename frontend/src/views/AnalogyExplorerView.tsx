import { useState, type FormEvent } from "react";
import { mathmindApi } from "../api/client";
import { OperatorOutputPanel } from "../components/OperatorOutputPanel";
import { StateNotice } from "../components/StateNotice";
import {
  isJobSubmittedResponse,
  type OperatorOutput,
  type TransferAnalogyInput,
} from "../types/mathmind";

type AnalogyDomainKind = "group" | "matrix" | "graph" | "recurrence" | "poset";

const DOMAIN_PRESETS: Record<AnalogyDomainKind, Record<string, unknown>> = {
  group: {
    domain: "group",
    elements: [0, 1, 2],
    operation: "(a + b) % 3",
    cayley_table: [
      [0, 1, 2],
      [1, 2, 0],
      [2, 0, 1],
    ],
  },
  matrix: {
    domain: "matrix",
    matrices: [
      [
        [1, 0, 0],
        [0, 1, 0],
        [0, 0, 1],
      ],
      [
        [0, 1, 0],
        [0, 0, 1],
        [1, 0, 0],
      ],
      [
        [0, 0, 1],
        [1, 0, 0],
        [0, 1, 0],
      ],
    ],
  },
  graph: {
    domain: "graph",
    edges: [
      [0, 1],
      [1, 2],
      [2, 0],
    ],
  },
  recurrence: {
    domain: "recurrence",
    coefficients: [1, 1],
    initial: [0, 1],
  },
  poset: {
    domain: "poset",
    elements: [1, 2, 3, 6],
    relations: [
      [1, 2],
      [1, 3],
      [2, 6],
      [3, 6],
    ],
  },
};

export function AnalogyExplorerView() {
  const [sourceKind, setSourceKind] = useState<AnalogyDomainKind>("group");
  const [targetKind, setTargetKind] = useState<AnalogyDomainKind>("matrix");
  const [sourceJson, setSourceJson] = useState(
    JSON.stringify(DOMAIN_PRESETS.group, null, 2)
  );
  const [targetJson, setTargetJson] = useState(
    JSON.stringify(DOMAIN_PRESETS.matrix, null, 2)
  );
  const [sourceClaim, setSourceClaim] = useState(
    "Every element has order dividing 3"
  );

  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [output, setOutput] = useState<OperatorOutput | null>(null);

  const handleKindChange = (
    side: "source" | "target",
    kind: AnalogyDomainKind
  ) => {
    const serialized = JSON.stringify(DOMAIN_PRESETS[kind], null, 2);
    if (side === "source") {
      setSourceKind(kind);
      setSourceJson(serialized);
    } else {
      setTargetKind(kind);
      setTargetJson(serialized);
    }
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);

    try {
      const source = JSON.parse(sourceJson) as Record<string, unknown>;
      const target = JSON.parse(targetJson) as Record<string, unknown>;
      const input: TransferAnalogyInput = {
        source,
        target,
        source_claim: sourceClaim.trim() || null,
      };
      const res = await mathmindApi.invokeOperator("transfer_analogy", {
        input,
        async_mode: false,
      });
      if (!isJobSubmittedResponse(res)) {
        setOutput(res);
      }
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Failed to run transfer_analogy."
      );
    } finally {
      setLoading(false);
    }
  };

  const primaryCand = output?.candidates[0];
  const classification = String(
    primaryCand?.metadata?.classification ??
      primaryCand?.metadata?.correspondence_level ??
      primaryCand?.title ??
      "UNCLASSIFIED"
  );

  const classificationClass =
    classification === "EXACT_ISOMORPHISM"
      ? "badge-verified"
      : classification === "HOMOMORPHISM" ||
        classification === "PARTIAL_CORRESPONDENCE"
      ? "badge-candidate"
      : classification === "SUPERFICIAL_RESEMBLANCE"
      ? "badge-refuted"
      : "badge-experimental";

  return (
    <div className="stack">
      <header className="view-header">
        <div>
          <h2 className="view-title">Cross-Domain Analogy Explorer</h2>
          <p className="view-desc">
            Module D: Align structural signatures across groups, matrices,
            graphs, recurrences, and posets; classify correspondence and verify
            transferred lemmas in the target domain.
          </p>
        </div>
      </header>

      <form className="card stack" onSubmit={handleSubmit}>
        <div className="grid-2">
          <div className="field">
            <label className="field-label" htmlFor="an-source-kind">
              Source Domain Builder
            </label>
            <select
              id="an-source-kind"
              className="select"
              value={sourceKind}
              onChange={(e) =>
                handleKindChange("source", e.target.value as AnalogyDomainKind)
              }
            >
              <option value="group">group</option>
              <option value="matrix">matrix</option>
              <option value="graph">graph</option>
              <option value="recurrence">recurrence</option>
              <option value="poset">poset</option>
            </select>
            <textarea
              aria-label="Source domain JSON"
              rows={7}
              className="textarea mono"
              value={sourceJson}
              onChange={(e) => setSourceJson(e.target.value)}
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="an-target-kind">
              Target Domain Builder
            </label>
            <select
              id="an-target-kind"
              className="select"
              value={targetKind}
              onChange={(e) =>
                handleKindChange("target", e.target.value as AnalogyDomainKind)
              }
            >
              <option value="group">group</option>
              <option value="matrix">matrix</option>
              <option value="graph">graph</option>
              <option value="recurrence">recurrence</option>
              <option value="poset">poset</option>
            </select>
            <textarea
              aria-label="Target domain JSON"
              rows={7}
              className="textarea mono"
              value={targetJson}
              onChange={(e) => setTargetJson(e.target.value)}
            />
          </div>
        </div>

        <div className="field">
          <label className="field-label" htmlFor="an-claim">
            Source Claim / Strategy to Transfer (optional)
          </label>
          <input
            id="an-claim"
            className="input mono"
            value={sourceClaim}
            onChange={(e) => setSourceClaim(e.target.value)}
          />
        </div>

        <div className="row">
          <button type="submit" className="btn btn-primary" disabled={loading}>
            {loading ? "Aligning Domains..." : "Analyze & Transfer Analogy"}
          </button>
        </div>
      </form>

      {loading && (
        <StateNotice
          kind="loading"
          message="Running transfer_analogy alignment & target validation..."
        />
      )}

      {error && <StateNotice kind="error" message={error} />}

      {!loading && !output && !error && (
        <StateNotice
          kind="empty"
          message="Select or edit source and target structures to evaluate structural isomorphism or correspondence."
        />
      )}

      {output && (
        <div className="stack">
          <div className="card">
            <div className="card-title">
              <span>Correspondence Classification</span>
              <span className={`badge ${classificationClass}`}>
                {classification}
              </span>
            </div>
            {primaryCand && (
              <div className="row" style={{ justifyContent: "space-between" }}>
                <span className="mono">{primaryCand.expression}</span>
                <span className="mono">
                  Alignment Score: {primaryCand.score.toFixed(3)}
                </span>
              </div>
            )}
          </div>
          <OperatorOutputPanel output={output} />
        </div>
      )}
    </div>
  );
}
