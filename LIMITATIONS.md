# MathMind Known Limitations

This document records honest technical, mathematical, security, and host-environment limitations of **MathMind**.

---

## 1. Host Environment & External Dependencies

1. **Mathlib Is Installed but Only Partly Usable**:
   - The host provides Lean and Lake through elan; `lean_workspace/lean-toolchain` pins `leanprover/lean4:v4.38.0-rc2`, and Mathlib is installed at `lean_workspace/.lake/packages/mathlib` (required from `lean_workspace/lakefile.toml`).
   - `ExecutionEnvironment.mathlib_available` and `/api/v1/health` probe this dynamically and report the honest result (`true` on this host).
   - The verifier accepts only the pure mathematical Mathlib roots `Mathlib.Data`, `Mathlib.Algebra`, `Mathlib.NumberTheory` and `Mathlib.Logic` as direct imports. `Mathlib.Tactic`, `Mathlib.Meta` and every other Mathlib root are rejected because they would let submitted source install tactics, macros and elaborators. This is a **lexical import filter, not a tactic-closure boundary**: permitted modules can transitively provide tactics (`omega`, `decide +native`, `native_decide`), so the actual enforcement boundary is the Stage-1 deny-list plus the axiom audit (see item 6).
   - Theorems requiring tactics that are not transitively available (`ring`, `linarith`, `nlinarith`, …) still cannot be elaborated; core tactics (`simp`, `omega`, `exact`, `decide`, `rfl`) and the allowed Mathlib modules work.

