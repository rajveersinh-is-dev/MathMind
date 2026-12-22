# MathMind Evolution Masterplan

Living plan for the autonomous evolution programme (started 2026-12-21).
This document describes *actual* state and *planned* work separately:
planned items are labelled **Planned** until code + tests land.
Evidence standard: every baseline below was reproduced by running the
command shown, on HEAD `0c7b572` (clean tree, `HEAD == origin/main`
confirmed via `git ls-remote`).

---

## 1. Current architectural assessment (verified)

| Area | State | Evidence |
|---|---|---|
| Rust workspace | 6 crates, ~62k LOC, `unsafe_code=forbid` | `rust/Cargo.toml`, `cargo +stable-x86_64-pc-windows-gnu test --workspace` |
| Rust tests | **625 passed, 0 failed** | baseline run 2026-12-21 (gnu toolchain + MinGW on PATH; see §7) |
| Python backend | ~21k LOC, FastAPI + MCP fallback (18 tools) | `pyproject.toml`; 174 tests collected this session |
| Python lint | Ruff clean | `uv run ruff check backend tests benchmarks demos examples scripts` |
| Frontend | typecheck clean, 15/15 Vitest, build pass | `npm run typecheck/test/build` in `frontend/` |
| MCP surface | Rust 23 tools (stdio), Python 18 tools; 4 prompts, 2 resources | `mathmind-mcp schema`; `.opencode/skills/mathmind/SKILL.md` |
| Epistemic model | 4 tiers, anti-conflation enforced in store + Lean gate | `ARCHITECTURE.md` §3; `verify_operator_result` downgrades operator-minted VERIFIED (`engine.rs:1431`) |
| Lean pipeline | 4-stage audit, sealed artifacts, HMAC bundle signing | `mathmind-lean`; Python `lean_backend.py` (Lean 4.37.1 on host) |
| Knowledge | SQLite WAL, FTS5 pushdown, dependency DAG, dedupe index | `mathmind-knowledge` |
| Benchmarks | 40-task A/B/C (`public_core` 20 + `synthetic_heldout` 20) + `hard_math_eval` 16 | `benchmarks/datasets/*.json` counts verified |

### Genuinely implemented (strong)
- Exact rational expression engine, canonical forms, fingerprints (`mathmind-core`).
- Structure analysis (AST/DAG, symmetries, symbolic equivalence).
- Representation graph with typed edges (EQUIVALENT/IMPLIES/…), holding
  conditions, tractability scores; BFS expansion for expression domains.
- Invariant discovery: exact linear nullspace over monomials of
  `c·(x_{t+1}-x_t)` (symbolic), modular, matrix, graph and algebraic
  invariants; monotone/Lyapunov quantities (`invariant.rs:1006ff`).
- Recurrence identification (Berlekamp–Massey, finite differences,
  generating functions), counterexample search with minimized witnesses,
  abstraction/refinement, seeded experiments, UCB1 orchestration with
  real telemetry, lemma decomposition with topological ordering.
- Lean verification in both implementations with anti-spoof sentinels,
  axiom audits, statement matching, cancellation, memory caps.

### Partially implemented / limits (verified by reading code)
1. **Polynomial invariants are sample-based.** Degree ≥2 invariants come
   from a Vandermonde nullspace over *trajectory rows* then a symbolic
   check (`invariant.rs:1146ff`). The exact method used for the linear
   case (monomial-coefficient equations) is not applied at degree ≥2.
   Non-symbolic survivors are emitted as EXPERIMENTAL after probe-state
   counterexamples — honest, but weaker than possible.
2. **Representation depth is domain-inconsistent.** Expression domains
   BFS to `max_depth` (≤6); the equation domain hard-codes exactly two
   expansion levels (`representation.rs:1717-1728`) regardless of
   `max_depth`. Search is FIFO, not cost-guided; only EQUIVALENT edges
   are re-queued.
3. **No proof-attempt loop.** `generate_intermediate_lemmas` emits bare
   theorem *headers* (no proof term, no `sorry` — `lean_skeleton`,
   `operators.rs:2202`). Candidates therefore cannot pass
   `verify_lean`/`verify_operator_result` without an external agent
   writing the proof. Decomposition exists; proof *discovery* does not.
4. **No session checkpoint/resume.** Only WAL checkpointing exists
   (`db.rs:60`). Async jobs persist single-operator results, but a
   multi-step orchestration cannot be resumed after interruption.
5. **Learning is per-class UCB1 only.** No contextual bandits, no
   Thompson sampling, no cost-aware strategy portfolios beyond
   `compute_cost_score` in the UCB1 score (grep: no Thompson/LinUCB).
