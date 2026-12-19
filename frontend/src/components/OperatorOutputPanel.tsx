import type { LeanPrefillPayload, OperatorOutput } from "../types/mathmind";
import { StatusBadge } from "./StatusBadge";

interface OperatorOutputPanelProps {
  output: OperatorOutput;
  onSendToVerification?: (payload: LeanPrefillPayload) => void;
}

export function OperatorOutputPanel({
  output,
  onSendToVerification,
}: OperatorOutputPanelProps) {
  return (
    <div className="stack" data-testid="operator-output-panel">
      <div className="card">
        <div className="card-title">
          <span>
            Operator Result:{" "}
            <code className="mono">{output.operator_name}</code>
          </span>
          <StatusBadge status={output.verification_status} />
        </div>
        <p className="view-desc" style={{ marginTop: 0 }}>
          {output.input_summary}
        </p>

        <div className="grid-4" style={{ marginTop: "0.75rem" }}>
          <div className="stat-tile">
            <div className="stat-label">Wall Time</div>
            <div className="stat-value">
              {output.computational_cost.wall_ms.toFixed(1)} ms
            </div>
          </div>
          <div className="stat-tile">
            <div className="stat-label">CPU Time</div>
            <div className="stat-value">
              {output.computational_cost.cpu_ms.toFixed(1)} ms
            </div>
          </div>
          <div className="stat-tile">
            <div className="stat-label">Iterations</div>
            <div className="stat-value">
              {output.computational_cost.iterations}
            </div>
          </div>
          <div className="stat-tile">
            <div className="stat-label">Candidates</div>
            <div className="stat-value">{output.candidates.length}</div>
          </div>
        </div>
      </div>

      {output.candidates.length > 0 && (
        <div className="card">
          <h3 className="card-title">Candidates ({output.candidates.length})</h3>
          <div className="stack">
            {output.candidates.map((cand) => (
              <div
                key={cand.id}
                style={{
                  border: "1px solid var(--border-subtle)",
                  borderRadius: "8px",
                  padding: "0.75rem",
                  background: "var(--bg-input)",
                }}
              >
                <div className="row" style={{ justifyContent: "space-between" }}>
                  <strong>{cand.title}</strong>
                  <div className="row">
                    <span className="mono" style={{ fontSize: "0.78rem" }}>
                      score: {cand.score.toFixed(3)}
                    </span>
                    <StatusBadge status={cand.verification_status} />
                  </div>
                </div>
                <div style={{ marginTop: "0.45rem" }}>
                  <code className="mono" style={{ color: "#93c5fd" }}>
                    {cand.expression}
                  </code>
                </div>
                {cand.canonical_form &&
                  cand.canonical_form !== cand.expression && (
                    <div
                      style={{
                        marginTop: "0.25rem",
                        fontSize: "0.8rem",
                        color: "var(--text-secondary)",
                      }}
                    >
                      Canonical:{" "}
                      <code className="mono">{cand.canonical_form}</code>
                    </div>
                  )}
                {cand.holding_conditions.length > 0 && (
                  <div
                    style={{
                      marginTop: "0.4rem",
                      fontSize: "0.8rem",
                      color: "var(--text-secondary)",
                    }}
                  >
                    Holding conditions:{" "}
                    <code className="mono">
                      {cand.holding_conditions.join("; ")}
                    </code>
                  </div>
                )}
                {cand.formalizable_lean && (
                  <div style={{ marginTop: "0.55rem" }} className="stack">
                    <pre className="code-block">{cand.formalizable_lean}</pre>
                    {onSendToVerification && (
                      <div>
                        <button
                          type="button"
                          className="btn btn-sm btn-primary"
                          onClick={() => {
                            const match = cand.formalizable_lean?.match(
                              /(?:theorem|lemma)\s+([A-Za-z0-9_.']+)/
                            );
                            onSendToVerification({
                              lean_source: cand.formalizable_lean ?? "",
                              theorem_name:
                                match?.[1] ??
                                `candidate_${cand.id.replace(/[^A-Za-z0-9_]/g, "_")}`,
                              expected_statement:
                                String(
                                  cand.metadata?.expected_statement ??
                                    cand.canonical_form ??
                                    cand.expression
                                ),
                            });
                          }}
                        >
                          Send to Verification Center
                        </button>
                      </div>
                    )}
                  </div>
                )}
              </div>
            ))}
          </div>
        </div>
      )}

      {output.mathematical_explanations.length > 0 && (
        <div className="card">
          <h3 className="card-title">Mathematical Explanations</h3>
          <ul style={{ margin: 0, paddingLeft: "1.2rem" }}>
            {output.mathematical_explanations.map((exp, idx) => (
              <li key={idx} style={{ marginBottom: "0.3rem" }}>
                {exp}
              </li>
            ))}
          </ul>
        </div>
      )}

      {output.evidence.length > 0 && (
        <div className="card">
          <h3 className="card-title">Evidence ({output.evidence.length})</h3>
          <div className="stack">
            {output.evidence.map((ev, idx) => (
              <div
                key={idx}
                style={{
                  border: "1px solid var(--border-subtle)",
                  borderRadius: "6px",
                  padding: "0.65rem",
                  background: "var(--bg-input)",
                }}
              >
                <div className="row" style={{ justifyContent: "space-between" }}>
                  <strong className="mono">{ev.kind}</strong>
                  <span style={{ fontSize: "0.78rem", color: "var(--text-secondary)" }}>
                    {ev.symbolic_check !== null &&
                      `symbolic_check=${String(ev.symbolic_check)} `}
                    {ev.numerical_trials !== null &&
                      `trials=${ev.numerical_trials}`}
                  </span>
                </div>
                <p style={{ margin: "0.35rem 0 0", fontSize: "0.86rem" }}>
                  {ev.description}
                </p>
                {ev.counterexample && (
                  <pre className="code-block" style={{ marginTop: "0.45rem" }}>
                    Counterexample: {JSON.stringify(ev.counterexample, null, 2)}
                  </pre>
                )}
                {Object.keys(ev.data).length > 0 && (
                  <details style={{ marginTop: "0.4rem" }}>
                    <summary style={{ cursor: "pointer", fontSize: "0.8rem" }}>
                      Inspect evidence payload
                    </summary>
                    <pre className="code-block" style={{ marginTop: "0.35rem" }}>
                      {JSON.stringify(ev.data, null, 2)}
                    </pre>
                  </details>
                )}
              </div>
            ))}
          </div>
        </div>
      )}

      <div className="grid-2">
        <div className="card">
          <h3 className="card-title">Known Limitations</h3>
          {output.known_limitations.length === 0 ? (
            <p style={{ margin: 0, color: "var(--text-muted)", fontSize: "0.85rem" }}>
              None reported for this execution.
            </p>
          ) : (
            <ul style={{ margin: 0, paddingLeft: "1.2rem", fontSize: "0.85rem" }}>
              {output.known_limitations.map((lim, i) => (
                <li key={i}>{lim}</li>
              ))}
            </ul>
          )}
        </div>

        <div className="card">
          <h3 className="card-title">Reproducibility &amp; Next Operations</h3>
          <div style={{ fontSize: "0.82rem", color: "var(--text-secondary)" }}>
            <div>
              Algorithm:{" "}
              <code className="mono">
                {output.reproducibility.algorithm} v
                {output.reproducibility.algorithm_version}
              </code>
            </div>
            <div>
              Seed:{" "}
              <code className="mono">
                {output.reproducibility.random_seed ?? "none"}
              </code>{" "}
              · Lean:{" "}
              <code className="mono">
                {output.reproducibility.execution_environment.lean_version ??
                  "unavailable"}
              </code>
            </div>
          </div>
          {output.suggested_next_operations.length > 0 && (
            <ul
              style={{
                margin: "0.6rem 0 0",
                paddingLeft: "1.1rem",
                fontSize: "0.82rem",
              }}
            >
              {output.suggested_next_operations.map((op, i) => (
                <li key={i}>
                  <code className="mono">{op.operator_name}</code> — {op.reason}
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
    </div>
  );
}
