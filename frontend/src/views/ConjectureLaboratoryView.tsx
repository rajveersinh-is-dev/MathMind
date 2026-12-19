import { useState, type FormEvent } from "react";
import { mathmindApi } from "../api/client";
import { OperatorOutputPanel } from "../components/OperatorOutputPanel";
import { StateNotice } from "../components/StateNotice";
import { StatusBadge } from "../components/StatusBadge";
import {
  isJobSubmittedResponse,
  type AttackConjectureInput,
  type ConjectureDomain,
  type GenerateIntermediateLemmasInput,
  type LeanPrefillPayload,
  type OperatorOutput,
} from "../types/mathmind";

interface ConjectureLaboratoryViewProps {
  onSendToVerification: (payload: LeanPrefillPayload) => void;
}

export function ConjectureLaboratoryView({
  onSendToVerification,
}: ConjectureLaboratoryViewProps) {
  const [conjecture, setConjecture] = useState("n**2 + n + 41 is prime");
  const [domain, setDomain] = useState<ConjectureDomain>("integers");
  const [variables, setVariables] = useState("n");
  const [assumptions, setAssumptions] = useState("n >= 0");
  const [searchBound, setSearchBound] = useState(60);
  const [trials, setTrials] = useState(200);
  const [maxLemmas, setMaxLemmas] = useState(6);

  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [attackOut, setAttackOut] = useState<OperatorOutput | null>(null);
  const [lemmaOut, setLemmaOut] = useState<OperatorOutput | null>(null);

  const parseList = (raw: string) =>
    raw
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);

  const handleRunBoth = async (e: FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);

    try {
      const attackInput: AttackConjectureInput = {
        conjecture: conjecture.trim(),
        domain,
        variables: parseList(variables),
        assumptions: parseList(assumptions),
        search_bound: searchBound,
        trials,
      };
      const lemmaInput: GenerateIntermediateLemmasInput = {
        target_statement: conjecture.trim(),
        domain,
        assumptions: parseList(assumptions),
        max_lemmas: maxLemmas,
      };

      const [atkRes, lemRes] = await Promise.all([
        mathmindApi.invokeOperator("attack_conjecture", {
          input: attackInput,
          async_mode: false,
        }),
        mathmindApi.invokeOperator("generate_intermediate_lemmas", {
          input: lemmaInput,
          async_mode: false,
        }),
      ]);

      if (!isJobSubmittedResponse(atkRes)) {
        setAttackOut(atkRes);
      }
      if (!isJobSubmittedResponse(lemRes)) {
        setLemmaOut(lemRes);
      }
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : "Failed to run conjecture attack or lemma decomposition."
      );
    } finally {
      setLoading(false);
    }
  };

  const counterexampleEv = attackOut?.evidence.find(
    (ev) => ev.counterexample !== null
  );
  const repairSuggestion =
    attackOut?.candidates.find((c) =>
      String(c.metadata?.kind ?? "").includes("repair")
    ) ??
    attackOut?.candidates.find((c) => c.holding_conditions.length > 0);

  return (
    <div className="stack">
      <header className="view-header">
        <div>
          <h2 className="view-title">Conjecture Laboratory</h2>
          <p className="view-desc">
            Module F &amp; Lemma Generator: Attack conjectures for minimal
            counterexamples, synthesize weakest domain repairs, and decompose
            statements into topologically ordered sub-lemmas.
          </p>
        </div>
      </header>

      <form className="card stack" onSubmit={handleRunBoth}>
        <div className="grid-2">
          <div className="field">
            <label className="field-label" htmlFor="conj-statement">
              Conjecture / Target Statement
            </label>
            <input
              id="conj-statement"
              className="input mono"
              value={conjecture}
              onChange={(e) => setConjecture(e.target.value)}
              required
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="conj-domain">
              Domain
            </label>
            <select
              id="conj-domain"
              className="select"
              value={domain}
              onChange={(e) => setDomain(e.target.value as ConjectureDomain)}
            >
              <option value="integers">integers</option>
              <option value="naturals">naturals</option>
              <option value="reals">reals</option>
              <option value="algebra">algebra</option>
              <option value="graph">graph</option>
              <option value="matrix">matrix</option>
            </select>
          </div>
        </div>

        <div className="grid-2">
          <div className="field">
            <label className="field-label" htmlFor="conj-vars">
              Variables (comma-separated)
            </label>
            <input
              id="conj-vars"
              className="input mono"
              value={variables}
              onChange={(e) => setVariables(e.target.value)}
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="conj-assump">
              Assumptions (comma-separated)
            </label>
            <input
              id="conj-assump"
              className="input mono"
              value={assumptions}
              onChange={(e) => setAssumptions(e.target.value)}
            />
          </div>
        </div>

        <div className="grid-3">
          <div className="field">
            <label className="field-label" htmlFor="conj-bound">
              Search Bound
            </label>
            <input
              id="conj-bound"
              type="number"
              min={1}
              max={500}
              className="input mono"
              value={searchBound}
              onChange={(e) => setSearchBound(Number(e.target.value))}
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="conj-trials">
              Trials
            </label>
            <input
              id="conj-trials"
              type="number"
              min={1}
              max={50000}
              className="input mono"
              value={trials}
              onChange={(e) => setTrials(Number(e.target.value))}
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor="conj-lemmas">
              Max Sub-Lemmas
            </label>
            <input
              id="conj-lemmas"
              type="number"
              min={1}
              max={20}
              className="input mono"
              value={maxLemmas}
              onChange={(e) => setMaxLemmas(Number(e.target.value))}
            />
          </div>
        </div>

        <div className="row">
          <button type="submit" className="btn btn-primary" disabled={loading}>
            {loading
              ? "Attacking Conjecture & Decomposing Lemmas..."
              : "Attack Conjecture & Generate Sub-Lemmas"}
          </button>
        </div>
      </form>

      {loading && (
        <StateNotice
          kind="loading"
          message="Running attack_conjecture and generate_intermediate_lemmas..."
        />
      )}

      {error && <StateNotice kind="error" message={error} />}

      {!loading && !attackOut && !lemmaOut && !error && (
        <StateNotice
          kind="empty"
          message="Enter a mathematical conjecture to search for counterexamples, domain repairs, and intermediate sub-lemmas."
        />
      )}

      {attackOut && (
        <section className="card stack">
          <div className="card-title">
            <span>Counterexample &amp; Repair Analysis</span>
            <StatusBadge status={attackOut.verification_status} />
          </div>

          {counterexampleEv?.counterexample ? (
            <div className="stack">
              <div className="notice notice-error">
                <span>
                  Minimal Counterexample Found:{" "}
                  <code className="mono">
                    {JSON.stringify(counterexampleEv.counterexample)}
                  </code>
                </span>
              </div>
            </div>
          ) : (
            <div className="notice">
              <span>No counterexample found within configured search bound.</span>
            </div>
          )}

          {repairSuggestion && (
            <div className="stat-tile">
              <div className="stat-label">Weakest Repair / Holding Condition</div>
              <div className="mono" style={{ marginTop: "0.3rem" }}>
                {repairSuggestion.holding_conditions.join(" ∧ ") ||
                  repairSuggestion.expression}
              </div>
            </div>
          )}

          <OperatorOutputPanel
            output={attackOut}
            onSendToVerification={onSendToVerification}
          />
        </section>
      )}

      {lemmaOut && (
        <section className="card stack">
          <div className="card-title">
            <span>Sub-Lemma Decomposition Tree</span>
            <StatusBadge status={lemmaOut.verification_status} />
          </div>

          {lemmaOut.candidates.length > 0 && (
            <ol style={{ margin: 0, paddingLeft: "1.3rem" }} className="stack">
              {lemmaOut.candidates.map((lem, idx) => (
                <li key={lem.id}>
                  <div className="row" style={{ justifyContent: "space-between" }}>
                    <strong>
                      Step {idx + 1}: {lem.title}
                    </strong>
                    <StatusBadge status={lem.verification_status} />
                  </div>
                  <div className="mono" style={{ color: "#93c5fd" }}>
                    {lem.expression}
                  </div>
                </li>
              ))}
            </ol>
          )}

          <OperatorOutputPanel
            output={lemmaOut}
            onSendToVerification={onSendToVerification}
          />
        </section>
      )}
    </div>
  );
}