6. **Research graph is storage, not reasoning.** Dependency edges and
   hybrid retrieval exist; contradiction detection, duplicate-claim
   detection beyond fingerprint dedupe, and assumption-change
   invalidation are not implemented as graph analyses.
7. **Python/Rust parity is benchmark-level, not differential-tested.**
   `benchmarks/run_rust_comparison.py` checks capability/epistemic
   parity; there is no pytest differential suite over shared inputs.
8. **Evaluation saturation.** 40-task benchmark is small; `hard_math_eval`
   has 16 tasks; no multi-seed CIs, no negative-control split, ablation
   deltas depend on the deterministic agents (`BENCHMARKS.md`).
9. **Version drift.** All manifests say `0.1.0`
   (`rust/Cargo.toml:13`, `pyproject.toml:7`, `frontend/package.json:3`)
   while `CHANGELOG.md` advertises an Unreleased `0.2.0` and docs
   describe v0.2.0. No git tags exist.

### Incorrect / risky (verified)
- **C6-R-H-02 test exercises the wrong cancellation point.** The
  rewritten test (isolated workspace, event sync) cancels during the
  fast provenance probe (`_run_lean_process` call #1), so the slow
  `decide` audit run is never actually cancelled. It passes (3/3 in
  this session) but does not demonstrate the property its name claims.
- **C6-R-H-01 is stale.** Ledger says release artifacts uncommitted;
  they were committed 2026-12-20 (`9606a73` plugins … `0c7b572`) and
  `ls-remote` confirms publication. Ledger disposition needs updating.

---

## 2. Cycle 6 audit (reproduced this session)

| ID | Verdict now | Evidence |
|---|---|---|
| C6-R-H-01 | **Resolved** (ledger stale) | `git ls-files .claude-plugin .opencode .mcp.json` tracked; `rev-parse HEAD origin/main` equal; `ls-remote origin HEAD` = `0c7b572` |
| C6-R-H-02 | **Resolved (Evolution Wave 1)** | Test hardened to cancel the content-identified main audit run in an isolated workspace; 3/3 isolated passes (~5 s). See `AUTONOMOUS_EVOLUTION_LOG.md` Wave 1 |
| C6-R-M-01/M-02 | Resolved (Wave 15, per ledger) | plugin `skills` key present; counts now 174 collected (docs say 165 — drift, Low) |

---

## 3. Proposed capabilities (prioritized roadmap)

### Wave 1 — exactness + proof attempts + reliability (this wave)
1. **Exact symbolic polynomial invariants** (Rust, then Python parity):
   for polynomial transitions, build monomial basis degree ≤ d, compute
   `Q(Tx) − Q(x)` symbolically via `Poly` composition, solve the
   monomial-coefficient linear system over ℚ (`linalg::nullspace`),
   emit degree ≥2 invariants as CANDIDATE with derivation metadata
   (basis size, equation count, nullity). Fall back to the existing
   Vandermonde path for non-polynomial transitions. *Acceptance:*
   rotation system `x'=y, y'=−x` yields `x²+y²` symbolically;
   existing harmonic-oscillator tests still pass; wide/non-polynomial
   systems fall back without panic.
2. **Uniform representation BFS**: equation domain joins the same
   depth-limited queue loop as expression domains (respect
   `max_depth`, node cap). *Acceptance:* depth-3 equation search
   strictly extends depth-1 graph; caps still terminate.
3. **Proof-attempt v1**: in `verify_result_candidates`, when a
   candidate's Lean source is a bare theorem header, try a bounded
   ordered tactic set (`omega`, `simp`, `decide`, `rfl`-style endings)
   through the *existing* kernel gate; promote only on full artifact
   contract pass; record tactic + artifact id as evidence. Never
   mark verified on tactic success without the artifact.
   *Acceptance:* a ring/omega-trivial lemma skeleton verifies VERIFIED
   with real Lean; a false skeleton attempts, fails, stays CANDIDATE;
   complete-proof candidates unchanged.
4. **Deterministic cancellation test** (Python): cancel during the
   main audit run (second `_run_lean_process` invocation), assert the
   audit temp file existed, was cleaned, and elapsed ≪ timeout.
5. **Ledger/doc sync**: C6-R-H-01/H-02 dispositions with evidence.

**Wave 1 status (2026-12-22): Done** — items 1–3 in Rust, item 4 in
Python tests, item 5 via ledger/log sync. Gate: Rust 630 passed,
Python 174 passed, clippy/fmt/ruff/frontend clean. Bonus defect found
and fixed: universe-suffixed axiom names (`Classical.choice.{u}`,
`sorryAx.{u}`) evaded exact matching in both implementations (E1-01).
Python parity for items 1 and 3 is explicitly carried into Wave 2.

### Wave 2 — research graph reasoning + differential parity
**Status (2026-12-22): Done except assumption-change invalidation
(carried to Wave 3).** Python exact invariants + proof attempts landed
(parity with Wave 1 Rust); differential harness
(`tests/differential/`) compares Rust MCP vs Python engines;
`detect_contradictions()` added in both knowledge stores (hard/soft
groups by canonical form + exact dedup-key collisions). Gate: Rust
631 passed, Python 187 passed.
- Contradiction/duplicate detection over knowledge DAG (same
  canonical form with REFUTED vs VERIFIED; assumption-change
  invalidation); Python/Rust differential test harness over shared
  operator inputs comparing status + canonical outputs.

### Wave 3 — adaptive orchestration v2
**Status (2026-12-22): Done.** Checkpoint/resume in Rust + Python +
MCP (fingerprint-bound, sink snapshots per step); stale-dependent
invalidation on hard contradictions (both stores); seeded Thompson
sampling opt-in in Rust (UCB1 default; Python parity carried).
Gate: Rust 635 passed, Python 188 passed.
- Session checkpoint/resume for orchestration (persist step history
  under job id); Thompson-sampling strategy selection behind config,
  compared against UCB1 on telemetry replay.

### Wave 4 — evaluation expansion
**Status (2026-12-22): Done (core).** Negative-controls dataset
(5 tasks) + `--seeds` multi-seed Config C with CIs and
false-verification accounting; live run 5/5, 0/10 false verifications.
The controls immediately found a real bug — Rust naturals witness
shrinking could leave the domain (n=−1) — fixed with a regression
test. Held-out template split and component ablations remain
carried items (evidence-first: the harness now exists to run them).
- Multi-seed benchmark runs with CIs; negative controls (false
  conjectures that must be refuted; invalid inputs); held-out split
  generated from templates disjoint from `public_core`; ablation of
  Wave-1 components.

### Wave 5 — workbench evidence views
**Status (2026-12-22): Done (core), workbench views carried.** Python
Thompson parity landed (seeded splitmix64/Beta, orchestrator wiring);
differential scoring-parity case added; version drift closed
(manifests 0.2.0, verified via `--version`); FINAL_REPORT/LIMITATIONS
counts synced. Gate: Rust 636, Python 192 passed (4 honest skips).
Workbench evidence views move to Wave 6.
- Surface proof-attempt artifacts, exact-invariant derivation records,
  and representation-graph depth provenance in existing views
  (functionality over decoration).

Dependencies: 1→(Python parity in W2 differential harness);
3 depends on existing sealed-artifact gate (no verifier weakening);
4 independent; 2 independent.

---

## 4. Performance opportunities (profile-first)
- Lean process startup dominates verification (~1–3 s/run); batch
  tactic attempts reuse one audit source per tactic (bounded ≤3).
- `cargo test` one suite (lean integration, 21 tests) took 129 s of
  the 625-test baseline — parallel Lean concurrency already capped;
  leave unless profiling says otherwise.
- Knowledge FTS5 pushdown exists; remaining O(N) scans noted in
  ledger ARCH-12 — revisit with query counts, not guesses.

## 5. Evaluation strategy
Multi-seed, held-out, negative controls, false-verification rate as a
first-class metric (must stay 0), time-to-solution distributions.
Never tune to the 40-task set alone.

## 6. Correctness invariants (non-negotiable)
No VERIFIED without kernel artifact; no EXPERIMENTAL→CANDIDATE
promotion by learning; transformations carry relation type +
holding conditions; exact methods preferred, sampling labelled.

## 7. Build environment (verified)
Default MSVC `cargo` fails on this host (no VS Build Tools).
Working recipe: PATH += `C:\tools\mingw64\bin`, then
`cargo +stable-x86_64-pc-windows-gnu …` from `rust/`.
CI (GitHub windows runners) has MSVC and is unaffected.
Documented here so future waves do not rediscover it.

## 8. Acceptance criteria (programme level)
- 0 unresolved Critical/High in ledger, independently re-audited.
- Full gates green after final edit: cargo fmt/clippy/test, pytest,
  ruff, frontend typecheck/test/build, Lean-backed tests.
- Each new capability: derivation record + tests + honest limitations.
- Atomic commits; no history rewrite; no push without explicit say-so
  beyond the already-published `main` (push only when user asks).