2. **No External LLM API Keys Needed or Configured**:
   - `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, and `GEMINI_API_KEY` are absent from the host environment, and none is required.
   - MathMind's core reasoning engines (Modules A–H, Operators 1–11, Orchestrator) are strictly algorithmic and never depend on LLMs.
   - Benchmark Configurations (A)/(B)/(C) run deterministic local algorithmic/retrieval agents; optional OpenAI-compatible HTTP support exists only if an explicit key is supplied at runtime.
   - Agent integration is zero-key as well: the Claude Code plugin (`.claude-plugin/`, `.mcp.json`) and OpenCode skill (`.opencode/skills/mathmind/`) launch the local MCP server, which exposes 23 tools on the native Rust server or 18 on the Python fallback, with 4 guided prompts and 2 resources.

3. **Toolchain Drift Between Host and Repository**:
   - `.python-version` pins Python 3.15 while `pyproject.toml` allows `>=3.12,<3.16`; CI installs 3.15 to match.
   - The host default Lean and the benchmark report's Lean 4.37.1 may differ from the toolchain pinned by `lean_workspace/lean-toolchain` (`v4.38.0-rc2`); only the workspace pin is authoritative for `lake build`.
   - `pyproject.toml` declares `mcp>=2.0.0` while the code and documentation target the `mcp==2.3.0` API.
   - The native Rust server (`rust/`) implements `stdio` only; `streamable-http` and `sse` remain Python-only. `cargo` is not installed on every host (including this one), so `scripts/launch_mcp.py` falls back to the Python server unless a release binary already exists.
   - The Rust and Python servers do not expose identical tool names: the Rust server has `knowledge_query`, `system_health`, `batch_investigate`, `verify_and_store` and `batch_verify_lean`, while the Python server has only the 18-tool surface (`knowledge_search`/`knowledge_dependencies` instead of `knowledge_query`). Clients must probe `tools/list` rather than assume one surface.
   - Lean-backed Rust tests in `rust/crates/mathmind-lean/tests/` detect a missing Lean executable and return early with a skip message; a skip is not a pass.

---

## 2. Security & Containment

4. **Authentication Is Optional; Network Exposure Is Fail-Closed**:
   - REST and MCP HTTP/SSE refuse to bind to a non-loopback address unless `MATHMIND_API_TOKEN` is set. `MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1` is an explicit, logged override that exposes every capability without authentication; loopback remains the default trust boundary.
   - When the token is set, every REST HTTP route except `/api/v1/health` and CORS preflight (including root `/health` and the API docs) and MCP HTTP/SSE require a bearer token; MCP `stdio` is local trust with no network listener.
   - A loopback `Host`/`Origin` validation middleware mitigates DNS-rebinding and browser CSRF, but there is no per-user identity, authorization model or rate limiting, so any local process that can reach the port is trusted once a request is sent.

5. **Sandboxes Are Defence-in-Depth, Not OS Security Boundaries**:
   - The Level-1/Level-2 sandboxes and the worker runner are Python-level allowlists plus process isolation. Untrusted children run with the host user's privileges; no restricted token, AppContainer, or OS-level filesystem/network isolation is applied.
   - Win32 Job Objects (memory limit, process-tree kill) are only active on Windows. On Linux/macOS, containment relies on `python -I -S` isolation, the capability allowlist, wall-clock timeouts, and output caps.
   - `execution_mode="in_process"` cannot interrupt a running thread and is **not** a security or timeout boundary; it is intended for tests.

6. **Lean Verification Limits**:
   - Lean source is untrusted code. The verifier rejects execution-capable commands lexically, validates `theorem_name`, proves declaration provenance with a Lean probe, separates audit output behind a per-run sentinel, and runs Lean under a timeout/output cap/Job Object. The lexical filter is a deny-list, not a formal guarantee of non-executability.
   - Statement checking now elaborates `expected_statement` in a clean context (source imports only, `pp.notation false`) and compares core-syntax prints; a notation-enabled fallback remains for statements that only elaborate against source-declared names, and the comparison is still normalized pretty-printed text rather than elaborated `Expr` equality.
   - Lean runs are admission-controlled by a process-wide semaphore (`MATHMIND_MAX_CONCURRENT_LEAN`, default 4) and accept a `CancellationToken` polled every 50 ms; the synchronous REST and MCP verify paths now construct a request-scoped token that is cancelled on client disconnect or server shutdown.
   - `Mathlib.Tactic`/`Meta` remain rejected as direct imports, but this is a lexical import filter, not a tactic closure: permitted Mathlib modules can transitively expose tactics. The actual Lean enforcement boundary is the Stage-1 deny-list (for example `native_decide`, `set_option` and `Lean.ofReduceBool` are rejected) plus the axiom audit, which flags any non-standard axiom. Many tactic-heavy real-world statements still cannot be checked.

7. **API Request Limits**:
   - HTTP request bodies are capped at **2 MiB** (`MAX_REQUEST_BODY_BYTES`); larger requests receive HTTP 413 (`PAYLOAD_TOO_LARGE`). This bounds, but does not eliminate, memory pressure from many concurrent requests.
   - Knowledge bundle checksums are **integrity-only**, not authenticity: they detect accidental corruption, not a malicious bundle. Imported artifacts are therefore never trusted; claims are re-verified locally.

8. **Resource Enforcement Is Partial**:
   - `ResourceBudget.max_cpu_time_s` is declared but not enforced; `max_iterations` is honoured by only some operators. `max_memory_mb` defaults to 1024 (range 32–2048) and is enforced by the Windows Job Object only.
   - Operator concurrency is bounded by a configurable semaphore and Lean verification by a process-wide semaphore (default 4), but there is no retention policy for the growing `jobs` / `operator_executions` tables.

---

## 3. Mathematical & Symbolic Boundaries

9. **Level 1 Expression Parser Scope (`core/sandbox.py`)**:
   - Enforces `MAX_INPUT_LENGTH = 4096`, `MAX_AST_DEPTH = 32`, `MAX_AST_NODES = 256`, `MAX_EXPONENT_MAGNITUDE = 1000`, `MAX_SYMPY_OPS = 512`, and `MAX_SYMPY_DEPTH = 32`.
   - Rejects Unicode calculus/logic/set-builder symbols (`∫`, `∑`, `∏`, `∀`, `∃`, `∈`, `⇒`, …) with an explicit `UnsupportedNotationError` rather than silently misparsing them.
   - Rejects `==` in `split_equation` (use single `=` for equations) and nested `=` inside parentheses/brackets.
   - Symbolic exponents (`x**(10**9)`) are not fully bounded by the AST guard; the worker budget is the mitigation.

10. **Finite Search & Invariant Degree Bounds**:
    - Module C polynomial invariant search supports `max_degree` in `1..4` and `modulus` in `2..10007`.
    - Module F bounded exhaustive conjecture search (`search_bound` `1..500`, `trials` `1..50000`) can **refute** false conjectures with concrete witnesses, confirm symbolic identities via SymPy, or check finite domains — but cannot independently prove universal statements over infinite sets (`CANDIDATE` until Lean 4 kernel verification).

11. **Automated Lean 4 Proof Synthesis Scope**:
    - Module C (`discover_invariants`) and Operator 10 (`generate_intermediate_lemmas`) export Lean-4-ready signatures and skeletons (`formalizable_lean`); non-trivial proofs beyond basic decidable/core `Nat` tactics require user or calling-agent tactic completion before `POST /api/v1/verify/lean`.

12. **Cross-Domain & Bundled Knowledge Import**:
    - Exporting `VERIFIED_KNOWLEDGE` and importing it where Lean 4 is unavailable (or where the theorem relies on missing libraries) triggers automatic epistemic downgrade to `CANDIDATE_KNOWLEDGE` (`downgraded_ids`) rather than trusting unverified remote flags.

---

## 4. Test & Release Status

13. **Test Suite State**: The suite now collects **173 tests** (`uv run pytest tests/ --collect-only -q`, 2026-12-20): the 165-test Wave 13 tree plus 8 packaging tests for the launcher, plugin and skills. Wave 21 (2026-12-20) ran the full suite on this tree: **`173 passed` in 389.81 s**, with `uv run ruff check .` clean. Cycle 6 (2026-12-20) re-ran the full release surface on the Wave 13 tree: the technical review recorded `165 passed` in 382.58 s and the release audit `165 passed` in 387.44 s (`docs/reviews/cycle6_tech_review.md`, `cycle6_release_review.md`), Ruff clean; the independent test run recorded `1 failed, 164 passed` in 376.42 s (`docs/reviews/cycle6_test_run.md`). The single failure is the timing-sensitive regression `test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks`, which races a 0.3 s cancellation timer against Lean startup and reads the shared `lean_workspace/.tmp_checks` directory (open as `C6-R-H-02`); it is a test-harness race, not evidence that cancellation itself is broken. Frontend typecheck, 15 Vitest tests and the production build still pass. The `152 passed` Cycle 5 run is superseded history. The full suite must be deterministically green before tagging.
14. **Release Gate & Git Provenance**: Cycle 4 and Cycle 5 both completed with 0 Critical and 0 new High findings, so the two consecutive clean independent review-and-regression cycles required by the release gate are complete (`docs/reviews/cycle4_*.md`, `docs/reviews/cycle5_*.md`). Cycle 6 (2026-12-20) re-reviewed the Wave 13 tree: the technical review returned **PASS on the Critical/High gate** (0 Critical, 0 High), while the release audit raised 2 new High (`C6-R-H-01` uncommitted/unpublished release artifacts, `C6-R-H-02` non-deterministic cancellation regression), 2 Medium (`C6-R-M-01`, `C6-R-M-02`) and 3 Low; Wave 15 resolved `C6-R-M-01`, `C6-R-M-02` and `C6T-01`. The repository is published at `https://github.com/rajveersinh-is-dev/MathMind` (remote `origin`) with the commits pushed individually, closing `H-05`. Wave 13 resolved `C5T-01`–`C5T-13`, `C4T-01`, `C4T-02`, `C3T-03`–`C3T-06`, `C2T-07`, `C2T-09` and `C2T-10`; carried Medium/Low findings (including `C2T-17`, `C4T-03`, `ARCH-09` and `ARCH-10`) remain in `docs/ISSUE_LEDGER.md`.
