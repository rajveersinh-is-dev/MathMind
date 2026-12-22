# MathMind Development Log (`docs/DEVELOPMENT_LOG.md`)

Chronological engineering log documenting the design, implementation, and verification of **MathMind** across all project milestones and review waves.

---

## Stage 1 — Host Environment Probe & Technical Specification (`SPEC.md`)
- Audited host environment on Windows:
  - Python `3.15.2` managed via `uv`, with verified wheel compatibility for `sympy==1.14.0`, `numpy==2.5.5`, `scipy==1.18.1`, `networkx==3.7`, `fastapi==0.168.1`, `uvicorn==0.57.0`, `pydantic==2.14.4`, `sqlalchemy==2.1.10`, `mcp==2.3.0`, `pytest==9.2.0`, and `httpx==0.29.0`.
  - Node.js `v26.14.0` and `npm 11.21.3` verified for Vite + React + TypeScript + Vitest.
  - Lean 4 `4.37.0` and Lake `5.0.0` verified at `C:\Users\davea\.elan\bin`; confirmed standalone core/`Init` theorem compilation without Mathlib pre-cached.
  - Verified `mcp==2.3.0` server API (`MCPServer` from `mcp.server.mcpserver`).
- Authored `SPEC.md` freezing core DTO schemas, epistemic tiers, 11 operator input contracts, REST routes, MCP tools/resources, and milestone file ownership.

---

## Milestone M1 — Foundation, Core, Sandbox, Persistent Knowledge & Lean 4 Backend
- Created `pyproject.toml`, `uv.lock`, `.python-version`, `.env.example`, and `.gitignore`.
- Implemented `backend/mathmind/core/`:
  - `enums.py`: `VerificationStatus` (`VERIFIED`, `CANDIDATE`, `EXPERIMENTAL`, `REFUTED`, `INCONCLUSIVE`, `ERROR`) and `KnowledgeTier` (`VERIFIED_KNOWLEDGE`, `CANDIDATE_KNOWLEDGE`, `EXPERIMENTAL_EVIDENCE`, `REJECTED_OR_INVALID_RESULTS`) with strict compatibility mapping `TIER_ALLOWED_STATUSES`.
  - `errors.py`: Domain exception hierarchy including `TierPromotionError` (`422`), `UnsupportedNotationError` (`400`), `SandboxViolationError` (`400`), `BudgetExceededError` (`408`), `CancelledError` (`409`), `DuplicateKnowledgeError` (`409`), `KnowledgeNotFoundError` (`404`), `VerificationError` (`422`).
  - `schemas.py`: Frozen Pydantic v2 DTOs for `OperatorOutput`, all 11 operator input schemas, `ReproducibilityMetadata`, `ResourceBudget`, `KnowledgeCreateRequest`, `VerificationArtifactDTO`, and `OrchestrateResponse`.
  - `sandbox.py`: Two-level restricted execution boundary — Level 1 AST + post-parse SymPy structural guard (`MAX_AST_DEPTH=32`, `MAX_AST_NODES=256`, `MAX_EXPONENT_MAGNITUDE=1000`, `MAX_SYMPY_OPS=512`), and Level 2 isolated `python -I -S` subprocess with stripped `__builtins__`, scrubbed env, Win32 Job Object limits, wall-time cap, and output byte cap (`262144`).
  - `worker_runner.py`: Dedicated worker-subprocess executor with pure-ctypes `Win32JobObject` (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, `ProcessMemoryLimit`) and 50ms `CancellationToken` polling.
  - `registries.py`: Protocol-based `ServiceRegistry` decoupling `api/**` from `benchmarks/**` and `demos/**`.
- Implemented `backend/mathmind/knowledge/`:
  - `migrations/001_initial.sql`, `db.py` (WAL mode, foreign keys, `busy_timeout=5000`, idempotent SQL migrations, orphan job recovery), `models.py`, `similarity.py` (SHA-256 fingerprint, cosine feature similarity, AST token Jaccard), and `repository.py` (strict anti-conflation enforcement, deduplication, versioning, dependency DAG traversal, checksummed export + Lean-reverified import).
- Implemented `backend/mathmind/verification/lean_backend.py` and `lean_workspace/`:
  - Standalone Lean 4 workspace (`MathMindLean`).
  - 4-stage verification pipeline: (1) comment-aware lexical scan for `sorry`/`admit`/`axiom`/metaprogramming/unauthorized imports, (2) Lean kernel compilation, (3) unconditional `#print axioms` audit, (4) `#check @<theorem_name>` elaborated signature comparison.

---

## Milestone M2 — Computational Reasoning Engines A–D
- `engines/structure.py` (Module A): Multi-domain parser (`expression`, `equation`, `sequence`, `recurrence`, `matrix`, `graph`, `set_relation`, `combinatorics`), AST tree & dependency DAG builder, operation histogram, symmetry group generators, SHA-256 structural fingerprint, and numerically pre-checked symbolic equivalence comparison.
- `engines/representation.py` (Module B): Algebraic normalizations, variable changes, optimization stationary-point / Hessian classification, companion matrices, rational generating functions, graph Laplacian/complement, symmetric elementary basis (`symmetrize`), and NetworkX `RepresentationGraph` with typed edges (`EQUIVALENT`, `IMPLIES`, `APPROXIMATION`) and fingerprint cycle avoidance.
- `engines/invariant.py` (Module C): Linear nullspace (`c^T (x_{t+1}-x_t) = 0`), degree-2/3 polynomial Vandermonde nullspace, modular congruences, matrix spectral/characteristic invariants, graph degree-parity/component/bipartiteness invariants, counterexample probing, and Lean-4-exportable skeletons (`CANDIDATE`/`EXPERIMENTAL`).
- `engines/analogy.py` (Module D): Structural signature extraction (1-WL graph color hash, eigenvalue spectra, algebraic operation axioms, recurrence order/roots), alignment classification (`EXACT_ISOMORPHISM` through `SUPERFICIAL_RESEMBLANCE`), and target-domain claim validation.

---

