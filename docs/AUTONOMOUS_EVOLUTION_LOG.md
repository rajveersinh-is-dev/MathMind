# Autonomous Evolution Log

Persistent record of evolution waves. Companion: `EVOLUTION_MASTERPLAN.md`.

## Wave 0 — Reconnaissance & baselines (2026-12-21)

**Objectives:** inspect actual implementation; reproduce baselines;
audit Cycle 6 findings; create masterplan.

**Agents:** 5 parallel specialist subagents were launched
(architect / math engines / Lean-formal / perf-testing / adversarial).
All five errored immediately: *"Free usage limit reached"* (no provider
connected). External constraint recorded; the orchestrator proceeded
solo with targeted reads. Subagent parallelism remains unavailable
until a provider is connected — waves below are sequential solo passes.

**Verified baselines (HEAD `0c7b572`, clean tree):**

| Check | Command | Result |
|---|---|---|
| Rust tests | `cargo +stable-x86_64-pc-windows-gnu test --workspace` (MinGW PATH) | **625 passed, 0 failed** (one Lean suite 129 s) |
| Rust build (default MSVC) | `cargo test --workspace` | FAILS on this host: no VS Build Tools linker. GNU toolchain works; CI unaffected |
| Python collect + lint | `uv run pytest --collect-only` / `uv run ruff check …` | 174 collected; Ruff clean |
| Frontend | typecheck / vitest / build | clean / 15 passed / pass |
| Cancellation regression | isolated ×3 | 3/3 pass (~2.5 s each) — but cancels during provenance probe, not the slow audit run |

**Cycle 6 dispositions (reproduced, not trusted):**
- `C6-R-H-01` **Resolved**: artifacts committed (`9606a73`…`0c7b572`),
  `ls-remote` HEAD matches. Ledger text stale → sync in Wave 1.
- `C6-R-H-02` test rewritten (isolated workspace + event). Remaining
  gap: cancellation lands on probe run #1; slow `decide` never runs.
  → Wave 1 hardening item 4.

**Code-reading findings:** see `EVOLUTION_MASTERPLAN.md` §1
(sample-based degree≥2 invariants; equation-domain depth cap;
lemma skeletons are bare headers — no proof-attempt loop; no
session checkpointing; per-class UCB1 only; version drift 0.1.0 vs
0.2.0 docs).

**Files created:** `docs/EVOLUTION_MASTERPLAN.md`, this log.

## Wave 1 — Exact invariants, uniform representation depth,
##            proof attempts v1, cancellation-test hardening

**Objectives:** masterplan §3 items 1–5 (solo execution; subagents
unavailable — free-tier limit, recorded in Wave 0).

**Files modified:**
- `rust/crates/mathmind-engines/src/invariant.rs` — exact monomial-coefficient
  nullspace for polynomial transitions (`exact_polynomial_invariant_vectors`),
  derivation metadata (`kind=exact_monomial_nullspace`, `basis_size`,
  `ansatz_equations_or_rows`, `nullity`); Vandermonde fallback retained.
  +3 tests (degree-3 rotation system, rational-transition fallback,
  identity transition); harmonic-oscillator test updated to the exact kind.
- `rust/crates/mathmind-engines/src/representation.rs` — equation domain
  now runs the same depth-limited BFS as expression domains (normalized
  residual = depth 0; `max_depth=2` reproduces prior behaviour). +1 test.
- `rust/crates/mathmind-orchestrator/src/engine.rs` — proof-attempt v1 in
  `verify_result_candidates`: bare headers (no `:=`) get bounded
  `omega`/`simp`/`decide` completions (`PROOF_ATTEMPT_TACTICS`; `ring`
  excluded — empirically unavailable in the core-only workspace), each
  through the unchanged full artifact contract; expected statement taken
  from the candidate's own header; success records `proof_tactic`
  metadata + evidence; all-fail returns the last attempt artifact with a
  per-tactic failure summary. `tests/orchestration.rs` wording assertion
  updated (safety assertions unchanged); `tests/wave26_integration.rs`
  +1 real-Lean test (omega identity VERIFIED; false identity rejected).
- `rust/crates/mathmind-lean/src/statement.rs` +
  `backend/mathmind/verification/lean_backend.py` — **E1-01 fix**: strip
  `.{u}` universe annotations from `#print axioms` names at parse time.
  Python regression test extended accordingly.
- `tests/regression/test_wave2_repairs.py` — C6-R-H-02 test hardened:
  content-identified main-audit cancellation (the prior rewrite cancelled
  during the fast provenance probe, never exercising the slow audit run),
  elapsed-time assertion, isolated workspace retained.

**Mathematical foundations:**
- Polynomial invariants: `Q = Σ cᵢmᵢ`, equations = monomial coefficients
  of `Q∘T − Q`; nullspace over ℚ ⇒ identity holds for every state
  (symbolic check retained as defence-in-depth). Epistemic level stays
  CANDIDATE until kernel-verified (now reachable via proof attempts).
- Axiom fix: Lean prints universe-polymorphic constants with `.{u}`;
  exact-name allowlisting must canonicalise before comparison. Declared
  identifiers cannot contain `.{` and `axiom` declarations are
  scanner-rejected, so stripping cannot forge an axiom name.

**Independent review findings (self-adversarial pass):** the axiom
suffix defect (E1-01) was found *by* the new real-Lean test failing —
`omega` proofs were being rejected for `Classical.choice.{u}` /
`Quot.sound.{u}` as "unintended", and a synthetic-sorry artifact reported
`has_sorry=false`. Both fixed and regression-pinned. Existing mock-based
orchestration test caught the proof-attempt artifact-semantics change;
resolved by returning the last failed attempt artifact (inspection
parity) rather than weakening assertions.

**Tests executed (final gate, 2026-12-22):**
| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy` (engines/orchestrator/lean, all targets) | clean, exit 0 |
| `cargo test --workspace` (gnu toolchain) | **630 passed, 0 failed** (baseline 625 + 5 new) |
| `pytest -q` | **174 passed** (336.9 s) |
| `ruff check …` | clean |
| frontend typecheck / Vitest / build | clean / 15 passed / pass |
| release build (alt target dir; main binary locked by running MCP) + `verify` probes | omega: `verified=True`, axioms `[propext, Classical.choice, Quot.sound]`; unavailable-`ring`: `has_sorry=True`, `axioms_used=[sorryAx]` |
| cancellation regression ×3 | 3/3 pass (~5 s each) |

**Remaining problems / Wave 2 priorities:**
1. Python parity: exact polynomial invariants + proof attempts (differential harness will enforce).
2. Research-graph reasoning: contradiction/duplicate detection, assumption-change invalidation.
3. Orchestration session checkpoint/resume; contextual/Thompson strategy selection (offline replay comparison first).
4. Evaluation: multi-seed CIs, negative controls, held-out split; ablation of Wave-1 components.
5. Doc drift: test counts (165 recorded vs 174 collected), version `0.1.0` vs `0.2.0` docs; carried ledger Mediums/Lows.

**Status: complete.** Commits: see git log (no push without instruction).
