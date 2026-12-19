# MathMind Known Limitations

This document records honest technical, mathematical, security, and host-environment limitations of **MathMind**.

---

## 1. Host Environment & External Dependencies

1. **Mathlib Is Not Pre-Cached Locally (`mathlib_available: false`)**:
   - The host provides Lean and Lake through elan (observed Lean 4.37.x on the development host; `lean_workspace/lean-toolchain` pins the workspace toolchain).
   - Mathlib is **not** cached in `lean_workspace/.lake/packages/mathlib`. To keep offline builds and clean-room validation reproducible without multi-gigabyte network fetches, `lean_workspace/` (`MathMindLean`) targets Lean 4 core/`Init`/`Std`.
   - `ExecutionEnvironment.mathlib_available` and `/api/v1/health` probe this dynamically and report `false` unless Mathlib is explicitly added to `lean_workspace/`.
   - Theorems requiring Mathlib tactics (`ring`, `linarith`, `nlinarith`, real analysis) cannot be elaborated until Mathlib is configured; standalone `Nat`/`Int`/core proofs (`simp`, `omega` where supported, `exact`, `decide`, `rfl`, `Nat.*`) verify cleanly.

2. **No External LLM API Keys Configured on Host**:
   - `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, and `GEMINI_API_KEY` are absent from the host environment.
   - MathMind's core reasoning engines (Modules A–H, Operators 1–11, Orchestrator) are strictly algorithmic and never depend on LLMs.
   - Benchmark Configurations (A)/(B)/(C) run deterministic local algorithmic/retrieval agents; optional OpenAI-compatible HTTP support exists only if an explicit key is supplied at runtime.

3. **Toolchain Drift Between Host and Repository**:
   - `.python-version` pins Python 3.15 while `pyproject.toml` allows `>=3.12,<3.16`; CI installs 3.15 to match.
   - The host default Lean may be newer than the toolchain pinned by `lean_workspace/lean-toolchain`; only the workspace pin is authoritative for `lake build`.
   - `pyproject.toml` declares `mcp>=2.0.0` while the code and documentation target the `mcp==2.3.0` API.

---

## 2. Security & Containment

4. **Authentication Is Optional; Network Exposure Is Fail-Closed**:
   - REST and MCP HTTP/SSE refuse to bind to a non-loopback address unless `MATHMIND_API_TOKEN` is set. `MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1` is an explicit, logged override that exposes every capability without authentication; loopback remains the default trust boundary.
   - When the token is set, REST `/api/v1/*` (except health) and MCP HTTP/SSE require a bearer token; MCP `stdio` is local trust with no network listener.
   - There is no per-user identity, authorization model, rate limiting, or `Host`/`Origin` validation (CSRF/DNS-rebinding hardening), so any local process or browser page that can reach the port is trusted once a request is sent.

5. **Sandboxes Are Defence-in-Depth, Not OS Security Boundaries**:
   - The Level-1/Level-2 sandboxes and the worker runner are Python-level allowlists plus process isolation. Untrusted children run with the host user's privileges; no restricted token, AppContainer, or OS-level filesystem/network isolation is applied.
   - Win32 Job Objects (memory limit, process-tree kill) are only active on Windows. On Linux/macOS, containment relies on `python -I -S` isolation, the capability allowlist, wall-clock timeouts, and output caps.
   - `execution_mode="in_process"` cannot interrupt a running thread and is **not** a security or timeout boundary; it is intended for tests.

6. **Lean Verification Limits**:
   - Lean source is untrusted code. The verifier rejects execution-capable commands lexically, validates `theorem_name`, proves declaration provenance with a Lean probe, separates audit output behind a per-run sentinel, and runs Lean under a timeout/output cap/Job Object. The lexical filter is a deny-list, not a formal guarantee of non-executability.
   - Statement checking now elaborates `expected_statement` in a clean context (source imports only, `pp.notation false`) and compares core-syntax prints; a notation-enabled fallback remains for statements that only elaborate against source-declared names, and the comparison is still normalized pretty-printed text rather than elaborated `Expr` equality.
   - Lean runs are admission-controlled by a process-wide semaphore (`MATHMIND_MAX_CONCURRENT_LEAN`, default 4) and accept a `CancellationToken` polled every 50 ms; the synchronous REST/MCP verify routes do not construct a request-scoped token, so client-disconnect cancellation remains absent there.
   - No Mathlib means many real-world statements cannot be checked at all.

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

13. **Test Suite State**: The previously known failure (`ISS-019`, a stale `max_memory_mb == 512` assertion) is fixed; `tests/unit/test_schemas_and_enums.py` passes (4 passed, 2026-12-19). Cycle 5 re-ran the full release surface on 2026-12-19: `152 passed` backend tests (`docs/reviews/cycle5_test_run.md`, 172.15 s; corroborated at 171.20 s and 169.76 s by the Cycle 5 technical and release reviews), Ruff clean, frontend typecheck PASS, 15 Vitest tests PASS and the production build PASS (46 modules). The full suite remains the release authority and must be green before tagging.
14. **Release Gate & Git Provenance**: Cycle 4 and Cycle 5 both completed with 0 Critical and 0 new High findings, so the two consecutive clean independent review-and-regression cycles required by the release gate are complete (`docs/reviews/cycle4_*.md`, `docs/reviews/cycle5_*.md`). The local Git repository is initialized with atomic milestone commits M1–M9, closing `H-05` locally. Remote GitHub push cannot be performed from this host: the `gh` CLI is not installed, `GITHUB_TOKEN`/`GH_TOKEN` are absent, and no remote URL is configured. This is recorded as an honest host limitation, not a project defect. Carried Medium/Low findings remain in `docs/ISSUE_LEDGER.md`.