## Milestone M3 — Computational Reasoning Engines E–H
- `engines/recursion.py` (Module E): Exact rational Hankel matrix RREF & Berlekamp–Massey linear recurrence detection, finite-difference tables, rational generating functions, SymPy `rsolve` closed forms, fixed-point contraction diagnostics, matrix block-diagonal/Kronecker self-similarity, and well-founded base-case verification.
- `engines/counterexample.py` (Module F): Four-stage conjecture attack (boundary/degenerate cases, seeded sweeps, bounded exhaustive search, symbolic difference solving), witness minimization without mutating original conjecture, and evidence-backed weakest domain restriction suggestions.
- `engines/abstraction.py` (Module G): Explicit axiom verification across algebraic/relational/metric/topological hierarchies (`Magma` through `Field`, `Poset`, `Lattice`, `Relation`, `UndirectedGraph`, `MetricSpace`, `FiniteTopologicalSpace`), preserved/lost property tracking, concrete back-transfer, and counterexample-driven refinement.
- `engines/experiment.py` (Module H): Reproducible seeded (`PCG64`) symbolic sweeps, numerical evaluations, Monte Carlo trials, bounded exhaustive checks, and asymptotic scaling regressions ($O(1)$ through $O(2^n)$ with $R^2$), executing untrusted predicates via Level 2 sandbox.

---

## Milestone M4 — 11 Standardized Operators, Job Manager & Adaptive Orchestrator
- Implemented `backend/mathmind/operators/`:
  - `_workers.py`, `registry.py`: All 11 typed operators wrapped for budgeted subprocess execution and SQLite telemetry recording.
  - `lemma_generator.py` (Operator 10): Deterministic non-LLM structural goal decomposition with topological ordering, knowledge-memory lookup, and Lean-4 skeletons.
  - `path_ranker.py` (Operator 11): Deterministic 1–3 step reasoning path ranker combining `DOMAIN_COMPATIBILITY`, `LearningLayer` telemetry, `PRODUCER_CONSUMER_SYNERGY`, and cost penalties.
  - `job_manager.py`: Async job tracking in SQLite with cooperative `CancellationToken` and Win32 Job Object process-tree termination.
- Implemented `backend/mathmind/orchestrator/`:
  - `classifier.py`: Deterministic 7-class problem classifier.
  - `learning.py`: Interpretable UCB1 + domain-fit + cost scoring backed exclusively by real `operator_executions` rows in SQLite.
  - `engine.py`: Multi-step adaptive orchestrator propagating discovered invariants, counterexamples, domain restrictions, closed forms, and abstractions across steps with itemized `ScoreFactor` rationales.

---

## Milestone M5 — FastAPI REST API, MCP 2.3.0 Server & Agent Integration Examples
- Implemented `backend/mathmind/api/` (`app.py`, `dependencies.py`, `routes/*.py`) exposing health, metrics, operators, orchestrator, jobs, knowledge CRUD/search/DAG/export/import, Lean 4 verification, experiments, and lazy protocol-backed benchmark/demo endpoints.
- Implemented `backend/mathmind/mcp/server.py` (`MCPServer("mathmind")`) exposing all 11 operators + orchestrator + knowledge + Lean verification + job tools and 2 read-only resources over `stdio`, `streamable-http`, and `sse`.
- Created and verified integration examples in `examples/{opencode,antigravity,python_agent,generic_mcp_client}/` and updated `counterexample.py` for natural `is prime|even|odd` predicate normalization.

---

## Milestone M6 — Frontend Application (10 Views)
- Built React 19 + TypeScript + Vite + Vitest frontend in `frontend/` implementing all 10 required views (`Dashboard`, `Problem Explorer`, `Invariant Explorer`, `Analogy Explorer`, `Conjecture Laboratory`, `Experiment Laboratory`, `Knowledge Graph`, `Agent Playground`, `Verification Center`, `Benchmark Center`) with typed API client (`src/api/client.ts`), accessible ARIA navigation, inline SVG visualizations (`SvgCharts.tsx`), and component/flow tests.

---

## Milestone M7 — Benchmarks, 5 Live Demos, CI, Scripts & Documentation
- **M7a (`benchmarks/**`)**: Non-leaking knowledge seed, `public_core` and `synthetic_heldout` datasets, deterministic Config (A)/(B)/(C) agents, Module B/C/D/F/G ablations, and failure-analysis runner.
- **M7b (`demos/**`)**: Five live executable end-to-end demonstrations (`demo_01_invariant_discovery` through `demo_05_multi_operator_lean_verification`) plus `run_all_demos.py` and lazy `DemoRegistry`.
- **M7c (`scripts/**`, `.github/**`, `docs/**`, root docs)**: GitHub Actions CI workflow (`.github/workflows/ci.yml`), PowerShell 5.1 dev/clean-room/commit scripts (`scripts/`), verified citations (`docs/REFERENCES.md`), engineering logs (`docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`), and comprehensive system documentation.

---

## Milestone M8 — Test Suites & Clean-Room Audit
- Test suites across `tests/{unit,regression,mathematical,integration,api,mcp,e2e}` pass locally (66 backend tests at the time of the release audit).
- **Clean-Room Verification Repair (`ISS-006`)**: Fixed PowerShell 5.1 HTTP 422 error-body parsing in `scripts/clean_room_verify.ps1` to read `$_.ErrorDetails.Message` before falling back to `StreamReader`, then verified Steps 1–10 end-to-end.
- **Pipe-drain regression (`ISS-007`)**: Concurrent `_PipeDrainer` threads in `core/worker_runner.py` and the Level-2 sandbox prevent >4 KB child output from deadlocking the parent; pinned by `tests/regression/test_regressions.py::test_regression_iss007_*`.

---

## Wave 1 — Independent Review Cycle (2026-12-19)
Five independent reviews were executed against the pre-repair tree; all reports live in `docs/reviews/` and every finding is registered in `docs/ISSUE_LEDGER.md` §3.

