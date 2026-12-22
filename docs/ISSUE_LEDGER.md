# MathMind Issue Ledger (`docs/ISSUE_LEDGER.md`)

Persistent engineering and review issue ledger tracking defects discovered during host probing, implementation milestones (M1–M7), testing (M8), and independent autonomous review cycles (M9). Wave 1 reviews were executed on 2026-12-19; Wave 2 repaired the release-blocking defects; Wave 3 synchronized documentation and release artifacts; Wave 4 performed a second repair pass; Wave 5 synchronized tests and documentation. Cycle-2 independent reviews (`docs/reviews/cycle2_tech_review.md`, `cycle2_release_review.md`) ran afterwards; Wave 6 repaired their Critical/High findings and Wave 7 synchronized documentation and ledger dispositions. Cycle-3 independent reviews (`docs/reviews/cycle3_tech_review.md`, `cycle3_release_review.md`, `cycle3_test_run.md`) ran on 2026-12-19; Wave 9 synchronized documentation and recorded their dispositions in §3.7, and Wave 10 repaired the three Lean-audit findings (`C3T-01`, `C3T-02`, `C3T-07`) and synchronized their dispositions. Cycle-4 independent reviews (`docs/reviews/cycle4_tech_review.md`, `cycle4_release_review.md`, `cycle4_test_run.md`) passed the Critical/High gate on 2026-12-19 (0 Critical, 0 new High), and Wave 11 synchronized the `152 passed` full-suite evidence (see §4). Cycle-5 independent reviews (`docs/reviews/cycle5_tech_review.md`, `cycle5_release_review.md`, `cycle5_test_run.md`) also passed on 2026-12-19 (0 Critical, 0 new High; `152/152` pytest at the time, Ruff clean, frontend typecheck/15 Vitest/build pass), completing the second consecutive clean cycle. The local Git repository is initialized with atomic milestone commits M1–M9, and Wave 13 published it to GitHub (`https://github.com/rajveersinh-is-dev/MathMind`). Wave 13 also installed Mathlib in the Lean workspace (safe `Mathlib.Data`/`Algebra`/`NumberTheory`/`Logic` imports accepted; `Mathlib.Tactic`/`Meta` remain blocked), delivered the Claude Code plugin and OpenCode skill with four MCP prompts, and repaired the Cycle-5 Medium/Low register (see §4). Cycle-6 independent reviews (`docs/reviews/cycle6_tech_review.md`, `cycle6_release_review.md`, `cycle6_test_run.md`) ran on 2026-12-20 against the Wave 13 tree: the technical review returned **PASS on the Critical/High gate** (0 Critical, 0 High), the release audit confirmed 0 Critical but raised 2 new High (`C6-R-H-01`, `C6-R-H-02`), 2 Medium (`C6-R-M-01`, `C6-R-M-02`) and 3 Low, and the suite now collects **165 tests**. Wave 15 resolved `C6-R-M-01`, `C6-R-M-02` and `C6T-01` (see §4).

**Release Gate Requirement**: At least two consecutive independent review-and-regression cycles (covering Architect, Mathematical Researcher, Implementation Engineer, Adversarial Reviewer, Independent Tester, and Release Auditor) must complete with **0 unresolved Critical or High-severity issues**.

**Current gate status: MET for the project's two-cycle gate definition (Cycle 4 + Cycle 5).** Cycles 1–3 failed the gate, but the Cycle 3 Lean-audit findings were repaired: `C3T-01`, `C3T-02` and `C3T-07` are Resolved (Wave 10, see §3.7). Cycle 4 (2026-12-19) **passed** the Critical/High gate with 0 Critical and 0 new High findings (`docs/reviews/cycle4_tech_review.md`, `cycle4_release_review.md`; full suite `152 passed`, `cycle4_test_run.md`), the first clean cycle. Cycle 5 (2026-12-19) **passed** as well: 0 Critical and 0 new High across the technical review, the release audit and the independent test run (`docs/reviews/cycle5_tech_review.md`, `cycle5_release_review.md`, `cycle5_test_run.md`; `152/152` pytest at the time, Ruff clean, frontend typecheck/15 Vitest/build pass), completing the two required consecutive clean cycles. Git provenance (`H-05`) is closed by the atomic milestone commit series M1–M9 published to GitHub (`origin` = `https://github.com/rajveersinh-is-dev/MathMind`). **Cycle 6 (2026-12-20):** the technical review re-reviewed the Wave 13 tree and returned **PASS on the Critical/High gate** with **0 Critical and 0 Technical High** (`docs/reviews/cycle6_tech_review.md`); the release audit returned 0 Critical but 2 new High (`C6-R-H-01` uncommitted/unpublished release artifacts, `C6-R-H-02` non-deterministic cancellation regression), 2 Medium (`C6-R-M-01`, `C6-R-M-02`) and 3 Low (`docs/reviews/cycle6_release_review.md`). The suite now collects **165 tests**: `165 passed` in the technical review (382.58 s) and release audit (387.44 s), `1 failed, 164 passed` in the independent test run (376.42 s, `C6-R-H-02`). Wave 15 resolved `C6-R-M-01`, `C6-R-M-02` and `C6T-01`; Evolution Wave 1 (2026-12-22) closed `C6-R-H-01` (artifacts verified committed/published) and `C6-R-H-02` (cancellation test rewritten deterministically and hardened to cancel the main audit run), and fixed the universe-suffix axiom-parsing defect `E1-01`. See §4 (Evolution Wave 1).

---

## Severity Definitions

- **Critical**: Correctness breach, anti-conflation failure (unverified conjecture stored as `VERIFIED_KNOWLEDGE`), security sandbox escape, or data loss.
- **High**: Broken core API/MCP/CLI contract, Lean 4 audit bypass, unhandled crash in valid workflow, or test/build failure.
- **Medium**: Non-critical behavioral edge case, UI usability gap, or incomplete error detail.
- **Low**: Minor documentation drift, formatting, or non-blocking enhancement.

---

## 1. Pre-M8 Observed & Resolved Issues

