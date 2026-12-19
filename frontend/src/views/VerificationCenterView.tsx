import { useCallback, useEffect, useState, type FormEvent } from "react";
import { mathmindApi } from "../api/client";
import { StateNotice } from "../components/StateNotice";
import { StatusBadge } from "../components/StatusBadge";
import type {
  LeanPrefillPayload,
  VerificationArtifactDTO,
} from "../types/mathmind";

interface LeanPreset {
  id: string;
  label: string;
  theorem_name: string;
  expected_statement: string;
  lean_source: string;
}

const PRESETS: readonly LeanPreset[] = [
  {
    id: "valid",
    label: "Valid Nat Theorem",
    theorem_name: "add_zero_right_check",
    expected_statement: "forall (n : Nat), n + 0 = n",
    lean_source:
      "theorem add_zero_right_check (n : Nat) : n + 0 = n := by\n  exact Nat.add_zero n",
  },
  {
    id: "sorry",
    label: "Sorry Leak (Rejected)",
    theorem_name: "leaky_theorem",
    expected_statement: "forall (n : Nat), n + 0 = n",
    lean_source: "theorem leaky_theorem (n : Nat) : n + 0 = n := by\n  sorry",
  },
  {
    id: "axiom",
    label: "Custom Axiom (Rejected)",
    theorem_name: "custom_axiom_proof",
    expected_statement: "1 = 2",
    lean_source:
      "axiom cheat_axiom : 1 = 2\ntheorem custom_axiom_proof : 1 = 2 := cheat_axiom",
  },
  {
    id: "mismatch",
    label: "Signature Mismatch (Rejected)",
    theorem_name: "mismatched_stmt",
    expected_statement: "forall (n : Nat), n + 1 = n",
    lean_source:
      "theorem mismatched_stmt (n : Nat) : n + 0 = n := Nat.add_zero n",
  },
];

interface VerificationCenterViewProps {
  prefill: LeanPrefillPayload | null;
}