| Review | Report | Critical | High | Medium | Low | Verdict |
| :--- | :--- | ---: | ---: | ---: | ---: | :--- |
| Architect | `wave1_architect.md` | 1 | 7 | 13 | 5 | Structural weaknesses; trust-boundary hole in import |
| Mathematical A–D | `wave1_math_a_d.md` | 3 | 10 | 28 | 17 | Misclassified verdicts and a `sympify` RCE |
| Mathematical E–H & Lean | `wave1_math_e_h.md` | 2 | 6 | 13 | 15 | Confirmed Lean audit bypass and `#eval` code execution |
| Adversarial Security | `wave1_adversarial.md` | 6 | 3 | 7 | 6 | **FAIL** — Level-2 escape, Lean RCE, anti-conflation breach |
| Release & Benchmark | `wave1_release.md` | 0 | 7 | 16 | 8 | **NOT RELEASE-READY** |

Every Critical finding had a live reproduction. The release gate (two consecutive cycles with zero unresolved Critical/High) was not met.

---

## Wave 2 — Repair Pass
Wave 2 closed all Wave-1 Critical findings and a large set of High/Medium findings. Repairs are pinned by `tests/regression/test_wave2_repairs.py` (826 lines) and `tests/regression/test_regressions.py`.

**Security & trust boundary**
- `ISS-008` Level-2 sandbox hardened: no module objects in the child namespace, attribute access rejected outright, call targets restricted to whitelisted bare names, `str.format` field traversal rejected inside string literals, `ActiveProcessLimit=1` job object, base-interpreter selection on Windows.
- `ISS-009` `sp.sympify` removed from all user-string paths in `representation.py`, `experiment.py` and `abstraction.py` (sentinel-environment regression tests prove no payload executes).
- `ISS-010`/`ISS-011`/`ISS-012` Lean 4 verifier hardened: per-run sentinel with audit-tail parsing, exact fully-qualified axiom names, strict `theorem_name` regex, rejection of `#eval`/`#print`/`#check`/`run_cmd`/`initialize`/unsound declarations, guillemet/raw-string/char-aware masking, newline-split import detection, declared-name pre-check, Lean `#check_failure` provenance probe, and Win32 Job Object containment with a 262144-byte output cap and process-tree kill.
- `ISS-013`/`ISS-014` Anti-conflation: imported bundle artifacts are never trusted; `VERIFIED_KNOWLEDGE` imports are re-verified locally against their statement and downgraded on failure; artifacts must have a clean exit, standard axioms only, no item-binding conflict, and a statement matching the claim.
- `ISS-015` API body-size middleware enforces the 2 MiB request cap with HTTP 413 (`PAYLOAD_TOO_LARGE`) on declared and streamed bodies; validation errors no longer echo inputs.
- `ISS-016` Job ownership/heartbeat columns make startup reconciliation safe across API and MCP processes; cancellation tokens are persisted so a non-owning process can request cancellation.
- `ISS-017` Orchestrator normalizes domain hints per operator, removing the `integers`-domain crash.

**Engine correctness**
- `STR-01` (failed `simplify` no longer yields `REFUTED`), `STR-02` (50-digit evaluation), `STR-03` (genuine recurrence detection), `REP-02` (weighted graphs preserved), `REP-03` (complement is `IMPLIES`), `REP-04` (log positivity conditions), `INV-02` (recurrence window initial conditions), `ANA-01` (equal spectra no longer `EXACT_ISOMORPHISM`), `ANA-02` (support-only matching labelled partial correspondence), `ANA-03` (negated claims parsed), `ANA-04` (source validity and correspondence required), `REC-1` (floor arguments proven decreasing), `CEX-1` (zero-instance search is `INCONCLUSIVE`), `ABS-1`/`ABS-2` (unchecked statements are `INCONCLUSIVE`), `EXP-4`/`ARCH-11` (`min` budget cap).
- `ARCH-04` memory default raised to 1024 MB; `ARCH-05` job semaphore; `ARCH-06` guaranteed terminal job states; `ARCH-08` cross-process cancellation; `ARCH-18` format-field guard.

**Release engineering**
- `H-01` Ruff import ordering in `examples/` fixed (verified: `ruff check examples` → "All checks passed!").
- `H-02` Benchmark Lean tasks synthesized from statements instead of shipping complete proofs.
- `H-03` Ablation short-circuit removed; ablations run the real orchestration loop with operators filtered.
- `ISS-019` (new) The full suite now reports **122 passed, 1 failed**: `tests/unit/test_schemas_and_enums.py::test_resource_budget_defaults_and_bounds` still asserts the old `max_memory_mb == 512` default instead of 1024. The test file is outside the documentation wave's scope and the assertion remains to be updated.

---

## Wave 3 — Documentation & Release Engineering (this wave)
Scope: `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`, `SECURITY.md`, `LIMITATIONS.md`, `.github/workflows/ci.yml`, and a new `LICENSE`.

- **Issue ledger**: Recorded all 173 Wave-1 findings (12 Critical, 33 High, 77 Medium, 51 Low across five reviews, with cross-review overlap) with per-finding dispositions, added `ISS-007`–`ISS-019` (including the pipe-drain fix and the one open stale test), and documented the review-cycle status.
- **Security model**: Rewrote `SECURITY.md` from the implemented code: hardened Level-2 capability allowlist (no module objects, attribute access banned, format-field guard), worker containment, Lean 4 sentinel/provenance audit and process containment, artifact/claim binding, integrity-only bundle checksums, loopback trust model with no authentication, and the 2 MiB API body limit.
- **Limitations**: Synchronized `LIMITATIONS.md` with the same controls and their residual risks (same-user children, Win32-only memory caps, no Lean cancellation token, textual statement matching, toolchain drift, the open test failure, and the unmet release gate).
- **CI**: `.github/workflows/ci.yml` now installs Python 3.15 to match `.python-version`, uses `uv sync --frozen --dev`, and documents Lean 4 behavior honestly: `backend-tests` skips Lean-dependent tests, while the `lean-verification` job builds the workspace and now runs the Lean-backed pytest modules with a real elan toolchain.
- **License**: Added the MIT `LICENSE`. Dependency licenses were checked against the resolved environment (`pyproject.toml`/`uv.lock` closure): MIT, BSD-2/3-Clause, Apache-2.0, PSF-2.0, MPL-2.0 (certifi), 0BSD/Zlib/CC0 (numpy components) and MIT-0 (cffi) — all permissive; no copyleft obligation applies to MathMind's own code.