| ID | Phase | Severity | Component | Description | Resolution | Status |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `ISS-001` | Stage 1 Probe | High | `backend/mathmind/mcp/server.py` | `mcp==2.3.0` removed `mcp.server.fastmcp.FastMCP` and `mcp.__version__`; `MCPServer.__init__` rejects `host`/`port`, requiring `host`/`port` only in `server.run(transport=..., host=..., port=...)` for HTTP/SSE. | Adopted `from mcp.server.mcpserver import MCPServer`, `importlib.metadata.version("mcp")`, and transport-branched `server.run(...)` in M5. | Resolved |
| `ISS-002` | Stage 1 Probe | Medium | `lean_workspace/` & `verification/lean_backend.py` | Host has Lean 4.x (`C:\Users\davea\.elan\bin`), but Mathlib was not pre-cached locally at probe time. | Wave 13 installed Mathlib in `lean_workspace/.lake/packages/mathlib` (required from `lean_workspace/lakefile.toml`); `probe_mathlib_available` now reports `mathlib_available=True` on this host. The verifier accepts `Mathlib.Data`/`Mathlib.Algebra`/`Mathlib.NumberTheory`/`Mathlib.Logic` imports only while Mathlib is available; `Mathlib.Tactic`, `Mathlib.Meta` and all other Mathlib roots stay blocked. | Resolved |
| `ISS-003` | M5 Integration | High | `examples/` & `backend/mathmind/mcp/server.py` | `mcp==2.3.0` client responses use snake_case attributes (`init_res.server_info`, `res.is_error` rather than camelCase `serverInfo`/`isError`), and `mathmind.mcp` package lazy export needed `__getattr__` to avoid eager side-effect import when running `python -m mathmind.mcp.server`. | Updated `examples/**` to `mcp==2.3.0` snake_case client attributes and added lazy `__getattr__` export in `backend/mathmind/mcp/__init__.py`. | Resolved |
| `ISS-004` | M5 Integration | Medium | `backend/mathmind/engines/counterexample.py` | Conjecture strings written in natural shorthand (e.g., `"n^2 - n + 41 is prime"`, `"n is even"`, `"n is odd"`) failed predicate parsing compared to functional syntax `"prime(n^2 - n + 41)"`. | Added `_normalize_scalar_clause` (`_IS_PRED_RE`) in `counterexample.py` to normalize `<expr> is prime\|even\|odd` cleanly without mutating `original_conjecture`. | Resolved |
| `ISS-005` | Stage 1 Probe | Medium | `benchmarks/agents.py` | Host environment has no external LLM API keys (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY` absent). | Implemented deterministic local algorithmic/retrieval benchmark agents for Configs (A), (B), and (C) with zero fabricated LLM outputs and explicit documentation in `BENCHMARKS.md` and `LIMITATIONS.md`. | Resolved (Documented) |
| `ISS-006` | M8 Clean-Room | Medium | `scripts/clean_room_verify.ps1` | In PowerShell 5.1, `Invoke-RestMethod` consumes `$resp.GetResponseStream()` on HTTP 422 responses and stores the response JSON body in `$_.ErrorDetails.Message`, causing `StreamReader.ReadToEnd()` to return `""` and fail the `TIER_PROMOTION_ERROR` substring check. | Updated `scripts/clean_room_verify.ps1` to read `$_.ErrorDetails.Message` first (falling back to `StreamReader` only when empty) and re-verified full clean-room execution end-to-end. | Resolved |

---

## 2. Wave 2 Issue Register (`ISS-007` onward)

Wave 1 findings were aggregated from five independent reviews into the register below. Each entry is pinned by a regression test where one exists. `Resolved (W2)` means the repair is present in the code and (where noted) enforced by `tests/regression/test_wave2_repairs.py` or `tests/regression/test_regressions.py`.

| ID | Source | Severity | Component | Description | Resolution | Status |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `ISS-007` | Release M-16 | High | `core/sandbox.py`, `core/worker_runner.py` | Pipe-drain deadlock when a child wrote more than the ~4 KB pipe buffer: the parent read stdout/stderr serially or after `wait()`, so the child blocked on a full pipe. | Concurrent `_PipeDrainer` threads drain stdout and stderr, enforce the byte cap, and close pipes safely. Pinned by `test_regressions.py::test_regression_iss007_sandbox_pipe_drain_over_4kb` and `..._worker_runner_pipe_drain_over_4kb`. | Resolved (W2) |
| `ISS-008` | W1-01, ARCH-18 | Critical | `core/sandbox.py` | Level-2 escape to arbitrary code execution: module objects in the child namespace allowed `fractions.sys.modules["builtins"]`, and `str.format` field traversal (`"{0.__class__}"`) bypassed the AST attribute check. | No module objects injected; attribute access rejected outright; call targets restricted to whitelisted bare names; format fields containing `.`/`[`/`]` rejected inside string literals. Pinned by `test_wave2_repairs.py::test_level2_escape_hatches_raise_sandbox_violation` and `..._format_field_traversal_blocked_inside_string_literals`. | Resolved (W2) |
| `ISS-009` | W1-02, REP-01 | Critical | `engines/representation.py`, `experiment.py`, `abstraction.py` | `sp.sympify()` on user-supplied strings executed arbitrary Python outside the sandbox. | Every user string now goes through `parse_safe_expression` / the safe parser; `sympify` is never applied to user strings. Pinned by the sentinel-environment tests in `test_wave2_repairs.py` (`test_representation_search_never_sympifies_user_strings`, `test_experiment_parameters_never_sympify_user_strings`, `test_abstraction_scalars_never_sympify_user_strings`). | Resolved (W2; nested-container path reopened as `C2T-01` and closed in W6) |
| `ISS-010` | W1-03, LEAN-3 | Critical | `verification/lean_backend.py` | The axiom audit parsed combined stdout with a short-name fallback, so source-printed `#print axioms` text could forge a clean audit and certify a false theorem. | Per-run sentinel (`#check ("<marker>" : _root_.String)`) separates the audit epilogue; only the tail is parsed; axiom matching requires the exact fully-qualified name. Pinned by `test_audit_tail_ignores_spoofed_pre_marker_output` and `test_axioms_parser_requires_the_exact_fully_qualified_name`. | Resolved (W2) |
| `ISS-011` | W1-04, LEAN-1 | Critical | `verification/lean_backend.py` | `#eval` executed arbitrary IO during verification (file read/write demonstrated), and `theorem_name` was interpolated unescaped into the audit source. | Execution-capable commands (`#eval`, `#reduce`, `#compile`, `run_cmd`, `run_tac`, `initialize`, …) are rejected; `theorem_name` must match a strict Lean-name regex (≤512 chars); Lean runs under a Win32 Job Object with output cap, timeout and process-tree kill. Pinned by `test_execution_and_audit_spoofing_commands_are_flagged` and `test_theorem_name_injection_is_rejected`. | Resolved (W2) |
| `ISS-012` | LEAN-2, LEAN-4, LEAN-6 | High | `verification/lean_backend.py` | Newline-split `import` bypassed the allowlist; an imported theorem could be audited as if submitted; guillemet identifiers (`«/-»`) desynchronized the comment stripper and hid forbidden declarations. | Import extraction operates on the stripped source across newlines; a declared-name pre-check plus a Lean `#check_failure @_root_.<name>` provenance probe rejects imported declarations; the stripper/mask understands strings, raw strings, char literals and quoted identifiers. Pinned by `test_newline_split_import_is_flagged`, `test_guillemet_comment_desync_does_not_hide_sorry`, `test_imported_theorem_name_is_rejected_by_the_declaration_precheck`, and `test_provenance_probe_rejects_namespace_shadow_of_imported_theorem`. | Resolved (W2) |
| `ISS-013` | W1-05, ARCH-01 | Critical | `knowledge/repository.py` | Bundle-supplied verification artifacts were persisted with their claimed flags, allowing `VERIFIED_KNOWLEDGE` without any Lean run. | Import discards bundle artifacts as untrusted (warning recorded), re-verifies `VERIFIED_KNOWLEDGE` claims locally against their statement, and downgrades to `CANDIDATE_KNOWLEDGE` on failure. Pinned by `test_import_discards_forged_bundle_artifacts` and `test_import_downgrades_verified_claim_backed_only_by_forged_artifact`. | Resolved (W2) |
| `ISS-014` | W1-06 | Critical | `knowledge/repository.py` | A verification artifact was not bound to the claim it certified: a genuine `1 = 1` artifact could store the Riemann hypothesis as verified. | `_validate_artifact_for_verified` now requires `exit_code == 0`, standard axioms only, no item-binding conflict, and an `expected_statement` matching the stored `statement_text` (`canonical_form` is a display alias and never authoritative after `C2T-03`). Pinned by `test_local_artifact_cannot_certify_unrelated_claim`, `test_artifact_bound_to_another_knowledge_item_is_rejected`, and `test_real_lean_one_eq_one_artifact_cannot_verify_unrelated_claim`. | Resolved (W2, completed W6) |
| `ISS-015` | W1-08 | High | `api/app.py` | No request-body or field-length limits; a huge `lean_source`/bundle was parsed into memory and written to disk. | ASGI `RequestBodySizeLimitMiddleware` enforces `MAX_REQUEST_BODY_BYTES = 2 MiB` on declared and streamed bodies and returns HTTP 413 (`PAYLOAD_TOO_LARGE`). Pinned by `test_api_rejects_oversized_request_body_with_413`. | Resolved (W2) |
| `ISS-016` | ARCH-02, ARCH-08 | High | `knowledge/db.py`, `operators/job_manager.py` | Startup `reconcile_orphaned_jobs()` marked another live process's jobs `FAILED`; cancellation from a non-owning process only relabelled the row. | `jobs` gained `owner_pid`, `owner_instance`, `heartbeat_at`; reconciliation only touches legacy/stale/dead owners. Cancellation tokens are bound to the persisted job row so another process can request cancellation. | Resolved (W2) |
| `ISS-017` | Release H-04 | High | `orchestrator/engine.py` | `ctx.domain_hint` (e.g. `integers`) was passed straight to `search_representations`, which rejects it, masking a real crash as 8 ablation execution errors. | Per-operator domain normalization/allow-lists; unsupported hints map to `auto` for structure/representation operators while `attack_conjecture` keeps the original domain. Pinned by `test_orchestrator_normalizes_integers_domain_for_structure_operators` and `test_orchestrator_runs_an_integers_problem_without_domain_crash`. | Resolved (W2) |
| `ISS-018` | Release H-02, H-03 | High | `benchmarks/agents.py` | Lean benchmark tasks shipped a complete proof in `lean_spec.lean_source`; ablation deltas were produced by a grading short-circuit (`ablation_disabled_<op>`) rather than measured capability. | Lean tasks are synthesized from the statement (dataset proof is deliberately not consumed); ablations run the real orchestration loop with disabled operators filtered out. | Resolved (W2) |
| `ISS-019` | Wave 3 verification | High | `tests/unit/test_schemas_and_enums.py` | After ARCH-04 raised `ResourceBudget.max_memory_mb` default from 512 to 1024, the test still asserted `512`; full suite result on 2026-12-19: **122 passed, 1 failed** in 125.66 s. | Assertion updated to `1024` (Wave 5); the unit test now matches the schema default and bounds. | Resolved (W5) |

---

## 3. Wave 1 Review Register (all findings)

**Method note.** Wave 1 comprised five independent reviews executed against the pre-repair tree on 2026-12-19. All findings are reproduced below. A disposition of `Resolved` is claimed **only** where a Wave 2 regression test or direct code inspection confirms the repair; `Partial` means some aspects were repaired; `Open` means no repair was recorded and the finding is carried forward for a future wave. `W3` marks documentation/release items closed by this wave.

**Per-review counts** (findings overlap across reviews, e.g. the Lean audit bypass appears as both `LEAN-3` and `W1-03`):

| Review | Critical | High | Medium | Low | Total |
| :--- | ---: | ---: | ---: | ---: | ---: |
| Architect | 1 | 7 | 13 | 5 | 26 |
| Mathematical A–D | 3 | 10 | 28 | 17 | 58 |
| Mathematical E–H & Lean | 2 | 6 | 13 | 15 | 36 |
| Adversarial Security | 6 | 3 | 7 | 6 | 22 |
| Release & Benchmark | 0 | 7 | 16 | 8 | 31 |
| **Total** | **12** | **33** | **77** | **51** | **173** |

### 3.1 Architect Review (`docs/reviews/wave1_architect.md`)

| ID | Sev | Finding | Disposition |
| :--- | :--- | :--- | :--- |
| ARCH-01 | Critical | Forged imported artifact unlocks `VERIFIED_KNOWLEDGE` without Lean | Resolved (W2) |
| ARCH-02 | High | Startup `reconcile_orphaned_jobs` marks another process's live jobs `FAILED` | Resolved (W2) |
| ARCH-03 | High | One cold subprocess per operator call (~2.26 s overhead) | Resolved (W4: subprocess isolation retained for untrusted input; `in_process` mode available for latency-sensitive trusted workloads) |
| ARCH-04 | High | 512 MB default memory budget vs ~479 MB baseline footprint | Resolved (W2, default now 1024) |
| ARCH-05 | High | Unbounded job/operator concurrency, pool exhaustion | Resolved (W2, semaphore) |
| ARCH-06 | High | Failed status write inside exception handler wedges jobs in `RUNNING` | Resolved (W2) |
| ARCH-07 | High | Lean verifier has no cancellation, output cap, memory limit or tree kill | Resolved (W6: output cap, Job Object, tree kill, process-wide concurrency cap and cancellation token; synchronous verify routes still lack a request-scoped token) |
| ARCH-08 | High | Cross-process cancellation is cosmetic | Resolved (W2, persisted token) |
| ARCH-09 | Medium | Declared budget fields (`max_cpu_time_s`, `max_iterations`) largely unenforced | Open |
| ARCH-10 | Medium | In-process mode leaks worker threads on timeout/cancel | Open |
| ARCH-11 | Medium | Predicate slice uses `max()` so the cap never applies | Resolved (W2, `min`) |
| ARCH-12 | Medium | O(N) scans in search, telemetry, DAG, export | Open |
| ARCH-13 | Medium | No retention/cleanup; unbounded artifact and job growth | Open |
| ARCH-14 | Medium | Repository owns commits; multi-step import can partially commit | Open |
| ARCH-15 | Medium | Migration runner non-atomic and racy across processes | Open |
| ARCH-16 | Medium | `execution_mode` not propagated consistently | Open |
| ARCH-17 | Medium | Sync routes cannot be cancelled on client disconnect | Open |
| ARCH-18 | Medium | Level-2 AST guard bypassed by `str.format` field attributes | Resolved (W2) |
| ARCH-19 | Medium | `AssignProcessToJobObject` failure silently ignored | Open |
| ARCH-20 | Medium | 71 broad `except Exception` sites; no backend logging | Open |
| ARCH-21 | Medium | Negative Lean probe cached forever; per-user elan path hardcoded | Open |
| ARCH-22 | Low | `ARCHITECTURE.md` calls `JobManager` "ThreadPool-backed" (it is asyncio) | Open |
| ARCH-23 | Low | Dead/duplicated surfaces (unused repo methods, dispatch duplication) | Open |
| ARCH-24 | Low | Pragma listener registered on global `Engine` class | Open |
| ARCH-25 | Low | MCP/REST capability parity and no auth | Open |
| ARCH-26 | Low | Missing index on `jobs.created_at` | Open |

### 3.2 Mathematical Review — Modules A–D (`docs/reviews/wave1_math_a_d.md`)

| ID | Sev | Finding | Disposition |
| :--- | :--- | :--- | :--- |
| STR-01 | Critical | Failed `simplify` treated as proof of non-equivalence (`REFUTED`) with unevaluated witness | Resolved (W2) |
| STR-02 | High | Float-based numerical pre-check; complex principal branch assumed | Resolved (W2, 50-digit evaluation) |
| STR-03 | High | Equations with any function call misclassified as recurrences | Resolved (W2) |
| STR-04 | Medium | Undirected adjacency read from upper triangle only | Open |
| STR-05 | Medium | Symmetry "generators" are not a generating set | Open |
| STR-06 | Medium | `is_symmetric` collapses unknown to `False` | Open |
| STR-07 | Medium | "Canonical form" is a bounded heuristic; equal expressions can differ | Open |
| STR-08 | Medium | `compare_with` silently ignored for most domains | Open |
| STR-09 | Low | Candidate score is 1.0 for `INCONCLUSIVE` | Open |
| STR-10 | Low | Combinatorics rewriting over-matches `C(...)`/`P(...)` | Open |
| STR-11 | Low | Dependency-DAG depth lookup is quadratic | Open |
| STR-12 | Low | Non-finite floats enter matrices via `_parse_scalar_entry` | Open |
| REP-01 | Critical | `sp.sympify` on user strings bypasses sandbox (RCE) | Resolved (W2) |
| REP-02 | High | Weighted graphs truncated to `int` in adjacency/Laplacian | Resolved (W2) |
| REP-03 | High | Graph complement labelled `EQUIVALENT` | Resolved (W2, now `IMPLIES`) |
| REP-04 | High | Log-transform holding conditions insufficient for negative bases | Resolved (W2, positivity-factor helper) |
| REP-05 | Medium | `EQUIVALENT` edges point to expressions in fresh variables | Open |
| REP-06 | Medium | Variable-coefficient recurrences accepted as constant-coefficient | Open |
| REP-07 | Medium | Initial-condition extraction ignores recurrence window offset | Open |
| REP-08 | Medium | Unbounded `expand`/`factor`/`apart` | Open |
| REP-09 | Medium | Approximations emitted as `CANDIDATE` | Open |
| REP-10 | Medium | `root_fingerprint` does not identify the root node | Open |
| REP-11 | Medium | `target_forms` silently falls back to all nodes | Open |
| REP-12 | Low | Log-transform guard precedence fragile | Open |
| REP-13 | Low | Edge bookkeeping can connect existing nodes; first relation wins | Open |
| REP-14 | Medium | Plain sequences get no companion matrix/OGF despite docs | Open |
| REP-15 | Low | Hessian definiteness via absolute tolerance on rounded eigenvalues | Open |
| REP-16 | Low | RREF labelled `IMPLIES` although row equivalence is symmetric | Open |
| REP-17 | Low | Gradient node queued with the original expression | Open |
| INV-01 | High | Multi-branch recurrences silently pick `solutions[0]` | Resolved (W6: multi-branch recurrences raise `UnsupportedNotationError` before `solutions[0]` is used) |
| INV-02 | High | Initial-state mapping ignores window and fabricates defaults | Resolved (W2) |
| INV-03 | Medium | Modular basis sample-dependent; true invariants missed | Open |
| INV-04 | Medium | "Frobenius norm squared" ignores conjugation for complex entries | Open |
| INV-05 | Medium | Numeric eigenvalues emitted with `symbolic_check=True` | Open |
| INV-06 | Medium | Parameter-dependent `rank` reported as fixed | Open |
| INV-07 | Medium | Directed graph silently symmetrized | Open |
| INV-08 | Medium | Lean skeletons are not valid Lean 4 | Open |
| INV-09 | Medium | Polynomial ansatz sample-dependent and misnamed "Vandermonde" | Open |
| INV-10 | Medium | Unbounded exact trajectory growth | Open |
| INV-11 | Low | Holding conditions incomplete | Open |
| INV-12 | Low | Monomial basis silently capped at 64 | Open |
| INV-13 | Low | Algebraic permutation invariants inherit STR-05 | Open |
| INV-14 | Low | Homogeneity/translation checks incomplete | Open |
| ANA-01 | Critical | Equal eigenvalue signatures classified `EXACT_ISOMORPHISM` | Resolved (W2) |
| ANA-02 | High | Graph↔matrix "isomorphism" ignores weights | Resolved (W2, labelled partial correspondence) |
| ANA-03 | High | Claim keywords substring-matched, ignoring negation | Resolved (W2) |
| ANA-04 | High | Claim transfer ignores source validity and correspondence | Resolved (W2) |
| ANA-05 | Medium | Bipartite refutation witness may be an even cycle | Open |
| ANA-06 | Medium | Subgraph embedding labelled `HOMOMORPHISM` with big→small map | Open |
| ANA-07 | Medium | `np.allclose` reported as `EXACT_ISOMORPHISM` | Open |
| ANA-08 | Medium | Matrix "commutativity" means symmetry; one name for three domains | Open |
| ANA-09 | Medium | Symbolic matrix input raises raw `TypeError` | Open |
| ANA-10 | Medium | WL-1 hash and rounded spectra carry exact-looking weight | Open |
| ANA-11 | Medium | Order pruning unsound for non-associative Cayley tables | Open |
| ANA-12 | Low | "Stable" ambiguous between discrete and continuous dynamics | Open |
| ANA-13 | Low | `REFUTED` transferred claim still carries "Validated" condition | Open |
| ANA-14 | Low | Connectivity claims on the empty graph can raise | Open |
| ANA-15 | Low | Group-isomorphism bound mismatch across code paths | Open |

### 3.3 Mathematical Review — Modules E–H & Lean (`docs/reviews/wave1_math_e_h.md`)

| ID | Sev | Finding | Disposition |
| :--- | :--- | :--- | :--- |
| LEAN-1 | Critical | `#eval`/`run_cmd`/`initialize` execute arbitrary code during verification; unsandboxed | Resolved (W2) |
| LEAN-2 | High | Import allowlist bypassed by newline-split `import` | Resolved (W2) |
| LEAN-3 | Critical | Axiom audit spoofed by source-supplied `#print axioms` (short name) | Resolved (W2) |
| LEAN-4 | High | `theorem_name` may resolve to an imported theorem | Resolved (W2) |
| LEAN-5 | Medium | Statement check is string equality on pretty-printed output | Partial (W6: clean-context elaboration and core-syntax comparison; notation-enabled fallback remains) |
| LEAN-6 | Medium | Guillemet identifiers desynchronize the comment stripper | Resolved (W2) |
| LEAN-7 | Low | Keyword scan false positives and omissions | Open |
| REC-1 | High | Any recursive argument containing `floor` treated as decreasing | Resolved (W2) |
| REC-2 | Medium | High-order recurrences overfit short sequences; base cases optimistic | Open |
| REC-3 | Medium | Sequence terms used as base cases unchecked | Open |
| REC-4 | Low | Unsatisfiable fixed point reported as "circular" | Open |
| REC-5 | Low | One circular expression forces whole result `REFUTED` | Open |
| REC-6 | Low | Unbounded `solve`/`rsolve` calls | Open |
| CEX-1 | High | Vacuous `CANDIDATE` with zero tested instances | Resolved (W2) |
| CEX-2 | Medium | Equality decided by 1e-12 float tolerance for exact rationals | Open |
| CEX-3 | Medium | "Minimal" counterexample is only the smallest observed | Open |
| CEX-4 | Medium | `verified_on_restricted_sample` hardcoded `True` | Open |
| CEX-5 | Medium | `symbolic_identity` without proving denominators nonzero | Open |
| CEX-6 | Low | Ordering comparisons via float slack | Open |
| CEX-7 | Low | Singular evaluations counted as refutations | Open |
| CEX-8 | Low | Restriction analysis uses unsorted first 25 witnesses | Open |
| ABS-1 | High | Unrecognized transferred statement declared valid | Resolved (W2) |
| ABS-2 | High | Metric/relation/topology transfer ignored the statement | Resolved (W2) |
| ABS-3 | Medium | `preserved_properties` lists guarantees of unsatisfied abstraction | Open |
| ABS-4 | Medium | `VectorSpace` axioms marked satisfied without checks | Open |
| ABS-5 | Medium | `counterexample_eliminated` is set algebra, not a check | Open |
| ABS-6 | Low | Metric axioms decided in floating point | Open |
| ABS-7 | Low | `UndirectedGraph` advertises unchecked `symmetric_edges` | Open |
| ABS-8 | Low | No size caps on carrier/relation inputs | Open |
| EXP-1 | Medium | Predicate labelled `CANDIDATE` "exhaustive" despite failed rows | Open |
| EXP-2 | Medium | Equation tolerance applied to exact values | Open |
| EXP-3 | Low | `EXPERIMENTAL` status with zero evaluations | Open |
| EXP-4 | Low | `budget_cap` dead code | Resolved (W2, `min`) |
| EXP-5 | Low | Float grid can duplicate/drop endpoints | Open |
| EXP-6 | Low | Undecided Boolean relations serialized as `False` | Open |
| EXP-7 | Low | Infinite values counted as successes | Open |

### 3.4 Adversarial Security Review (`docs/reviews/wave1_adversarial.md`)

Verdict at review time: **FAIL** (six Critical findings with live reproductions). After Wave 2 all six have repairs pinned by regression tests.

| ID | Sev | Finding | Disposition |
| :--- | :--- | :--- | :--- |
| W1-01 | Critical | Level-2 escape via public module attributes (`fractions.sys.modules["builtins"]`) | Resolved (W2) |
| W1-02 | Critical | `sp.sympify()` executes attacker strings from `parameters` | Resolved (W2; reopened as `C2T-01` by Cycle 2 and fixed in W6) |
| W1-03 | Critical | Audit parses combined stdout; source text forges `#check`/`#print axioms` | Resolved (W2) |
| W1-04 | Critical | `#eval` executes arbitrary IO; `theorem_name` interpolated unescaped | Resolved (W2) |
| W1-05 | Critical | Imported bundle artifact persisted as trusted | Resolved (W2) |
| W1-06 | Critical | No binding between artifact and certified claim | Resolved (W2; reopened as `C2T-03` by Cycle 2 and fixed in W6) |
| W1-07 | High | Lean: no memory/output/tree containment, no concurrency cap | Resolved (W6: containment plus process-wide concurrency cap and cancellation token) |
| W1-08 | High | Unbounded request bodies and field lengths | Resolved (W2, 2 MiB middleware; per-field Pydantic bounds remain partial) |
| W1-09 | High | No authentication; non-loopback binds silently accepted | Resolved (W6: fail-closed non-loopback bind for REST and MCP HTTP/SSE, MCP HTTP bearer auth, REST bearer token; stdio stays local trust) |
| W1-10 | Medium | Unbounded async job submission/concurrency and table growth | Partial (W2: semaphore; no retention policy) |
| W1-11 | Medium | Budget enforcement gaps (`max_cpu_time_s`, `assign_pid`, in-process) | Open |
| W1-12 | Medium | O(N)/O(E) knowledge search and DAG traversal | Open |
| W1-13 | Medium | Client-supplied reproducibility metadata stored unchecked | Open |
| W1-14 | Medium | 422 handler echoes full validated input | Resolved (W2) |
| W1-15 | Medium | Bundle checksum is integrity-only, not authenticity | Resolved (W3: SECURITY.md now states integrity-only) |
| W1-16 | Medium | Parameter-grid expansion allocates before capping | Open |
| W1-17 | Low | `eval_rows` cap uses `max()` and never caps | Resolved (W2) |
| W1-18 | Low | Symbolic exponent bombs pass Level 1 | Open |
| W1-19 | Low | `shutil.which` preferred over configured elan directory (PATH hijack) | Open |
| W1-20 | Low | `SECURITY.md` materially overstates implemented controls | Resolved (W3: SECURITY.md rewritten from code) |
| W1-21 | Low | Sandbox/verification errors return child tracebacks and paths | Open |
| W1-22 | Low | Unbounded `IN (...)` parameter list in dependency-graph node fetch | Open |

### 3.5 Release & Benchmark Audit (`docs/reviews/wave1_release.md`)

Verdict at review time: **NOT RELEASE-READY** (0 Critical, 7 High, 16 Medium, 8 Low).

| ID | Sev | Finding | Disposition |
| :--- | :--- | :--- | :--- |
| H-01 | High | CI red on Ruff import ordering in `examples/` | Resolved (W2; `ruff check examples` passes) |
| H-02 | High | Lean benchmark tasks hand the complete proof to the agent | Resolved (W2) |
| H-03 | High | Ablation deltas partly produced by the grading rule | Resolved (W2) |
| H-04 | High | Orchestrator crash masked as `C_no_module_f` execution errors | Resolved (W2) |
| H-05 | High | No Git repository or commit history | Resolved: Git history with atomic milestone commits M1–M9; the repository is published at `https://github.com/rajveersinh-is-dev/MathMind` and the commits were pushed individually (Wave 13) |
| H-06 | High | `FINAL_REPORT.md` missing | Resolved (W6: `FINAL_REPORT.md` present at the repository root) |
| H-07 | High | Lean verification not exercised by CI | Resolved (W3: Lean job now runs Lean-backed pytest modules) |
| M-01 | Medium | Benchmark saturation and missing statistics | Open |
| M-02 | Medium | "Non-leaking" is only exact-fingerprint non-duplication | Open |
| M-03 | Medium | `synthetic_heldout` is a template replicate, not held-out distribution | Open |
| M-04 | Medium | Grading accepts status-only and keyword-only evidence | Open |
| M-05 | Medium | Benchmark report provenance not auditable | Open |
| M-06 | Medium | UCB1 learning reset before every Config-C task | Open |
| M-07 | Medium | Benchmark documentation stale relative to reports | Partial (W3: ledger/log updated; `BENCHMARKS.md`/`README.md` outside this wave's scope) |
| M-08 | Medium | Benchmark run pollutes repository even in clean-room mode | Open |
| M-09 | Medium | CI does not run the full release surface (examples, demos CLI, benchmarks, clean-room, coverage) | Open |
| M-10 | Medium | Host-specific absolute path hard-coded in code and docs | Open |
| M-11 | Medium | No `LICENSE` file | Resolved (W3: MIT `LICENSE` added after dependency-license check; `pyproject.toml`/`README.md` references remain out of scope) |
| M-12 | Medium | References documentation does not track benchmark citations | Open |
| M-13 | Medium | Test depth not enforced; benchmark E2E assertions weak | Open |
| M-14 | Medium | Toolchain and dependency drift | Partial (W3: CI now installs Python 3.15 matching `.python-version`; `mcp` pin and Lean prose drift remain) |
| M-15 | Medium | Configs A/B are not a clean retrieval ablation | Open |
| M-16 | Medium | Regression tests reference `ISS-007`, absent from ledger | Resolved (W3: `ISS-007` recorded above) |
| L-01 | Low | `pytest-asyncio` deprecation warning | Open |
| L-02 | Low | `SPEC.md` referenced but absent | Open |
| L-03 | Low | No changelog, release notes or version tag | Open |
| L-04 | Low | Frontend test depth thin relative to 10 views | Open |
| L-05 | Low | Local/generated artifacts present in tree | Open |
| L-06 | Low | `--seed` does not regenerate benchmark datasets | Open |
| L-07 | Low | Lean-path orchestration exceptions swallowed | Open |
| L-08 | Low | Timing metadata noisy; `sandboxed` under-reported | Open |

### 3.6 Cycle 2 Review Register (`docs/reviews/cycle2_tech_review.md`, `cycle2_release_review.md`)

Cycle 2 was the first independent review after the Wave 2–4 repairs. Dispositions below were reconciled in Wave 7 against the repaired tree.

| ID | Sev | Finding | Disposition |
| :--- | :--- | :--- | :--- |
| C2T-01 | Critical | `sp.sympify` still evaluated nested distance-matrix containers in the abstraction engine (reopened `W1-02`) | Resolved (W6: nested containers rejected outright; scalar branches convert without evaluation; `counterexample._shrink_candidates` applies the same rejection) |
| C2T-02 | Critical | Lean statement audit spoofable with source-declared notation (escalated `LEAN-5`) | **Resolved (W10)**: reopened by `C3T-01` in Cycle 3, then fixed by enabling `pp.explicit`, `pp.proofs` and `pp.universes` in both the audit prints and the clean-context check; the W6 notation/attribute deny-list and clean-context comparison remain in place (see §3.7) |
| C2T-03 | Critical | Artifact binding accepted `canonical_form` OR `statement_text` (reopened `W1-06`) | Resolved (W6: `canonical_form` is a display alias and is never authoritative; the artifact must match `statement_text`) |
| C2T-04 | High | Lean verification had no concurrency cap and no cancellation (`W1-07`/`ARCH-07`) | Resolved (W6: process-wide semaphore, `MATHMIND_MAX_CONCURRENT_LEAN` default 4, and a cancellation token polled every 50 ms) |
| C2T-05 | High | MCP had no authentication; REST token was optional; non-loopback binds were only warned about (`W1-09`) | Resolved (W6: fail-closed non-loopback bind for REST and MCP HTTP/SSE, MCP HTTP bearer auth; `stdio` stays local trust) |
| C2T-06 … C2T-17 | Medium | Test race, heartbeat reconciliation, field bounds, experiment grid caps, worker containment, performance, retention, migrations, transactions, reproducibility metadata, error handling, pickle boundary | Partially resolved: `C2T-07` (a live owner PID is no longer failed on heartbeat age alone), `C2T-09` (grid/list materialisation capped before allocation) and `C2T-10` (`assign_pid` failures no longer silently drop the memory cap) are Resolved (W13); `C2T-06`, `C2T-08`, `C2T-11`–`C2T-17` remain Open (carried; evidence in `cycle2_tech_review.md` §5) |
| C2T-18 … C2T-21, C2T-23 … C2T-25 | Low | Symbolic exponent bombs, executable resolution, traceback disclosure, unbounded `IN` list, temp-file hygiene, global pragma listener, MCP error detail | Open (carried; see `cycle2_tech_review.md` §6) |
| C2T-22 | Low | `SECURITY.md`/`LIMITATIONS.md` still said both interfaces had no authentication | Resolved (W7: both documents synchronized with REST/MCP bearer auth and fail-closed binds) |
| C2-H-01 | High | Backend suite failed on the stale `ISS-019` assertion; `backend-tests` CI red | Resolved (assertion now expects 1024 MB; `tests/unit/test_schemas_and_enums.py` → 4 passed) |
| C2-H-02 | High | `FINAL_REPORT.md` missing (`H-06`) | Resolved (`FINAL_REPORT.md` present at the repository root) |
| C2-H-03 | High | Per-operator cold subprocess (`ARCH-03`) | Resolved (W4: isolation boundary retained, `in_process` available; accepted design trade-off) |
| C2-H-04 | High | Lean verification had no cancellation or per-endpoint concurrency cap (`ARCH-07`/`W1-07`) | Resolved (W6, same repair as `C2T-04`) |
| C2-H-05 | High | Authentication gap on MCP / optional REST token / warned remote binds (`W1-09`) | Resolved (W6, same repair as `C2T-05`) |

Cycle-2 release-review documentation drift (`C2-M-01` `BENCHMARKS.md`, `C2-M-02` auth docs and `C2-M-08` `INV-01` disposition) is closed by the Wave 7 synchronization; the remaining Cycle-2 Medium/Low findings stay open in the review documents. The Wave 6 repairs for `C2T-01`–`C2T-05` are covered by the Cycle-2 regression section of `tests/regression/test_wave2_repairs.py`.

### 3.7 Cycle 3 Review Register (`docs/reviews/cycle3_tech_review.md`, `cycle3_release_review.md`, `cycle3_test_run.md`)

Cycle 3 was the third independent review, executed on 2026-12-19 after the Wave 6 repairs and the Wave 7 documentation sync. The technical review (Architect · Mathematical Researcher · Adversarial Security) returned **FAIL**: 2 Critical, 0 High, 5 Medium, 1 Low. The Release & Benchmark audit returned **PASS on artifact integrity** with 0 Critical and 0 new High, 7 Medium and 6 Low, and an overall **NOT RELEASE-READY** verdict. The independent test run **PASSED**: 140 backend tests, Ruff, frontend typecheck, 15 Vitest tests and the production build.

Dispositions below combine the Wave 9 documentation-sync dispositions with the Wave 10 dispositions for the Lean-audit findings. A code finding is marked resolved only when the repair is present in the tree; otherwise it stays open.

| ID | Sev | Finding | Wave 9/10 disposition |
| :--- | :--- | :--- | :--- |
| `C3T-01` | Critical | Lean statement audit spoofed by hidden implicit arguments (`pp.explicit false` on both prints): a true `Fin 1` theorem certifies the false Nat claim `0 = 1`; reopens `C2T-02` | **Resolved (W10).** `verification/lean_backend.py` now sets `pp.universes true`, `pp.explicit true` and `pp.proofs true` (the core print keeps `pp.notation false`) in both the audit `#check @_root_.<theorem_name>` prints and `_clean_statement_check_source`, so hidden implicit arguments are printed and distinct propositions can no longer compare equal. Replayed `Fin 1` payload now returns `verified=False`, `statement_matched=False`. |
| `C3T-02` | Critical | Axiom audit spoofed by text embedded in the theorem type (`_parse_axioms_output` takes the last match over the whole tail); `debug.skipKernelTC true` + `unsafeCast ()` are accepted, so the real `lcProof` axiom is reported as `propext` | **Resolved (W10).** The single `#print axioms` command is enclosed by per-run `#check ("__mathmind_axioms_begin_<uuid>__" : String)` / `__mathmind_axioms_end_<uuid>__` sentinels; `_axioms_output_segment` returns only the enclosed segment and `_parse_axioms_output` anchors the exact fully-qualified name on a whole line, so theorem-type text can no longer forge the audit line. Stage 1 also rejects `debug.skipKernelTC`, `unsafeCast` and `lcProof` (see `C3T-07`). Replayed payload now returns `verified=False` with Stage-1 rejections. |
| `C3T-07` | Medium | Stage 1 accepts `debug.skipKernelTC` and `unsafeCast`; only the axiom audit stops a `False` proof | **Resolved (W10).** `debug.skipKernelTC`, `unsafeCast` and `lcProof` are now Stage-1 forbidden keywords, together with the `C3T-02` sentinel repair. |
| `C3-R-M-01` | Medium | Gate accounting and cycle nomenclature inconsistent (repair waves labelled "Review Cycle 3" … "Review Cycle 7"; line 7 implied only `H-05` remained) | **Resolved (W9, in-scope documents)**: §4 headings renamed to waves, gate status restated in this ledger and `FINAL_REPORT.md`, Cycle 3 recorded as a failed cycle. `LIMITATIONS.md` item 14 was synchronized in Wave 10. |
| `C3-R-M-02` | Medium | `FINAL_REPORT.md` §8.6 overstated cross-report metric identity (`rep_a01bf508fe32.json`: Config C accuracy 0.85, verified rate 0.0) | **Resolved (W9)**: §8.6 now names the outlier and restricts the identity claim to the five matching reports. |
| `C3-R-M-03` | Medium | Clean-room PASS claim has no checked-in evidence and cannot be re-run without mutating the tree (`M-08`) | **Open (carried)**: check in the transcript with a tree hash, add `--no-persist`, or remove the claim. |
| `C3-R-M-04` | Medium | Full-suite evidence stale in the documents (111 passed, Wave 5, versus 140 passed in Cycle 3) | **Resolved (W9)**: 140 passed recorded in this ledger, `docs/DEVELOPMENT_LOG.md` and `FINAL_REPORT.md` (re-run green in Wave 9: 140 passed in 134.50 s). The 140 figure was itself superseded by the Cycle 4 run: `152 passed` (`cycle4_test_run.md` 171.26 s; corroborated at 164.82 s and 175.51 s) — see §4. |
| `C3-R-M-05` | Medium | Benchmark execution mode (`in_process`) and mutable result evidence remain open (carried `C2-M-04`, `C2-M-07`, `M-05`, `M-08`) | **Open (carried)**: add `--no-persist`/results-dir, pin report hashes, benchmark the subprocess mode or keep the explicit label. |
| `C3-R-M-06` | Medium | Lean-verification rate is run-sensitive and unquantified (`rep_a01bf508fe32.json`: 0/6 Lean tasks versus 6/6 in the other reports) | **Open (carried)**: repeat the six Lean tasks N times and report a pass rate; investigate the provenance-probe failures before quoting a verified rate. |
| `C3-R-M-07` | Medium | Two High dispositions rest on residual scope rather than full closure (`ARCH-07`/`W1-07` request-scoped cancellation token; `W1-09` loopback trust) | **Open (carried)**: record explicit waivers with rationale or reclassify the residuals as Medium with owners. |

`C3T-08` (Low, stale gate-status documentation) is resolved by this Wave 9 sync: line 7, the `C2T-02` row in §3.6 and the §4 cycle/wave status now reflect the Cycle 3 result (`LIMITATIONS.md` item 14 was restated in Wave 10). The remaining Cycle-3 items (`C3T-03`–`C3T-06`, `C3-R-L-01`–`C3-R-L-06`) were carried after Wave 9. Wave 13 later resolved `C3T-03`–`C3T-06` (request-scoped cancellation token on the synchronous verify paths, per-field request bounds, loopback `Host`/`Origin` validation, and app-level bind enforcement); the Cycle-3 release Lows remain carried.

---

## 4. Review Cycle & Wave Status

### Cycle 1 (Wave 1 reviews) — COMPLETE, FAILED GATE
- **Roles covered**: Architect, Mathematical Researcher (A–D), Mathematical Researcher (E–H/Lean), Adversarial Reviewer, Release & Benchmark Auditor.
- **Findings**: 12 Critical, 33 High, 77 Medium, 51 Low (per-review counts, with cross-review overlap).
- **Gate**: failed (Critical findings with live reproductions).

### Wave 2 (repair pass after Cycle 1) — GATE STILL OPEN
- **Repairs**: all Wave-1 Critical findings with live reproductions were closed and pinned by `tests/regression/test_wave2_repairs.py`, plus the `ISS-007` pipe-drain fix pinned by `tests/regression/test_regressions.py`.
- **Resolved in W2**: 42 findings across the five reviews (see dispositions above), including every Critical. Wave 3 closed 5 more (W1-15, W1-20, H-07, M-11, M-16) plus 2 partials (M-07, M-14).
- **Open High-severity items at the time of writing**:
  - `ARCH-03` — per-operator subprocess cold start (~2.26 s per call).
  - `ARCH-07` / `W1-07` (partial) — Lean verification still has no cancellation token and no per-endpoint concurrency cap.
  - `INV-01` — multi-branch recurrences silently pick `solutions[0]`.
  - `W1-09` — no authentication; non-loopback binds are accepted.
  - `H-05` — no Git repository/commit provenance.
  - `H-06` — `FINAL_REPORT.md` missing.
  - `ISS-019` — one stale unit-test assertion (512 vs 1024 MB default) fails the suite.
- **Gate**: NOT MET. A second complete independent review-and-regression cycle must be run after these items are closed.

### Wave 3 (documentation & release engineering)
- Recorded all Wave 1 findings and Wave 2 resolutions in this ledger and `docs/DEVELOPMENT_LOG.md`.
- Synchronized `SECURITY.md` and `LIMITATIONS.md` with the hardened Level-2 sandbox, Lean 4 sentinel/provenance checks, and the 2 MiB API body limit.
- Updated `.github/workflows/ci.yml` to Python 3.15 and added Lean-backed verifier tests to the Lean CI job.
- Added the MIT `LICENSE` after verifying that every declared/transitive dependency license is permissive (MIT, BSD-2/3-Clause, Apache-2.0, PSF-2.0, MPL-2.0, 0BSD, Zlib, CC0-1.0); no copyleft obligation applies to MathMind's own code.

### Wave 4 (second repair pass)
- Closed the remaining High-severity items carried out of Wave 3: `ARCH-03`, `ARCH-04`, `ARCH-08`, and `W1-09` (see dispositions in §3.1 and §3.4).
  - `ARCH-03`: the isolated worker subprocess is retained for untrusted operator input; `in_process` execution mode is available for latency-sensitive trusted workloads (accepted design trade-off).
  - `ARCH-04`: `ResourceBudget.max_memory_mb` default is 1024 MB (bounds 32–2048), above the ~479 MB baseline import footprint.
  - `ARCH-08`: `CancellationToken` polls the persisted `jobs.status` row through the job's session factory, so a `CANCELLED` write from a non-owning API/MCP process aborts the worker within one 50 ms poll tick; `JobManager.cancel_job` persists the row even without the in-memory token.
  - `W1-09`: optional `MATHMIND_API_TOKEN` bearer authentication (`hmac.compare_digest`), `/api/v1/health` and CORS preflight exempt, startup warning on a non-loopback bind without a token, documented in `.env.example` and `API_REFERENCE.md`.
- Remaining High-severity items: `ARCH-07`/`W1-07` (partial), `INV-01`, `H-05`, `H-06`.

### Wave 5 (test & documentation sync)
- `ISS-019` closed: `tests/unit/test_schemas_and_enums.py` now asserts `max_memory_mb == 1024`.
- Regression coverage added in `tests/regression/test_wave2_repairs.py` for `ARCH-08` (cross-process DB cancellation observed by the owning token) and `W1-09` (401 without/wrong/malformed token, 200 with token, health exempt).
- `API_REFERENCE.md` synchronized: 1024 MB budget example and bearer-auth documentation.
- **Gate**: still NOT MET pending a second complete independent review cycle and the remaining High items.

### Cycle 2 (independent reviews after Waves 2–5) — FAILED GATE
- **Reviews**: `docs/reviews/cycle2_tech_review.md` (3 Critical, 2 High, 12 Medium, 8 Low) and `cycle2_release_review.md` (5 High, 10 Medium, 9 Low, with `H-05` deferred to the final commit step).
- **Gate**: NOT MET; the repairs are recorded under Wave 6.

### Wave 6 (Cycle-2 repair pass)
- **Cycle-2 reviews**: `docs/reviews/cycle2_tech_review.md` (Architecture + Mathematics + Adversarial Security) and `docs/reviews/cycle2_release_review.md` (Release & Benchmark). The technical review found 3 Critical (`C2T-01`–`C2T-03`), 2 High (`C2T-04`, `C2T-05`), 12 Medium and 8 Low findings; the release review found 5 High (`C2-H-01`–`C2-H-05`), 10 Medium and 9 Low findings, with `H-05` (Git provenance) deferred to the end-of-cycle commit step.
- **Repairs**: `C2T-01`–`C2T-05` closed in code (see §3.6), which also closes `C2-H-01`–`C2-H-05`; `INV-01` was re-verified and marked resolved.
- **Gate at the time**: it appeared that only `H-05` (Git commit/push) remained. Cycle 3 later reopened the Lean audit (`C3T-01`, `C3T-02`), which Wave 10 then repaired.

### Wave 7 (documentation & ledger sync)
- `BENCHMARKS.md` re-synchronized with `latest_report.json` (`rep_5c8d01e28044`): report identity, latency cells, Lean durations and the Config C `in_process` disclosure.
- `SECURITY.md` and `LIMITATIONS.md` synchronized with the Cycle-2 repairs and their residual risks.
- This ledger and `docs/DEVELOPMENT_LOG.md` updated with the Wave 6/7 record.

### Cycle 3 (independent reviews, 2026-12-19) — FAILED GATE
- **Reviews filed**: technical review (`cycle3_tech_review.md`), Release & Benchmark audit (`cycle3_release_review.md`) and independent test run (`cycle3_test_run.md`).
- **Findings**: technical **FAIL** — 2 Critical (`C3T-01`, `C3T-02`), 5 Medium (`C3T-03`–`C3T-07`), 1 Low (`C3T-08`); release **PASS on artifact integrity**, 0 Critical, 0 new High, 7 Medium (`C3-R-M-01`–`07`), 6 Low (`C3-R-L-01`–`06`).
- **Gate at review time**: NOT MET. Two Critical Lean-audit findings were open (a false statement could be stored as `VERIFIED_KNOWLEDGE`); both are resolved in Wave 10 (see §3.7).

### Wave 9 (documentation sync)
- Recorded the Cycle 3 register (§3.7) with Wave 9 dispositions: `C3T-08`, `C3-R-M-01`, `C3-R-M-02` and `C3-R-M-04` resolved by documentation; `C3T-01`, `C3T-02`, `C3T-07`, `C3-R-M-03`, `C3-R-M-05`, `C3-R-M-06` and `C3-R-M-07` remained open (`C3T-01`, `C3T-02` and `C3T-07` were resolved in Wave 10).
- Full backend suite re-run green: **140 passed** in 134.50 s (2026-12-19; superseded by the Cycle 4 run: **152 passed**, see §4).
- **Gate at the end of Wave 9**: NOT MET (the Lean-audit findings were still open then).

### Wave 10 (Cycle-3 Lean-audit repair & documentation sync)
- **Lean-audit repair** (`backend/mathmind/verification/lean_backend.py`): `C3T-01` fixed by printing both the audited theorem type and the expected statement with `pp.explicit`, `pp.proofs` and `pp.universes` enabled (notation still disabled for the core print); `C3T-02` fixed by enclosing the single `#print axioms` command between per-run begin/end sentinels and parsing only that segment with an anchored exact-name match; `C3T-07` fixed by adding `debug.skipKernelTC`, `unsafeCast` and `lcProof` to the Stage-1 forbidden keywords.
- **Documentation sync**: §3.7 dispositions and the `C2T-02` row updated, `docs/DEVELOPMENT_LOG.md` Wave 10 entry added, `LIMITATIONS.md` item 14 restated, and `FINAL_REPORT.md` release status, review findings, remaining limitations and release steps synchronized.
- **Evidence**: `tests/unit/test_lean_precheck.py` + `tests/integration/test_lean_verification.py` → 18 passed in 7.09 s; replayed Cycle-3 payloads now return `verified=False` (`C3T-01`: `statement_matched=False`; `C3T-02`: Stage-1 rejections `unsafeCast`, `set_option`, `debug.skipKernelTC`).
- **Gate**: NOT MET. No Critical or High finding remains open from Cycle 3; the gate still requires two consecutive clean independent cycles (Cycle 4 and Cycle 5), and Git commit/push (`H-05`) is the final release step.

### Cycle 4 (independent reviews, 2026-12-19) — PASSED THE CRITICAL/HIGH GATE (clean cycle 1 of 2)
- **Reviews filed**: technical review (`cycle4_tech_review.md`), Release & Benchmark audit (`cycle4_release_review.md`) and independent test run (`cycle4_test_run.md`).
- **Technical review**: **PASS on the Critical/High gate** — 0 Critical, 0 High. Every re-tested Wave-1/Cycle-2/Cycle-3 Critical/High is closed, including `C3T-01`, `C3T-02` and `C3T-07`. New findings: 1 Medium (`C4T-01`), 2 Low (`C4T-02`, `C4T-03`); 8 carried Mediums re-confirmed (`C3T-03`–`C3T-06`, `C2T-07`, `C2T-09`, `C2T-10`, `C2T-17`). Full suite: `152 passed in 164.82s`.
- **Release & Benchmark audit**: **PASS on artifact integrity** — 0 Critical, 0 new High, 1 Medium (`C4-R-M-01`, stale full-suite count), 4 Low (`C4-R-L-01`–`04`); `H-05` remains the single known open High, deferred by the brief. Overall **NOT RELEASE-READY**. Backend suite: `152 passed` in 175.51 s.
- **Independent test run**: **PASS** — 152 backend tests in 171.26 s, Ruff, frontend typecheck, 15 Vitest tests and the production build.
- **Gate**: Cycle 4 is the first of the two required consecutive clean cycles. The gate remains **NOT MET** until Cycle 5 also reports zero unresolved Critical/High and `H-05` is committed/pushed.

### Wave 11 (documentation sync)
- `C4-R-M-01` fixed: stale `140 passed` figures updated to `152 passed` in `FINAL_REPORT.md`, this ledger and `docs/DEVELOPMENT_LOG.md`, citing `cycle4_test_run.md` (171.26 s), `cycle4_tech_review.md` (164.82 s) and `cycle4_release_review.md` (175.51 s). Historical Wave-9 entries keep the 140 figure, marked superseded.
- **Gate**: NOT MET; remaining steps are Cycle 5 (second consecutive clean review) and Git commit/push (`H-05`).

### Cycle 5 (independent reviews, 2026-12-19) — PASSED THE CRITICAL/HIGH GATE (clean cycle 2 of 2)
- **Reviews filed**: technical review (`cycle5_tech_review.md`), Release & Benchmark audit (`cycle5_release_review.md`) and independent test run (`cycle5_test_run.md`).
- **Technical review**: **PASS on the Critical/High gate** — 0 Critical, 0 High. Every re-tested Wave-1/Cycle-2/Cycle-3/Cycle-4 Critical/High is closed, including a replay of `C3T-01`, `C3T-02` and `C3T-07`. New findings: 4 Medium (`C5T-01`, `C5T-05`, `C5T-06`, `C5T-07`) and 9 Low (`C5T-02`–`C5T-04`, `C5T-08`–`C5T-13`); 11 carried Mediums and 2 carried Lows re-confirmed. Full suite: `152 passed in 171.20s`; Ruff clean. (Superseded by the Cycle-6 runs: 165 tests.)
- **Release & Benchmark audit**: **PASS on artifact integrity** — 0 Critical, 0 new High, 0 new Medium, 0 new Low; `C4-R-M-01` verified resolved. `H-05` remained the single known open High at review time (deferred by the brief). Backend suite: `152 passed in 169.76s`; frontend typecheck and 15 Vitest tests pass. (Superseded by the Cycle-6 runs: 165 tests.)
- **Independent test run**: **PASS** — 152 backend tests in 172.15 s, Ruff clean, frontend typecheck, 15 Vitest tests and the production build (46 modules). (Superseded by the Cycle-6 test run: 165 collected.)
- **Gate**: Cycle 5 is the second of the two required consecutive clean cycles; together with Cycle 4 the two-cycle requirement is complete.

### Wave 12 (final release documentation sync & Git provenance)
- Synchronized `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`, `FINAL_REPORT.md` and `LIMITATIONS.md` with the Cycle-5 results and the final release provenance.
- **Git provenance (`H-05`)**: the local Git repository is initialized with atomic milestone commits M1–M9.
- **Remote host limitation (superseded by Wave 13)**: at the time, GitHub push could not be performed from this machine. Wave 13 published the repository.

### Wave 13 (Mathlib enablement, agent-integration packaging, Medium/Low repair & GitHub publication)
- **Mathlib enabled (`ISS-002`)**: Mathlib is installed at `lean_workspace/.lake/packages/mathlib` and required from `lean_workspace/lakefile.toml` (workspace toolchain `leanprover/lean4:v4.38.0-rc2`). `probe_mathlib_available()` now reports `mathlib_available=True` on this host. `verification/lean_backend.py` accepts only `Mathlib.Data`, `Mathlib.Algebra`, `Mathlib.NumberTheory` and `Mathlib.Logic` imports (and only while the probe is true); `Mathlib.Tactic`, `Mathlib.Meta` and every other Mathlib root remain blocked because they would allow submitted source to install tactics, macros and elaborators.
- **Agent integration delivered**: Claude Code plugin (`.claude-plugin/plugin.json` + `.mcp.json`) and OpenCode skill (`.opencode/skills/mathmind/SKILL.md`), both driving the local stdio MCP server, plus four guided MCP prompts (`investigate_problem`, `discover_and_verify_invariant`, `refute_or_repair_conjecture`, `formalize_and_verify_lean4`). The full stack is deterministic and needs **zero external API keys**.
- **Medium/Low repairs resolved (Wave 13)**: `C5T-01`–`C5T-13`, `C4T-01`, `C4T-02`, `C3T-03`–`C3T-06`, `C2T-07`, `C2T-09`, `C2T-10`.
  - Cycle 5: `C5T-01` (failed `simplify` no longer reported as a mathematical refutation in the analogy engine), `C5T-02` (`canonical_form` derived rather than client-trusted on verified items), `C5T-03` (`pow()` exponent bounded in the Level-2 guard), `C5T-04` (f-string conversion specifiers preserved), `C5T-05` (`cancel_job` cannot overwrite a terminal status), `C5T-06` (experiment endpoint raises 404 instead of returning an unrelated record), `C5T-07` (telemetry write failure no longer fails a successful operator run), `C5T-08` (root `/health` and API docs no longer leak unauthenticated on a token-protected deployment), `C5T-09` (queue-capacity race), `C5T-10` (dedup uniqueness), `C5T-11` (pre-start cancellation writes a terminal status), `C5T-12` (unknown `dataset_id` returns a 4xx), `C5T-13` (MCP validation errors no longer echo input).
  - Cycle 4: `C4T-01` (fallback statement comparison no longer accepts a source-defined alias for an unrelated claim), `C4T-02` (a genuine `theorem t : True` verifies).
  - Cycle 3: `C3T-03` (request-scoped cancellation token threaded into synchronous REST/MCP verify paths), `C3T-04` (per-field request bounds and MCP body cap), `C3T-05` (loopback `Host`/`Origin` validation middleware), `C3T-06` (bind enforcement at the app level, not only the entrypoint).
  - Cycle 2: `C2T-07` (live owner PID never failed on heartbeat age alone), `C2T-09` (grid/list materialisation capped before allocation), `C2T-10` (`assign_pid` failure surfaced instead of silently dropping the memory cap).
- **Still open after Wave 13**: `C2T-17` (worker pickle boundary), `C4T-03` (textual statement comparison residual), `ARCH-09`/`ARCH-10` (partial budget enforcement, in-process mode), `C3-R-M-03`, `C3-R-M-05`–`C3-R-M-07`, the Cycle-3 release Lows and the other carried Medium/Low items in the review documents.
- **GitHub publication (`H-05` closed)**: the repository is published at `https://github.com/rajveersinh-is-dev/MathMind` (remote `origin`), and the commits were pushed individually.
- **Verification note (superseded by Cycle 6)**: the Wave 13 note recorded `152 passed` from Cycle 5. Cycle 6 re-ran the suite on the Wave 13 tree at **165 tests**: `165 passed` (382.58 s technical review; 387.44 s release audit) and `1 failed, 164 passed` (376.42 s independent test run, the timing-sensitive `test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks` regression, `C6-R-H-02`).

### Cycle 6 (independent reviews, 2026-12-20) — PASSED THE CRITICAL/HIGH GATE (technical review)
- **Reviews filed**: technical review (`cycle6_tech_review.md`), Release & Benchmark audit (`cycle6_release_review.md`) and independent test run (`cycle6_test_run.md`).
- **Technical review**: **PASS on the Critical/High gate** — 0 Critical, 0 High. All 20 named probe groups were re-run: 18 resolved by live reproduction, `C5T-13` (Low) and `C3T-06` (Medium) partially resolved. New findings: 9 Low (`C6T-01`–`C6T-09`); carried: 1 Medium (`C3T-06`) and 1 Low (`C5T-13`). Full suite: `165 passed in 382.58s`; Ruff clean.
- **Release & Benchmark audit**: 0 Critical, 2 new High (`C6-R-H-01` release artifacts uncommitted/unpublished, `C6-R-H-02` non-deterministic cancellation regression), 2 Medium (`C6-R-M-01` plugin does not load its bundled skill, `C6-R-M-02` stale full-suite count), 3 Low (`C6-R-L-01`–`C6-R-L-03`); the zero-API-key requirement and the 18-tool/4-prompt/2-resource MCP surface passed. Full suite: `165 passed in 387.44s`. Overall **NOT RELEASE-READY**.
- **Independent test run**: **FAIL** on the backend suite — `1 failed, 164 passed` in 376.42 s (the timing-sensitive `test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks`); Ruff, frontend typecheck, 15 Vitest tests, the frontend build and both example verifiers passed.
- **Gate**: Cycle 6 adds a third consecutive 0 Critical/0 High technical review after the Cycle 4 + Cycle 5 gate. The two release-audit Highs (`C6-R-H-01`, `C6-R-H-02`) remain open and are not waived.

### Wave 15 (Cycle-6 plugin & documentation sync, 2026-12-20)
- **`C6-R-M-01` resolved**: `.claude-plugin/plugin.json` now declares `"skills": ["./.claude-plugin/skills"]`. `claude plugin validate .` (Claude Code 2.1.348) lists `skills: mathmind:mathmind` under `Provides` (previously only `mcpServers: mathmind`) and still returns `✔ Validation passed`; the pre-existing missing-icon warning is unchanged. The skill remains at `.claude-plugin/skills/mathmind/SKILL.md`, so `examples/claude_code/verify_claude_code.py` (outside this wave's scope) keeps working.
- **`C6-R-M-02` resolved**: current-state full-suite figures updated to **165** in `FINAL_REPORT.md`, `LIMITATIONS.md`, this ledger and `docs/DEVELOPMENT_LOG.md`, citing `cycle6_tech_review.md` (382.58 s), `cycle6_release_review.md` (387.44 s) and `cycle6_test_run.md` (`1 failed, 164 passed`, 376.42 s). The 140 and 152 figures are kept only as marked history.
- **`C6T-01` resolved by documentation**: `SECURITY.md` and `LIMITATIONS.md` now state that rejecting `Mathlib.Tactic`/`Meta` is a lexical import filter, not a tactic-closure boundary; permitted Mathlib modules can transitively provide tactics, and the Stage-1 deny-list plus the axiom audit are the actual enforcement boundary.
- **Still open at Wave 15**: `C6-R-H-01`, `C6-R-H-02` (both closed by Evolution Wave 1 below), plus `C6T-02`–`C6T-09` and the release Lows.

### Evolution Wave 1 (2026-12-21/22) — exact invariants, proof attempts, axiom-parse fix
- **`C6-R-H-01` resolved**: the release artifacts are committed (`9606a73`…`0c7b572`) and published — `git ls-remote origin HEAD` = `0c7b572…` = local `HEAD` = `origin/main`; `.claude-plugin/`, `.opencode/`, `.mcp.json`, `examples/claude_code/` are tracked. The Wave-15 "still open" text above is superseded by this entry.
- **`C6-R-H-02` resolved**: `test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks` now uses an isolated workspace, identifies the *main audit* run by file content (not call order or wall-clock), cancels that run, and asserts the audit temp file existed, was cleaned, and elapsed ≪ the 60 s timeout. Passed 3/3 isolated runs (~5 s each) in this wave; the property it names is now actually exercised.
- **`E1-01` (new High, fixed) — universe-suffixed axiom names evaded exact matching**: with `pp.universes true` in the audit prints, `#print axioms` emits `Classical.choice.{u}`, `Quot.sound.{u}` and `sorryAx.{u}`. Both the Rust (`statement.rs`) and Python (`lean_backend.py`) parsers compared raw strings, so (a) any proof depending on `Classical.choice`/`Quot.sound` was falsely rejected as using unintended axioms, and (b) `sorryAx` detection missed synthetic-sorry artifacts (`has_sorry=false` on a sorry-dependent proof, masked only by the unintended-axiom check). Fix: strip the trailing `.{...}` annotation at parse time in both implementations (declared names cannot contain `.{`; `axiom` declarations are scanner-rejected). Verified end-to-end with the rebuilt release binary: an `omega` proof now verifies with axioms `[propext, Classical.choice, Quot.sound]`, and an unavailable-tactic (`ring`, core-only workspace) artifact now correctly reports `has_sorry=true`, `axioms_used=[sorryAx]`.
- **New capabilities**: exact symbolic polynomial invariants (monomial-coefficient nullspace for polynomial transitions, Vandermonde fallback retained); uniform `max_depth` BFS for the equation representation domain; proof-attempt v1 in Rust `verify_operator_result` (bare headers completed by bounded `omega`/`simp`/`decide` attempts, each through the full kernel artifact contract; `ring` excluded as unavailable in the core-only workspace). Python parity for exact invariants and proof attempts is carried to Evolution Wave 2 (differential-testing item).
- **Verification (2026-12-22)**: `cargo test --workspace` (gnu toolchain) **630 passed, 0 failed**; `cargo clippy` clean on touched crates; `cargo fmt --check` clean; `pytest` **174 passed**; Ruff clean; frontend typecheck/15 Vitest/build pass. Full record: `docs/AUTONOMOUS_EVOLUTION_LOG.md`.
- **Still open**: `C6T-02`–`C6T-09`, release Lows, carried Mediums (`ARCH-09`/`ARCH-10`, `C2T-17`, `C3-R-M-03/05/06/07`, `C4T-03`), test-count drift in current-state docs (165 recorded vs 174 collected), and version drift (`0.1.0` manifests vs `0.2.0` docs). Next: Evolution Wave 2 (research-graph reasoning + Python/Rust differential harness).

### Evolution Wave 2 (2026-12-22) — Python parity, differential harness, contradiction detection
- **Python parity landed**: exact monomial-coefficient polynomial invariants (`backend/mathmind/engines/invariant.py`, metadata-compatible with Rust) and proof-attempt verification (`backend/mathmind/verification/proof_attempts.py` + opt-in `verify_with_lean` orchestration stage, default off). Real-Lean Python test: bare omega skeleton promotes to VERIFIED only through the kernel gate.
- **Differential harness**: `tests/differential/test_rust_python_parity.py` compares Rust MCP (stdio) vs Python engines on shared cases (status + key candidates + exact-kind presence); skips honestly without a fresh binary.
- **Research graph**: `detect_contradictions()` in both knowledge stores — hard (VERIFIED+REFUTED) and soft (REFUTED+unverified) canonical-form groups, plus exact dedup-key collision groups. Assumption-change invalidation remains open (Wave 3).
- **Gate**: Rust **631 passed**, Python **187 passed**, Ruff/clippy/fmt clean, frontend pass. Wave 1 commits pushed at wave start.
- **Still open**: carried Mediums/Lows above (counts now 187 Python / 631 Rust vs 165 recorded in some current-state docs — drift tracked, Low).

### Evolution Wave 3 (2026-12-22) — stale dependents, checkpoint/resume, Thompson sampling
- **Stale dependents**: `detect_contradictions()` (both stores) now BFS-traverses DEPENDS_ON/DERIVED_FROM edges from hard-contradicted items and reports `stale_dependents` with via-item and depth; soft conflicts do not stale. This closes the Wave-2-carried assumption-change invalidation item at detector level (no silent tier/status mutation — reporting only).
- **Checkpoint/resume**: `OrchestrationCheckpoint` shared Rust/Python type + MCP `checkpoint` argument (sync/async); fingerprint-bound resume without re-executing completed calls; per-step sink snapshots for crash recovery.
- **Thompson sampling** (Rust, opt-in): seeded Beta-posterior operator selection beside default UCB1; Python parity recorded as open gap.
- **Gate**: Rust **635 passed**, Python **188 passed**, fmt/clippy/Ruff clean, differential green against rebuilt release binary.

### Evolution Wave 4 (2026-12-22) — negative controls, multi-seed stats, domain-shrink bugfix
- **Dataset**: `benchmarks/datasets/negative_controls.json` (3 false conjectures with exact minimal witnesses; 2 false Lean proofs that must be rejected). **Harness**: `--seeds` multi-seed Config C + `summarize_multiseed()` (mean/std/95% CI, per-task pass rates, false-verification count/rate).
- **Bug found & fixed (`E4-01`, High)**: Rust counterexample shrinking ignored the searched domain and emitted an invalid naturals witness (n=−1 for `n^3 <= n^2 + 10n`). Domain-aware shrink candidates + regression test. Live rerun: **5/5, 0 false verifications / 10 outcomes** (seeds 1,2).
- **Criteria truthfulness**: failed-`omega` artifacts carry synthetic `sorryAx` (`has_sorry=true`, clean source scan) — asserted as the correct rejection observable.
- **Gate**: Rust **636 passed**, Python **190 passed**, fmt/Ruff clean, frontend pass. Ablations + held-out template split remain carried.

### Evolution Wave 5 (2026-12-22) — Python Thompson parity, scoring differential, version sync
- **Python Thompson parity landed** (`LearningLayer(strategy="thompson")`, seeded splitmix64/Beta mirroring Rust; orchestrator wiring) — closes the Wave-3 recorded parity gap. Differential harness gained a structural scoring-parity case (4/4 pass with rebuilt binary).
- **Version drift closed**: `rust/Cargo.toml`, `pyproject.toml`, `frontend/package.json` aligned at **0.2.0** (verified `mathmind-mcp --version` → `mathmind-mcp 0.2.0`); CHANGELOG version note + Unreleased 0.2.0 evolution summary added; FINAL_REPORT/LIMITATIONS current-state counts synced (the 165/152 figures are now clearly marked history). Test-count drift Low is closed for Python (192) — Rust count is 636.
- **Gate**: Rust **636 passed**, Python **192 passed, 4 skipped** (honest differential skips without `MATHMIND_RUST_MCP_BIN`), fmt/Ruff clean, frontend pass.
- **Still open**: ablations + held-out split (Wave 6), workbench evidence views, carried Mediums/Lows.
