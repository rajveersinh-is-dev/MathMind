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

## Wave 2 — Python parity, differential harness, research-graph detection

**Objectives:** masterplan Wave 2. Wave 1 commits pushed first
(`79917c5`, `d95a532`, `2babd1c` → origin/main verified).

**Files modified:**
- `backend/mathmind/engines/invariant.py` — exact monomial-coefficient
  polynomial invariants mirroring Rust (`_exact_polynomial_null_vectors`,
  same caps `4096` terms / `200_000` entries, same metadata keys);
  Vandermonde fallback retained. Test in
  `tests/mathematical/test_engines_a_to_d.py`.
- `backend/mathmind/verification/proof_attempts.py` (new) — Python
  mirror of Rust `verify_result_candidates`: full artifact contract
  (`artifact_contract_violations`), bare-header tactic attempts
  (`omega`/`simp`/`decide`), VERIFIED downgrade guard, last-failed
  artifact returned. `backend/mathmind/orchestrator/engine.py` — opt-in
  `verify_with_lean` stage (default off; artifacts persisted via
  repository when attached; step status recomputed). Tests:
  `tests/unit/test_proof_attempts.py` (7 fake-verifier contract tests +
  1 real-Lean omega promotion, all passing).
- `tests/differential/test_rust_python_parity.py` (new) — Rust MCP
  stdio vs Python engines over shared cases (rotation invariant,
  rational fallback, structure-equivalence status). Skips honestly
  when the binary is missing/stale (`MATHMIND_RUST_MCP_BIN` override).
- `rust/crates/mathmind-knowledge/src/repository.rs` (+`lib.rs` exports)
  and `backend/mathmind/knowledge/repository.py` —
  `detect_contradictions()`: hard (VERIFIED+REFUTED) / soft
  (REFUTED+unverified) groups by canonical form, plus exact dedup-key
  collision groups. Tests in both suites.

**Independent review findings (self-adversarial):** request-construction
validation in Python proof attempts sat outside the try (oversized
skeleton would crash the stage) — moved inside. Detector duplicate
semantics refined to the exact dedup key after finding
`knowledge_dedup_duplicate_groups` precedent (legitimate
create-version rows must not be flagged).

**Tests executed (final gate, 2026-12-22):**
| Check | Result |
|---|---|
| `cargo fmt --check` / clippy (knowledge, all targets) | clean |
| `cargo test --workspace` | **631 passed, 0 failed** |
| `pytest -q` (with fresh Rust binary for differential) | **187 passed** (338 s) |
| Ruff | clean |
| Frontend typecheck / Vitest / build | pass (rerun) |

**Remaining / Wave 3 priorities:** orchestration session
checkpoint/resume; assumption-change invalidation in the research
graph; contextual/Thompson strategy selection (offline replay first);
evaluation expansion (multi-seed CIs, negative controls, ablations);
version/test-count doc drift; carried ledger Mediums/Lows.

**Status: complete.**

## Wave 3 — Stale dependents, checkpoint/resume, Thompson sampling

**Objectives:** masterplan Wave 3 (adaptive orchestration v2).

**Delivered:**
- **Stale dependents** (`detect_contradictions`, both stores): BFS over
  DEPENDS_ON/DERIVED_FROM edges from hard-contradicted items; soft
  conflicts do not stale dependents. Report gains `stale_dependents`
  (item, via, depth). Tests both suites (depth-1/depth-2 chain).
- **Checkpoint/resume** (Rust + Python + MCP): `OrchestrationCheckpoint`
  (shared core type; version, SHA-256 problem fingerprint over canonical
  `(problem, goal, seed)` JSON, completed steps, executed signatures,
  cumulative iterations/output bytes). Responses carry a checkpoint;
  requests accept one and resume without re-executing completed calls
  (context re-folded from step outputs, signatures restored, counters
  carried over; wall budget per invocation). Snapshot sink
  (`with_checkpoint_sink`) fires after every step for crash recovery.
  MCP `orchestrate_reasoning` accepts `checkpoint` (sync and async).
  Fingerprint/version mismatch is rejected. Tests: Rust integration
  (resume, mismatch, sink) + Python integration mirror.
- **Thompson sampling** (Rust, opt-in): `BanditStrategy::{Ucb1,Thompson}`
  in `LearningLayer`; Beta posterior sampling via Marsaglia–Tsang
  Gamma + splitmix64 seeded PRNG (replay-stable); `thompson_sample`
  score factors; `ReasoningOrchestrator::with_thompson_sampling`;
  MCP `strategy: "thompson"` argument. UCB1 remains default.
  Recorded parity gap: Python LearningLayer stays UCB1-only.
  Tests: seeded preference, replay stability, Beta posterior mean.

**Adversarial findings fixed in-wave:** AtomicU64 broke
Clone/PartialEq derives (manual impls, PRNG state excluded from
equality); type-inference ambiguity in detector collect; two
unnecessary-parens warnings in MCP wiring.