**Verification evidence (2026-12-19):**
- `.venv\Scripts\python.exe -m pytest tests/ -q --tb=short` → **122 passed, 1 failed** in 125.66 s (the `ISS-019` stale assertion).
- `.venv\Scripts\ruff.exe check examples` → **All checks passed!**

**Release gate at the end of Wave 3: NOT MET.** Zero Critical findings remained open, but High-severity items (`ARCH-03`, `ARCH-07`/`W1-07` partial, `INV-01`, `W1-09`, `H-05`, `H-06`, `ISS-019`) remained, and a second complete independent review-and-regression cycle had not yet been executed. See `docs/ISSUE_LEDGER.md` §4.

---

## Wave 4 — Second Repair Pass
Wave 4 closed the remaining High-severity items carried out of Wave 3.

- **ARCH-04** `ResourceBudget.max_memory_mb` default is 1024 MB (bounds 32–2048), comfortably above the ~479 MB baseline import footprint.
- **ARCH-08** Cross-process cancellation is real: `CancellationToken` is bound to the persisted job row (`job_id` + `session_factory`), polls `jobs.status` every 50 ms, and treats a `CANCELLED` row written by another API/MCP process as cancellation. `JobManager.cancel_job` persists the row even when the caller does not own the in-memory token.
- **W1-09** Optional bearer authentication via `MATHMIND_API_TOKEN`: `BearerTokenAuthMiddleware` requires `Authorization: Bearer <token>` on `/api/v1/*` (`/api/v1/health` and `OPTIONS` exempt) with constant-time comparison and `401 UNAUTHORIZED` otherwise; a non-loopback bind without a token logs a startup warning. Documented in `.env.example` and `API_REFERENCE.md`.
- **ARCH-03** Per-operator subprocess startup is retained as the isolation boundary for untrusted operator input; `in_process` execution mode remains available for latency-sensitive trusted workloads. Closed as an accepted design trade-off rather than a worker-pool rewrite.

---