export function VerificationCenterView({
  prefill,
}: VerificationCenterViewProps) {
  const [leanSource, setLeanSource] = useState(PRESETS[0].lean_source);
  const [theoremName, setTheoremName] = useState(PRESETS[0].theorem_name);
  const [expectedStatement, setExpectedStatement] = useState(
    PRESETS[0].expected_statement
  );
  const [knowledgeItemId, setKnowledgeItemId] = useState("");
  const [timeoutS, setTimeoutS] = useState(30);

  const [verifying, setVerifying] = useState(false);
  const [loadingHistory, setLoadingHistory] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [artifact, setArtifact] = useState<VerificationArtifactDTO | null>(
    null
  );
  const [history, setHistory] = useState<VerificationArtifactDTO[]>([]);

  useEffect(() => {
    if (prefill) {
      setLeanSource(prefill.lean_source);
      setTheoremName(prefill.theorem_name);
      setExpectedStatement(prefill.expected_statement);
      setKnowledgeItemId(prefill.knowledge_item_id ?? "");
    }
  }, [prefill]);

  const loadArtifacts = useCallback(async () => {
    setLoadingHistory(true);
    try {
      const list = await mathmindApi.listVerificationArtifacts(30);
      setHistory(list);
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : "Failed to load verification artifact history."
      );
    } finally {
      setLoadingHistory(false);
    }
  }, []);

  useEffect(() => {
    void loadArtifacts();
  }, [loadArtifacts]);

  const applyPreset = (preset: LeanPreset) => {
    setLeanSource(preset.lean_source);
    setTheoremName(preset.theorem_name);
    setExpectedStatement(preset.expected_statement);
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setVerifying(true);
    setError(null);
    try {
      const res = await mathmindApi.verifyLean({
        lean_source: leanSource,
        theorem_name: theoremName.trim(),
        expected_statement: expectedStatement.trim(),
        knowledge_item_id: knowledgeItemId.trim() || null,
        timeout_s: timeoutS,
      });
      setArtifact(res);
      setHistory((prev) => [res, ...prev.filter((a) => a.id !== res.id)]);
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : "Lean 4 verification request failed."
      );
    } finally {
      setVerifying(false);
    }
  };

  return (
    <div className="stack">
      <header className="view-header">
        <div>
          <h2 className="view-title">Lean 4 Formal Verification Center</h2>
          <p className="view-desc">
            4-stage strict verification audit: (1) comment-aware forbidden
            construct scan, (2) Lean 4 kernel compilation, (3) unconditional{" "}
            <code className="mono">#print axioms</code> check, (4) elaborated{" "}
            <code className="mono">#check @</code> signature match.
          </p>
        </div>
      </header>

      <div className="row">
        <span style={{ fontSize: "0.82rem", color: "var(--text-secondary)" }}>
          Load preset:
        </span>
        {PRESETS.map((p) => (
          <button
            key={p.id}
            type="button"
            className="btn btn-sm"
            onClick={() => applyPreset(p)}
          >
            {p.label}
          </button>
        ))}
      </div>

      <form className="card stack" onSubmit={handleSubmit}>
        <div className="grid-3">
          <div className="field">
            <label className="field-label" htmlFor="vc-thm-name">
              Theorem Name (mandatory)
            </label>
            <input
              id="vc-thm-name"
              className="input mono"
              value={theoremName}
              onChange={(e) => setTheoremName(e.target.value)}
              required
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="vc-expected">
              Expected Statement (mandatory)
            </label>
            <input
              id="vc-expected"
              className="input mono"
              value={expectedStatement}
              onChange={(e) => setExpectedStatement(e.target.value)}
              required
            />
          </div>

          <div className="grid-2">
            <div className="field">
              <label className="field-label" htmlFor="vc-ki">
                Knowledge Item ID
              </label>
              <input
                id="vc-ki"
                className="input mono"
                value={knowledgeItemId}
                onChange={(e) => setKnowledgeItemId(e.target.value)}
                placeholder="optional"
              />
            </div>
            <div className="field">
              <label className="field-label" htmlFor="vc-timeout">
                Timeout (s)
              </label>
              <input
                id="vc-timeout"
                type="number"
                min={1}
                max={120}
                className="input mono"
                value={timeoutS}
                onChange={(e) => setTimeoutS(Number(e.target.value))}
              />
            </div>
          </div>
        </div>

        <div className="field">
          <label className="field-label" htmlFor="vc-source">
            Lean 4 Source
          </label>
          <textarea
            id="vc-source"
            rows={7}
            className="textarea mono"
            value={leanSource}
            onChange={(e) => setLeanSource(e.target.value)}
            required
          />
        </div>

        <div className="row">
          <button
            type="submit"
            className="btn btn-primary"
            disabled={verifying}
          >
            {verifying
              ? "Running 4-Stage Lean 4 Audit..."
              : "Verify with Lean 4"}
          </button>
        </div>
      </form>

      {error && <StateNotice kind="error" message={error} />}

      {artifact && (
        <section className="card stack" data-testid="verification-audit-result">
          <div className="card-title">
            <span>
              Audit Result <code className="mono">{artifact.id}</code>
            </span>
            <StatusBadge status={artifact.verified ? "VERIFIED" : "REFUTED"} />
          </div>

          <div className="grid-4">
            <div className="stat-tile">
              <div className="stat-label">1. Lexical / Sorry Scan</div>
              <div className="stat-value" style={{ fontSize: "1rem" }}>
                {!artifact.has_sorry &&
                artifact.forbidden_constructs.length === 0
                  ? "PASS"
                  : "FAIL"}
              </div>
              <div className="mono" style={{ fontSize: "0.75rem", marginTop: "0.25rem" }}>
                has_sorry={String(artifact.has_sorry)} · forbidden=[
                {artifact.forbidden_constructs.join(", ")}]
              </div>
            </div>

            <div className="stat-tile">
              <div className="stat-label">2. Kernel Exit Code</div>
              <div className="stat-value" style={{ fontSize: "1rem" }}>
                {artifact.exit_code === 0 ? "PASS (0)" : `FAIL (${artifact.exit_code})`}
              </div>
            </div>

            <div className="stat-tile">
              <div className="stat-label">3. Axiom Audit</div>
              <div className="stat-value" style={{ fontSize: "1rem" }}>
                {artifact.unintended_axioms.length === 0 ? "PASS" : "FAIL"}
              </div>
              <div className="mono" style={{ fontSize: "0.75rem", marginTop: "0.25rem" }}>
                used=[{artifact.axioms_used.join(", ")}] · unintended=[
                {artifact.unintended_axioms.join(", ")}]
              </div>
            </div>

            <div className="stat-tile">
              <div className="stat-label">4. Statement Signature</div>
              <div className="stat-value" style={{ fontSize: "1rem" }}>
                {artifact.statement_matched ? "MATCHED" : "MISMATCH"}
              </div>
            </div>
          </div>

          <div className="grid-2">
            <div>
              <div className="field-label" style={{ marginBottom: "0.3rem" }}>
                Compiler stdout
              </div>
              <pre className="code-block">
                {artifact.stdout || "(empty)"}
              </pre>
            </div>
            <div>
              <div className="field-label" style={{ marginBottom: "0.3rem" }}>
                Compiler stderr
              </div>
              <pre className="code-block">
                {artifact.stderr || "(empty)"}
              </pre>
            </div>
          </div>
        </section>
      )}

      <section className="card stack">
        <div className="card-title">
          <span>Verification Artifact History</span>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void loadArtifacts()}
          >
            Reload
          </button>
        </div>

        {loadingHistory && (
          <StateNotice kind="loading" message="Loading verification artifacts..." />
        )}

        {!loadingHistory && history.length === 0 && (
          <StateNotice
            kind="empty"
            message="No verification artifacts recorded yet."
          />
        )}

        {history.length > 0 && (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>ID</th>
                  <th>Theorem</th>
                  <th>Status</th>
                  <th>has_sorry</th>
                  <th>Unintended Axioms</th>
                  <th>Signature</th>
                  <th>Inspect</th>
                </tr>
              </thead>
              <tbody>
                {history.map((a) => (
                  <tr key={a.id}>
                    <td className="mono">{a.id}</td>
                    <td className="mono">{a.theorem_name}</td>
                    <td>
                      <StatusBadge status={a.verified ? "VERIFIED" : "REFUTED"} />
                    </td>
                    <td className="mono">{String(a.has_sorry)}</td>
                    <td className="mono">
                      {a.unintended_axioms.join(", ") || "none"}
                    </td>
                    <td className="mono">{String(a.statement_matched)}</td>
                    <td>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => setArtifact(a)}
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