**Gate (2026-12-22):** fmt/clippy clean; Rust **635 passed**; Python
**188 passed**; Ruff clean; release binary rebuilt + differential
green; frontend untouched this wave (last full pass at Wave 2 gate).

**Remaining / Wave 4:** evaluation expansion (multi-seed stats,
negative controls, ablations); Python Thompson parity; workbench
evidence views; doc drift (counts, versions); carried Mediums/Lows.

**Status: complete.**

## Wave 4 — Evaluation expansion + domain-validity bugfix

**Objectives:** masterplan Wave 4. Scope narrowed by evidence to:
negative-controls dataset, multi-seed Config C statistics with
false-verification accounting, and whatever real defects the new
controls expose.

**Delivered:**
- `benchmarks/datasets/negative_controls.json` — 5 adversarial tasks:
  three false conjectures requiring exact minimal witnesses
  (`2^n+1` prime → n=3; `n^3<=n^2+10n` → n=4; `x^2>=3x` → x=1) and
  two false Lean proofs that must be rejected (sorry proof of False;
  unprovable `a = a+1` by omega). All witnesses hand-checked.
- `benchmarks/eval_harness.py` — `summarize_multiseed()` (mean,
  sample std, 95% CI half-width, per-task pass rates,
  false-verification count/rate) + `--seeds` CLI running Config C
  per seed. Pure aggregation, unit-tested.
- **Bug found by the new controls (fixed):** Rust counterexample
  witness *shrinking* accepted opposite-sign candidates with no
  domain filter, producing an **invalid naturals witness (n=−1)** for
  `n^3 <= n^2 + 10n` (Python correctly returned n=4). Fix:
  domain-aware shrink candidates (Naturals ≥0 integers, Integers
  integers) in `counterexample.rs`, + regression test
  `naturals_witness_shrinking_never_leaves_the_domain`. Python shrink
  is same-sign only, so unaffected (noted minimization parity gap:
  Python cannot shrink +5→−1→+1).
- **Criteria correction (documented):** a failed `omega` proof of a
  false statement surfaces in the artifact as synthetic `sorryAx`
  (`has_sorry=true`) with a clean source scan — Lean error recovery,
  not a gate failure. The `nc_verify_false` criteria now assert
  exactly that observable trio.

**Live evidence (rebuilt binary, Config C, seeds 1+2):**
`exact 5/5 (1.000) | refute 1.000 | verify 1.000 | kernel 0/2 |
false-verifications 0/10`, 22.9 s. Before the fix the same run was
3/5 with the invalid n=−1 witness.

**Gate (2026-12-22):** fmt clean; Rust **636 passed**; Python
**190 passed** (5 new harness tests; 3 differential tests skip
honestly without `MATHMIND_RUST_MCP_BIN`); Ruff clean; frontend
typecheck/Vitest/build pass.

**Remaining / Wave 5 candidates:** Python Thompson parity; ablation
runs (disable invariant/proof-attempt components under Config C);
workbench evidence views (checkpoints, detector reports);
doc/version drift (0.1.0 vs 0.2.0, stale counts 152/165 vs current);
carried ledger Mediums/Lows.

**Status: complete.**

## Wave 5 — Python Thompson parity, differential scoring case, version sync

**Delivered:**
- **Python Thompson parity**: `LearningLayer(strategy="thompson", seed=...)`
  with seeded splitmix64 + Marsaglia–Tsang Beta sampler mirroring the
  Rust stream semantics; `thompson_sample` factors; orchestrator
  `strategy`/`strategy_seed` wiring. Closes the Wave-3 parity gap.
- **Differential scoring case**: `strategy: "thompson"` through both
  MCP surfaces; structural parity asserted (thompson_sample factors
  present, no unearned VERIFIED). 4/4 differential tests pass against
  a rebuilt 0.2.0 binary.
- **Version sync**: manifests aligned `0.1.0 → 0.2.0`
  (`rust/Cargo.toml`, `pyproject.toml`, `frontend/package.json`);
  `mathmind-mcp --version` verified `0.2.0`; CHANGELOG version note
  rewritten; FINAL_REPORT/LIMITATIONS current-state figures updated
  (Python 192 passed incl. 4 honest differential skips without env
  override; Rust 636 passed).

**Gate (2026-12-22):** fmt clean; Rust **636 passed**; Python
**192 passed, 4 skipped** (differential honest-skip without fresh
binary; 4/4 pass with `MATHMIND_RUST_MCP_BIN`); Ruff clean; frontend
typecheck/Vitest/build pass; release binary rebuilt (`0.2.0`).

**Remaining / Wave 6:** component ablations under Config C
(disable exact-invariant / proof-attempt paths, measure deltas);
held-out template split; workbench evidence views; carried
Mediums/Lows (`ARCH-09/10`, `C2T-17`, `C3-R-M-03/05/06/07`, `C4T-03`,
`C6T-02`–`09`).

**Status: complete.**