## Wave 5 — Test & Documentation Sync
- `ISS-019` closed: `tests/unit/test_schemas_and_enums.py` asserts `ResourceBudget.max_memory_mb == 1024`.
- `tests/regression/test_wave2_repairs.py` gained regressions for `ARCH-08` (a `CANCELLED` row written through a second engine/process is observed by the owner's token; a non-owning `JobManager.cancel_job` persists the row) and `W1-09` (401 without / wrong / malformed bearer token, 200 with the token, `/health` and `/api/v1/health` exempt, loopback-without-token still open).
- `API_REFERENCE.md` synchronized: 1024 MB budget example and bearer-auth documentation.

**Verification evidence (2026-12-19):**
- `uv run pytest -q` → **111 passed** in 131.22 s.
- `uv run ruff check backend tests benchmarks demos examples` → **All checks passed!**

---

## Wave 6 — Cycle-2 Repair Pass (2026-12-19)
Wave 6 repaired the Critical/High findings from the Cycle-2 independent reviews (`docs/reviews/cycle2_tech_review.md`, `docs/reviews/cycle2_release_review.md`).

- **C2T-01 (Critical, RCE)**: `abstraction._to_sympy_scalar` rejects nested list/tuple/dict/set distance-matrix entries outright instead of handing them to `sp.sympify`; scalar branches convert without evaluation and strings still go through `parse_safe_expression`. `counterexample._shrink_candidates` applies the same container rejection.
- **C2T-02 (Critical, Lean audit)**: notation commands (`notation`, `notation3`, `infix`, `infixl`, `infixr`, `prefix`, `postfix`) and parser/pretty-printer/elaborator attribute registrations (`pp_*`, `app_unexpander`, `delab`, `*_elab`, `*parser`) are rejected; `expected_statement` is elaborated in a clean context containing only the source's imports with `pp.notation false`, and core-syntax prints are compared. The notation-enabled comparison remains only as a fallback.
- **C2T-03 (Critical, anti-conflation)**: artifact-to-claim binding no longer accepts `canonical_form` as an alternative to `statement_text`; `canonical_form` is a display alias and is never authoritative.
- **C2T-04 (High, Lean admission control)**: a process-wide `BoundedSemaphore` (`MATHMIND_MAX_CONCURRENT_LEAN`, default 4) caps simultaneous Lean runs, and a `CancellationToken` is polled every 50 ms while waiting for a slot and while Lean runs (the process tree is terminated on cancellation).
- **C2T-05 (High, network exposure)**: `enforce_bind_security` fails closed for non-loopback binds on REST and MCP HTTP/SSE unless `MATHMIND_API_TOKEN` is set or `MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1` is explicitly set; MCP HTTP/SSE now supports bearer authentication through the MCP `AuthSettings`/`token_verifier` API with constant-time comparison; MCP `stdio` stays local trust.
- **INV-01**: multi-branch recurrences raise `UnsupportedNotationError` before any `solutions[0]` selection; the ledger disposition was reconciled.
- **Regression coverage**: the Cycle-2 section of `tests/regression/test_wave2_repairs.py` pins `C2T-01`–`C2T-05`.
- **C2-H-01–C2-H-05**: closed through the above repairs plus the `ISS-019` assertion fix, the existing `FINAL_REPORT.md`, and the accepted `ARCH-03` trade-off.
- **H-05** (Git repository/commit history) remains open as the final release step.

---

## Wave 7 — Documentation & Ledger Sync (this wave)
Scope: `BENCHMARKS.md`, `SECURITY.md`, `LIMITATIONS.md`, `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`.

- `BENCHMARKS.md` re-synchronized with `benchmarks/results/latest_report.json` (`rep_5c8d01e28044`, created `2026-12-19T14:08:52.685087+00:00`): report identity, every latency cell, Lean task durations, and the Config C `in_process` execution-mode disclosure (the report records `environment.sandboxed = false`; `in_process` is not a security boundary). No benchmark was run in this wave and `latest_report.json` was not modified.
- `SECURITY.md` updated for the Cycle-2 repairs: fail-closed remote binds and bearer auth for REST and MCP HTTP/SSE, Lean notation/attribute deny-list, clean-context statement elaboration, Lean concurrency cap and cancellation token, plus the residuals at the time (textual statement comparison remains; request-scoped cancellation on the synchronous verify routes and `Host`/`Origin` validation were later repaired in Wave 13).
- `LIMITATIONS.md` synchronized with the same controls and residuals; the `ISS-019` test failure and release-gate items were refreshed (only `H-05` Git commit/push remained at the time; superseded by Cycle 3, see Wave 9).
- `docs/ISSUE_LEDGER.md`: added the Cycle-2 register (§3.6), marked `INV-01`, `C2T-01`–`C2T-05` and `C2-H-01`–`C2-H-05` Resolved, updated the carried Wave-1 rows, and recorded the Wave 6/7 cycle status.
- `docs/DEVELOPMENT_LOG.md`: this entry.

**Verification evidence (2026-12-19, documentation wave):**
- `.venv\Scripts\python.exe -m pytest tests/unit/test_schemas_and_enums.py -q --no-header -p no:cacheprovider` → **4 passed in 0.33 s** (confirms the `ISS-019`/`C2-H-01` assertion is fixed).
- Documentation-only change: the Wave 7 edits touched only the five documentation files; no source, test, or benchmark artifact was modified, and `benchmarks/results/latest_report.json` (`rep_5c8d01e28044`) was read, not regenerated.

---

## Wave 9 — Cycle-3 Documentation Sync

Scope: `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`, `FINAL_REPORT.md`.

**Cycle 3 independent reviews (2026-12-19).**
- Technical review (Architect · Mathematical Researcher · Adversarial Security, `docs/reviews/cycle3_tech_review.md`): **FAIL** with 2 Critical (`C3T-01`, which reopens `C2T-02`, and `C3T-02`), 5 Medium (`C3T-03`–`C3T-07`) and 1 Low (`C3T-08`). Both Criticals are Lean-audit bypasses that stored a false statement as `VERIFIED_KNOWLEDGE`.
- Release & Benchmark audit (`cycle3_release_review.md`): **PASS on artifact integrity**, 0 Critical, 0 new High, 7 Medium (`C3-R-M-01`–`07`), 6 Low (`C3-R-L-01`–`06`); overall **NOT RELEASE-READY**.
- Independent test run (`cycle3_test_run.md`): **PASS** — 140 backend tests, Ruff, frontend typecheck, 15 Vitest tests, production build.

**Wave 9 dispositions (recorded in `docs/ISSUE_LEDGER.md` §3.7).**
- Resolved by documentation: `C3T-08` (gate status and `C2T-02` disposition corrected), `C3-R-M-01` (§4 headings renamed to waves; gate restated), `C3-R-M-02` (`FINAL_REPORT.md` §8.6 corrected) and `C3-R-M-04` (140 passed recorded). The 140 figure was superseded by the Cycle 4 run: `152 passed` (see Wave 11).
- Open at the time: `C3T-01`, `C3T-02`, `C3T-07` (Lean audit; verified un-repaired in the tree then: `pp.explicit false` at `lean_backend.py:905,1097`, last-match axiom parse at `:501-519`, no `debug.skipKernelTC`/`unsafeCast` rejection; all three resolved in Wave 10), plus `C3-R-M-03`, `C3-R-M-05`, `C3-R-M-06` and `C3-R-M-07` (carried).

**Verification evidence (2026-12-19):**
- `.venv\Scripts\python.exe -m pytest tests\ -q -p no:cacheprovider --tb=short` → **140 passed** in 134.50 s (superseded by the Cycle 4 run: `152 passed`, see Wave 11).
- Cycle 3 corroboration: 140 passed in 237.75 s (`cycle3_test_run.md`), 140 passed in 162.05 s (release audit), 140 passed in 149.87 s (technical review). All superseded by the Cycle 4 runs: `152 passed` in 171.26 s, 164.82 s and 175.51 s (see Wave 11).
- Documentation-only change: only the three files in scope were modified; no source, test or benchmark artifact was changed.

**Release gate at the end of Wave 9: NOT MET.** The open Critical Lean-audit findings had to be repaired; two consecutive clean independent cycles (Cycle 4 and Cycle 5) and Git commit/push (`H-05`) were still required before release.

---

## Wave 10 — Cycle-3 Lean-Audit Repair & Documentation Sync

Scope: `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`, `LIMITATIONS.md`, `FINAL_REPORT.md`.

**Lean-audit repair** (`backend/mathmind/verification/lean_backend.py`, verified by inspection of the current tree):
- **`C3T-01`** (Critical, reopened `C2T-02`): the audit epilogue and `_clean_statement_check_source` now set `pp.explicit true` together with `pp.proofs true` and `pp.universes true` (the core print keeps `pp.notation false`). Hidden implicit arguments are therefore printed, so the true `Fin 1` theorem `(0 : Fin 1) = 1` no longer prints identically to the false Nat claim `0 = 1`.
- **`C3T-02`** (Critical, axiom-list spoof): the single `#print axioms` command is enclosed between per-run `#check ("__mathmind_axioms_begin_<uuid>__" : String)` and `__mathmind_axioms_end_<uuid>__` sentinels. `_axioms_output_segment` returns only the text between them and `_parse_axioms_output` matches the exact fully-qualified theorem name on a whole line, so text printed by the theorem-type `#check`s (or embedded in the type) can never supply a fake axiom line.
- **`C3T-07`** (Medium, Stage-1 deny-list): `debug.skipKernelTC`, `unsafeCast` and `lcProof` are now forbidden keywords in `scan_forbidden_constructs`.

**Documentation sync**
- `docs/ISSUE_LEDGER.md`: the §3.7 rows for `C3T-01`, `C3T-02` and `C3T-07` are marked Resolved (W10), the `C2T-02` Cycle-2 row is updated, and the gate status plus a Wave 10 status entry are recorded.
- `LIMITATIONS.md` item 14: restated to show the Cycle-3 Lean-audit findings resolved, with Cycle 4/Cycle 5 and `H-05` remaining.
- `FINAL_REPORT.md`: release status, Cycle-3 review record, remaining limitations and release instructions synchronized.

**Verification evidence (2026-12-19):**
- `.venv\Scripts\python.exe -B -m pytest tests/unit/test_lean_precheck.py tests/integration/test_lean_verification.py -q -p no:cacheprovider` → **18 passed** in 7.09 s.
- Replayed Cycle-3 payloads against `verify_lean_code`: the `Fin 1` statement spoof returns `verified=False`, `statement_matched=False` (it previously verified as `0 = 1`); the axiom-list spoof returns `verified=False` with Stage-1 rejections `unsafeCast`, `set_option`, `debug.skipKernelTC`.
- Documentation-only change: the four files in scope were modified; no source, test or benchmark artifact was changed during the sync.

**Release gate at the end of Wave 10: NOT MET.** No Critical or High finding remains open from Cycle 3; the gate still requires two consecutive clean independent cycles (Cycle 4 and Cycle 5), and Git commit/push (`H-05`) is the final release step.

---

## Wave 11 — Cycle 4 Documentation Sync

Scope: `FINAL_REPORT.md`, `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`.

**Cycle 4 independent reviews (2026-12-19).**
- Technical review (`docs/reviews/cycle4_tech_review.md`): **PASS on the Critical/High gate** — 0 Critical, 0 High. Every re-tested Wave-1/Cycle-2/Cycle-3 Critical/High is closed, including `C3T-01`, `C3T-02` and `C3T-07`. New: 1 Medium (`C4T-01`), 2 Low (`C4T-02`, `C4T-03`); 8 carried Mediums re-confirmed. Full suite: `152 passed in 164.82s`.
- Release & Benchmark audit (`cycle4_release_review.md`): **PASS on artifact integrity** — 0 Critical, 0 new High, 1 Medium (`C4-R-M-01`), 4 Low (`C4-R-L-01`–`04`); `H-05` remains the single known open High, deferred by the brief. Overall **NOT RELEASE-READY**. Backend suite: `152 passed` in 175.51 s.
- Independent test run (`cycle4_test_run.md`): **PASS** — 152 backend tests in 171.26 s, Ruff, frontend typecheck, 15 Vitest tests and the production build.

**Wave 11 dispositions (recorded in `docs/ISSUE_LEDGER.md` §4).**
- `C4-R-M-01` (stale full-suite evidence, recurrence of `C3-R-M-04`) fixed: every current-state `140 passed` citation is updated to `152 passed`, citing `cycle4_test_run.md` (171.26 s) plus the 164.82 s (technical review) and 175.51 s (release audit) corroborations. Historical Wave-9 entries keep the 140 figure and are marked superseded.
- Cycle 4 recorded as the first of the two required consecutive clean cycles.

**Verification evidence (2026-12-19):**
- Cycle 4 full-suite runs: `152 passed` in 171.26 s (`cycle4_test_run.md`), 164.82 s (`cycle4_tech_review.md`) and 175.51 s (`cycle4_release_review.md`).
- Documentation-only change: only the three files in scope were modified; no source, test or benchmark artifact was changed.

**Release gate at the end of Wave 11: NOT MET** (by design). Cycle 4 passed with 0 Critical and 0 new High; the remaining steps are Cycle 5 (the second consecutive clean review) and Git commit/push (`H-05`).

---

## Wave 12 — Cycle 5 Documentation Sync & Final Release Provenance (2026-12-19)

Scope: `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`, `FINAL_REPORT.md`, `LIMITATIONS.md`.

**Cycle 5 independent reviews (2026-12-19).**
- Technical review (`docs/reviews/cycle5_tech_review.md`): **PASS on the Critical/High gate** — 0 Critical, 0 High. All re-tested Wave-1/Cycle-2/Cycle-3/Cycle-4 Critical/High findings are closed; `C3T-01`, `C3T-02` and `C3T-07` were replayed and remain fixed. New: 4 Medium (`C5T-01`, `C5T-05`, `C5T-06`, `C5T-07`), 9 Low (`C5T-02`–`C5T-04`, `C5T-08`–`C5T-13`); 11 carried Mediums and 2 carried Lows re-confirmed. Full suite: `152 passed in 171.20s`; Ruff clean.
- Release & Benchmark audit (`cycle5_release_review.md`): **PASS on artifact integrity** — 0 Critical, 0 new High, 0 new Medium, 0 new Low; `C4-R-M-01` verified resolved. `H-05` was the only known open High at review time. Backend suite: `152 passed in 169.76s`; lockfile check, frontend typecheck and 15 Vitest tests pass.
- Independent test run (`cycle5_test_run.md`): **PASS** — 152 backend tests in 172.15 s, Ruff clean, frontend typecheck, 15 Vitest tests and the production build (46 modules).

**Two consecutive clean cycles complete.** Cycle 4 was the first clean cycle and Cycle 5 the second; the project's two-cycle release-gate requirement (0 unresolved Critical/High across two consecutive independent review-and-regression cycles) is satisfied.

**Git provenance and host limitation.**
- The local Git repository is initialized with atomic milestone commits M1–M9, closing `H-05` locally.
- Remote GitHub push was not possible from this host at the time: the `gh` CLI was not installed, `GITHUB_TOKEN`/`GH_TOKEN` were absent, and no remote URL was configured. It was documented as an honest host limitation rather than a project defect. **(Superseded by Wave 13: the repository is now published at `https://github.com/rajveersinh-is-dev/MathMind`.)**

**Verification evidence (2026-12-19):**
- Cycle 5 full-suite runs: `152 passed` in 172.15 s (`cycle5_test_run.md`), 171.20 s (`cycle5_tech_review.md`) and 169.76 s (`cycle5_release_review.md`).
- Frontend (`cycle5_test_run.md`): typecheck PASS; 15 Vitest tests in 4 files PASS; production build PASS (46 modules).
- Documentation-only change: only the four files in scope were modified; no source, test or benchmark artifact was changed.

**Release gate at the end of Wave 12: MET** for the two-cycle requirement; remote publication was still a documented host limitation at that point.

---

## Wave 13 — Mathlib Enablement, Agent-Integration Packaging, Medium/Low Repair & GitHub Publication (2026-12-19)

Scope of this documentation sync: `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`, `SECURITY.md`, `LIMITATIONS.md`, `FINAL_REPORT.md`.

**Mathlib enablement.**
- Mathlib is installed in `lean_workspace/.lake/packages/mathlib` and required from `lean_workspace/lakefile.toml` (`[[require]] name = "mathlib", scope = "leanprover-community"`). The workspace toolchain is `leanprover/lean4:v4.38.0-rc2`.
- `core/reproducibility.py::probe_mathmind_versions` now reports `mathlib_available=True` on this host, and `/health` exposes the same honest probe.
- `verification/lean_backend.py` accepts `Mathlib.Data`, `Mathlib.Algebra`, `Mathlib.NumberTheory` and `Mathlib.Logic` imports only while `probe_mathlib_available()` is true. `Mathlib.Tactic`, `Mathlib.Meta` and all other Mathlib roots remain blocked: they would let submitted source install tactics, macros and elaborators, defeating the Stage-1 audit.
- The checked-in benchmark report (`rep_5c8d01e28044`) was produced before this change and still records `mathlib_available: false` and Lean 4.37.1; it was not regenerated in this documentation wave.

**Agent integration (zero external API keys).**
- Claude Code plugin: `.claude-plugin/plugin.json` (name `mathmind`, version `0.1.0`, MIT, repository URL) with the companion skill `.claude-plugin/skills/mathmind/SKILL.md`, configured through `.mcp.json` to launch `uv run mathmind-mcp --transport stdio`.
- OpenCode skill: `.opencode/skills/mathmind/SKILL.md`, driving the same local stdio MCP server.
- Four guided MCP prompts are registered in `backend/mathmind/mcp/server.py`: `investigate_problem`, `discover_and_verify_invariant`, `refute_or_repair_conjecture`, `formalize_and_verify_lean4` (18 tools and 2 resources remain).
- No external API keys are needed: the engines, operators, orchestrator, Lean verifier and knowledge memory are deterministic and local.

**Cycle-5 Medium/Low repairs.**
Resolved in Wave 13: `C5T-01`–`C5T-13`, `C4T-01`, `C4T-02`, `C3T-03`–`C3T-06`, `C2T-07`, `C2T-09`, `C2T-10` (details and per-item evidence in `docs/ISSUE_LEDGER.md` §4, Wave 13). Representative repairs: inconclusive analogy claims are no longer labelled `REFUTED`; `canonical_form` is derived on verified items; `pow()` exponents are bounded; terminal job statuses cannot be overwritten by `cancel_job`; the experiment route raises 404 instead of returning an unrelated record; telemetry failures no longer fail successful operator runs; the synchronous verify paths receive a request-scoped cancellation token; request schemas have per-field bounds; loopback `Host`/`Origin` validation is installed; and live-owner jobs are no longer failed on heartbeat age alone.
Still open after Wave 13: `C2T-17`, `C4T-03`, `ARCH-09`, `ARCH-10`, `C3-R-M-03`, `C3-R-M-05`–`C3-R-M-07`, the Cycle-3 release Lows and other carried Medium/Low items.

**GitHub publication.**
- Repository created at `https://github.com/rajveersinh-is-dev/MathMind`; `origin` points there and the commits were pushed individually. `H-05` is closed.

**Verification note.**
- The `152 passed` Cycle 5 run is superseded: the suite now collects **165 tests**. Cycle 6 (2026-12-20) recorded `165 passed` in the technical review (382.58 s) and release audit (387.44 s), and `1 failed, 164 passed` in the independent test run (376.42 s) because of the timing-sensitive `test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks` regression (`C6-R-H-02`, see Wave 15). Ruff is clean; frontend typecheck/15 Vitest tests/build pass.

---

## Wave 15 — Cycle-6 Plugin & Documentation Sync (2026-12-20)

Scope: `.claude-plugin/plugin.json`, `SECURITY.md`, `LIMITATIONS.md`, `FINAL_REPORT.md`, `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`.

**Cycle 6 independent reviews (2026-12-20, on the Wave 13 tree).**
- Technical review (`docs/reviews/cycle6_tech_review.md`): **PASS on the Critical/High gate** — 0 Critical, 0 High. All 20 named probe groups were re-run (18 resolved, `C3T-06` and `C5T-13` partially resolved); new Low findings `C6T-01`–`C6T-09`. Full suite: `165 passed in 382.58s`; Ruff clean.
- Release & Benchmark audit (`cycle6_release_review.md`): 0 Critical, 2 new High (`C6-R-H-01` uncommitted/unpublished release artifacts, `C6-R-H-02` non-deterministic cancellation regression), 2 Medium (`C6-R-M-01` plugin skill not loaded, `C6-R-M-02` stale full-suite count) and 3 Low (`C6-R-L-01`–`03`). Zero-API-key requirement PASS; MCP surface 18 tools/4 prompts/2 resources PASS. Full suite: `165 passed in 387.44s`. Overall **NOT RELEASE-READY**.
- Independent test run (`cycle6_test_run.md`): backend suite **FAIL** — `1 failed, 164 passed` in 376.42 s (the timing-sensitive `test_c2t04_...`); Ruff, frontend typecheck, 15 Vitest tests, frontend build and both example verifiers PASS.

**Wave 15 dispositions.**
- `C6-R-M-01` (plugin did not load its bundled skill): `.claude-plugin/plugin.json` now declares `"skills": ["./.claude-plugin/skills"]`. `claude plugin validate .` (Claude Code 2.1.348) now lists `skills: mathmind:mathmind` under `Provides` and still returns `✔ Validation passed`; the pre-existing missing-icon warning is unchanged. The skill stays at `.claude-plugin/skills/mathmind/SKILL.md` so `examples/claude_code/verify_claude_code.py` (out of scope this wave) keeps working.
- `C6-R-M-02` (stale full-suite count): current-state figures updated to **165** across `FINAL_REPORT.md`, `LIMITATIONS.md`, `docs/ISSUE_LEDGER.md` and this log, citing the Cycle-6 technical review (382.58 s), release audit (387.44 s) and test run (`1 failed, 164 passed`, 376.42 s). The 140 and 152 figures are kept only as marked history.
- `C6T-01` (Mathlib import-policy documentation): `SECURITY.md` and `LIMITATIONS.md` now state that rejecting `Mathlib.Tactic`/`Meta` is a lexical import filter, not a tactic-closure boundary; permitted Mathlib modules can transitively provide tactics, and the Stage-1 deny-list plus the axiom audit are the actual enforcement boundary.
- `C6-R-H-01` and `C6-R-H-02` remain open; they are outside this wave's scope.

---

## Evolution Wave 1 — Exact Invariants, Proof Attempts, Axiom-Parse Fix (2026-12-21/22)

Scope: `rust/crates/mathmind-engines` (`invariant.rs`, `representation.rs`), `rust/crates/mathmind-lean` (`statement.rs`), `rust/crates/mathmind-orchestrator` (`engine.rs`, tests), `backend/mathmind/verification/lean_backend.py`, `tests/regression/test_wave2_repairs.py`, plus `docs/EVOLUTION_MASTERPLAN.md` / `docs/AUTONOMOUS_EVOLUTION_LOG.md` (new). Note: this "Evolution Wave 1" is distinct from the historical Wave 1 review cycle above.

- **Exact polynomial invariants**: polynomial transition systems now solve the monomial-coefficient system for `Q(Tx) − Q(x) = 0` over ℚ directly (degree ≤ `max_degree`), emitting symbolically-valid invariants with derivation metadata; non-polynomial transitions fall back to the existing trajectory Vandermonde ansatz.
- **Uniform representation depth**: the equation domain uses the same depth-limited BFS as expression domains (previously hard-coded to two levels).
- **Proof-attempt v1 (Rust)**: in `verify_operator_result`, bare theorem-header candidates are completed with bounded tactic attempts (`omega`, `simp`, `decide`; `ring` excluded — unavailable in the core-only workspace) and promoted only on a full passing Lean artifact. Complete-proof candidates are unchanged.
- **`E1-01` axiom-parse defect fixed (both implementations)**: universe annotations (`Classical.choice.{u}`, `sorryAx.{u}`) are stripped at parse time; previously choice-dependent proofs were falsely rejected and synthetic-sorry artifacts reported `has_sorry=false`.
- **`C6-R-H-01`/`C6-R-H-02` closed** (evidence in `docs/ISSUE_LEDGER.md`, Evolution Wave 1): artifacts verified committed/published at `0c7b572`; cancellation regression rewritten to cancel the main audit run deterministically (content-identified, isolated workspace).
- **Verification**: Rust `630 passed` (workspace, gnu toolchain on this host), clippy/fmt clean; Python `174 passed`, Ruff clean; frontend typecheck/15 Vitest/build pass. Python parity for exact invariants/proof attempts carried to Evolution Wave 2.

---

## Evolution Wave 2 — Python Parity, Differential Harness, Contradiction Detection (2026-12-22)

- **Python parity**: exact polynomial invariants (mirrors the Rust monomial-nullspace method and metadata) and proof-attempt verification (`verification/proof_attempts.py`; opt-in `verify_with_lean` in `AdaptiveOrchestrator`, default off, artifacts persisted when a repository is attached).
- **Differential harness**: `tests/differential/test_rust_python_parity.py` runs shared cases through Python engines and the Rust MCP stdio server, comparing epistemic status and key candidates; skips honestly when no fresh Rust binary is available.
- **Research graph**: `detect_contradictions()` in both knowledge stores (Rust + Python) — hard/soft canonical-form conflict groups and exact dedup-key collision groups.
- **Verification**: Rust `631 passed`; Python `187 passed` (including differential tests against a fresh binary); Ruff/clippy/fmt clean; frontend pass. Wave 1 commits pushed to `origin/main` at the start of this wave.

---

## Evolution Wave 3 — Stale Dependents, Checkpoint/Resume, Thompson Sampling (2026-12-22)

- **Stale dependents**: both `detect_contradictions()` implementations BFS over DEPENDS_ON/DERIVED_FROM from hard-contradicted items and report `stale_dependents` (item, via, depth). Reporting only — no silent status mutation.
- **Checkpoint/resume**: `OrchestrationCheckpoint` in Rust core + Python schemas; fingerprint-bound resume in both orchestrators plus MCP `checkpoint` argument; per-step sink snapshots (`with_checkpoint_sink` / `checkpoint_sink=`).
- **Thompson sampling (Rust, opt-in)**: seeded Beta-posterior scoring in `LearningLayer` (`BanditStrategy::Thompson`), MCP `strategy` argument; UCB1 remains default. Python parity is a recorded open gap.
- **Verification**: Rust `635 passed`; Python `188 passed`; Ruff/clippy/fmt clean; differential green against rebuilt release binary.

---

## Evolution Wave 4 — Negative Controls, Multi-Seed Stats, Domain-Shrink Bugfix (2026-12-22)

- **Negative controls**: `benchmarks/datasets/negative_controls.json` — false conjectures requiring exact minimal witnesses and false Lean proofs requiring rejection. Live Config C (seeds 1,2): **5/5 pass, 0 false verifications**.
- **Multi-seed harness**: `--seeds` runs Config C per seed; `summarize_multiseed()` reports mean/std/95% CI, per-task pass rates, and false-verification rate.
- **Bugfix (`E4-01`)**: Rust counterexample shrinking could leave the searched domain (invalid naturals witness n=−1); shrink candidates are now domain-filtered, with a regression test.
- **Verification**: Rust `636 passed`; Python `190 passed`; Ruff/fmt clean; frontend pass.

---

## Evolution Wave 5 — Python Thompson Parity, Version Sync (2026-12-22)

- **Python Thompson parity**: seeded splitmix64 + Beta posterior sampling in `LearningLayer` (`strategy="thompson"`), orchestrator wiring, structural differential case (Rust MCP vs Python both emit `thompson_sample` factors; no unearned VERIFIED).
- **Version sync**: all manifests aligned at `0.2.0` (verified via `mathmind-mcp --version`); CHANGELOG rewritten version note + Evolution Waves 1–5 summary; FINAL_REPORT/LIMITATIONS current-state counts updated (Python 192, Rust 636).
- **Verification**: Rust `636 passed`; Python `192 passed, 4 skipped`; Ruff/fmt clean; frontend pass; differential 4/4 with rebuilt 0.2.0 binary.
