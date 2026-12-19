# Cycle 2 Independent Release & Benchmark Audit

**Project**: MathMind (`C:\Users\davea\OneDrive\Desktop\MathMind`)
**Cycle**: 2 (independent review cycle executed after the Wave 3 documentation pass)
**Audit date**: 2026-12-19
**Auditor**: Release & Benchmark Auditor (independent, Cycle 2)
**Scope**: `benchmarks/`, `demos/`, `tests/`, `docs/`, `README.md`, `BENCHMARKS.md`, `SECURITY.md`, `LIMITATIONS.md`, `LICENSE`, `.github/workflows/ci.yml`
**Mode**: Review-only. No source file was modified. This report is the only file created by this audit.

---

## 0. Verdict

**NOT RELEASE-READY. The release gate is NOT MET.**

| Severity | Count in this report | Release impact |
| :--- | :---: | :--- |
| **Critical** | **0** | None observed |
| **High** | **5** | **Blocks release** |
| High, deferred by audit brief (Git provenance `H-05`) | 1 | Deferred to the end-of-cycle commit step |
| **Medium** | **10** | Should be fixed or explicitly waived |
| **Low** | **9** | Cleanup / documentation |

The five unresolved High findings are:

1. `C2-H-01` — the backend test suite **fails** on the current tree (`ISS-019`), so the `backend-tests` CI job is red.
2. `C2-H-02` — `FINAL_REPORT.md` is **missing** (`H-06`), although `CONTRIBUTING.md` requires it.
3. `C2-H-03` — `ARCH-03`: one cold worker subprocess per operator call (performance).
4. `C2-H-04` — `ARCH-07`/`W1-07` partial: Lean verification has no cancellation token and no per-endpoint concurrency cap.
5. `C2-H-05` — `W1-09`: no authentication on the MCP server; REST authentication is optional only, and non-loopback binds are warned about, not rejected.

`H-05` (no Git repository/commit history) is also High but is **excluded from the blocking count** by the audit brief; it is scheduled for the end-of-cycle commit step.

No Critical defect (anti-conflation breach, sandbox escape, fabricated metric) was observed in this cycle. All Wave-1 Critical findings have Wave-2 repairs pinned by regression tests; the full suite passed every regression module.

---

## 1. Scope, Method & Environment

### 1.1 Method

Every claim below was checked against the working tree by direct inspection and by executing the project's own commands. Where a benchmark claim was checked, it was compared against the JSON report itself (not against prose). The audit did **not** run `scripts/clean_room_verify.ps1` because that script writes into the repository (see `C2-M-07`).

### 1.2 Environment observed during the audit

| Item | Value |
| :--- | :--- |
| Python | 3.15.2 (`.venv`) |
| pytest | 9.2.0 |
| ruff | 0.17.7 |
| Node / npm | v26.14.0 / 11.21.3 |
| Lean (host default) | 4.37.1 |
| Lake | 5.0.0 (Lean 4.37.1) |
| `lean_workspace/lean-toolchain` | `leanprover/lean4:v4.37.0` |
| `mcp` | 2.3.0 |
| Platform | Windows 11 |

---

## 2. Reproduced Evidence

All results below were produced against the current tree during this audit.

| Check | Command | Result |
| :--- | :--- | :--- |
| Ruff lint | `.venv\Scripts\python.exe -m ruff check backend tests benchmarks demos examples` | **PASS** — `All checks passed!` (exit 0) |
| Backend tests | `.venv\Scripts\python.exe -m pytest tests/ -q` | **FAIL** — `1 failed, 105 passed in 146.69s` (106 collected, exit 1) |
| Test collection | `.venv\Scripts\python.exe -m pytest tests/ --collect-only -q` | 106 tests collected |
| Frontend typecheck | `npm run typecheck` (`frontend/`) | **PASS** (exit 0) |
| Frontend tests | `npm test -- --run` (`frontend/`) | **PASS** — 15 tests in 4 files |
| Frontend build | `npm run build` (`frontend/`) | **PASS** — 46 modules, exit 0 |
| Lean workspace | `lake build` (`lean_workspace/`) | **PASS** — `Build completed successfully (7 jobs).` (exit 0) |
| Lockfile consistency | `uv lock --check` | **PASS** (exit 0) |
| MCP surface | `backend/mathmind/mcp/server.py` | 18 tools (11 operators + 7 service tools), 2 resources — matches `MCP_INTEGRATION.md` |
| Frontend views | `frontend/src/views/` | 10 view files — matches `README.md` |
| Engines / operators | `backend/mathmind/engines/`, `operators/registry.py` | 8 engines (A–H), 11 operators — matches `README.md` |
| Security constants | imported from code | Level-1 `4096/32/256/1000/32/512`; Level-2 defaults `256 MB / 5.0 s / 262144 B`; API body cap `2097152` — all match `SECURITY.md` |
| Dataset composition | JSON inspection | 16 seed items (13 CANDIDATE, 3 VERIFIED); each split 20 tasks with the documented 7-category composition and 12/5/3 expected-status composition |
| Generator determinism | in-memory rerun of `generate_synthetic_heldout(20261215)` | Byte-equal to the checked-in `synthetic_heldout.json` |
| Non-leak invariant | `verify_zero_fingerprint_overlap([...])` | `disjoint=True`, 0 overlaps (16 seed / 20 public / 20 held-out); public↔held-out fingerprint overlap also 0 |

### 2.1 Exact failing-test output (`C2-H-01`)

```
tests/unit/test_schemas_and_enums.py:95: AssertionError
>       assert budget.max_memory_mb == 512
E       assert 1024 == 512
E        +  where 1024 = ResourceBudget(max_wall_time_s=15.0, max_cpu_time_s=10.0,
E                    max_memory_mb=1024, max_iterations=5000, max_output_bytes=262144).max_memory_mb
1 failed, 105 passed in 146.69s (0:02:26)
```

Root cause: `backend/mathmind/core/schemas.py:58` now defaults `max_memory_mb` to `1024` (`ge=32, le=2048`), while `tests/unit/test_schemas_and_enums.py:95` still asserts `512`.

### 2.2 Benchmark report stability observed during the audit

When this audit started, `benchmarks/results/latest_report.json` was `rep_a565f7f36756` (created `2026-12-19T10:26:04Z`). During the audit it was **overwritten** by a concurrent full run, `rep_5c8d01e28044` (`2026-12-19T14:08:52Z`, 360 task results, A/B/C + all 6 ablations), and a new `rep_5c8d01e28044.json` appeared.

This audit did not invoke the benchmark CLI. The new report has exactly the shape produced by `benchmarks.runner` with default arguments, i.e. the run performed by `scripts/clean_room_verify.ps1:283` (`uv run python -m benchmarks.runner --output <temp> --include-ablations`), whose `--output` does not prevent `_persist_report` from writing into `benchmarks/results/` (`benchmarks/runner.py:280-303`). This is direct evidence that `C2-M-07` (results directory mutability / `M-08`) is still open.

Because of that change, every benchmark claim in §6 was checked against **all three** recent full reports (`rep_95a2101a4d46`, `rep_a565f7f36756`, `rep_5c8d01e28044`). All capability metrics are identical across the three; only latencies, durations, timestamps and report IDs differ.

---

## 3. Findings

### 3.1 Critical

**None observed in this cycle.**

The Wave-1 Critical findings (sandbox escape `ISS-008`, `sympify` RCE `ISS-009`, Lean audit spoofing `ISS-010`, `#eval` execution `ISS-011`, forged imported artifact `ISS-013`, artifact/claim binding `ISS-014`) are repaired and pinned by `tests/regression/test_wave2_repairs.py`, which passed in the full run. No live reproduction was found.

---

### 3.2 High

#### C2-H-01 — The backend test suite fails; the `backend-tests` CI job is red (`ISS-019`)

- **Evidence**: `.venv\Scripts\python.exe -m pytest tests/ -q` → `1 failed, 105 passed in 146.69s`, exit code 1 (§2.1). The failure is `tests/unit/test_schemas_and_enums.py::test_resource_budget_defaults_and_bounds`, asserting the pre-Wave-2 `max_memory_mb == 512` against the current default `1024` (`core/schemas.py:58`).
- **CI impact**: `.github/workflows/ci.yml:55-58` runs `uv run pytest tests/ -v --tb=short` in `backend-tests` on both `ubuntu-latest` and `windows-latest`, so both jobs fail on every push/PR.
- **Documented**: `LIMITATIONS.md:75`, `docs/ISSUE_LEDGER.md:51` (`ISS-019`, **Open**), `docs/DEVELOPMENT_LOG.md:124,138`.
- **Impact**: a release cannot be certified from a red CI; the project's own severity definition classifies a test/build failure as High.
- **Action**: change the assertion to `1024` (and keep the bounds assertions), then rerun the full suite and confirm exit 0.

#### C2-H-02 — `FINAL_REPORT.md` is missing (`H-06`)

- **Evidence**: `glob **/FINAL_REPORT.md` → no files. Required by `CONTRIBUTING.md:13` ("`FINAL_REPORT.md` must reflect real measured executions only") and by the M9 entry of `scripts/atomic_commits.ps1`.
- **Impact**: the release has no consolidated, auditable statement of measured results, environment, verification counts and known limitations.
- **Action**: write it from the checked-in reports and the evidence in this audit (never from unmeasured numbers), then commit it with the release.

#### C2-H-03 — `ARCH-03`: one cold worker subprocess per operator call

- **Evidence**: `backend/mathmind/core/worker_runner.py:429-465` creates a fresh temporary directory and a new `python -m mathmind.core.worker_runner` process for every call; there is no worker pool or reuse. Wave 1 measured ~2.26 s overhead per operator call. Not re-measured this cycle.
- **Impact**: the shipped default execution mode pays a large fixed cost per operator; the benchmark does not see it because it runs `in_process` (see `C2-M-04`).
- **Ledger**: `docs/ISSUE_LEDGER.md:76` (**Open**).
- **Action**: pool or reuse workers, or explicitly waive the performance target with a measured budget.

#### C2-H-04 — `ARCH-07`/`W1-07` partial: Lean verification has no cancellation and no per-endpoint concurrency cap

- **Evidence**: `backend/mathmind/verification/lean_backend.py::_run_lean_process` accepts only a timeout (`timeout_s`), and no `cancellation_token` exists anywhere in the file. A `asyncio.Semaphore` exists only in `operators/job_manager.py:98-104`; the Lean verify endpoint has no equivalent cap. `SECURITY.md:80` explicitly states "There is no cancellation token threaded into Lean verification."
- **Impact**: a long-running verification cannot be cancelled and parallel Lean runs are unbounded.
- **Ledger**: `docs/ISSUE_LEDGER.md:80` (**Partial**).
- **Action**: thread a cancellation token through `_run_lean_process` and add a concurrency semaphore around the verify endpoint.

#### C2-H-05 — `W1-09`: authentication gap (MCP unauthenticated; REST optional only)

- **Evidence**: `backend/mathmind/mcp/server.py` contains no token/auth handling. The REST API has an **optional** bearer token (`backend/mathmind/api/app.py:346-347`, documented in `API_REFERENCE.md:9-19`), and a non-loopback bind without a token only logs a warning (`_warn_if_unauthenticated_remote_bind`, `app.py:68-77`). `SECURITY.md:9` and `LIMITATIONS.md:30` describe the system as having no authentication.
- **Impact**: anyone who can reach the port can execute operators, Lean code and knowledge writes. The loopback bind is the only boundary.
- **Ledger**: `docs/ISSUE_LEDGER.md:219` (**Open**; partially mitigated since the finding was written).
- **Action**: either require a token for non-loopback binds (fail closed), or explicitly accept and document the trust model as a release waiver.

> **Deferred High (`H-05`)**: there is still no `.git` directory or commit history (`docs/ISSUE_LEDGER.md:288`). Per the audit brief this is deferred to the end-of-cycle commit step and is not counted above.

---

### 3.3 Medium

#### C2-M-01 — `BENCHMARKS.md` does not match `benchmarks/results/latest_report.json`

- **Evidence**: `BENCHMARKS.md:3-8` states it reports `latest_report.json` with `report_id rep_95a2101a4d46`, created `2026-12-19T10:16:10Z`. At audit start `latest_report.json` was `rep_a565f7f36756` (10:26:04Z); it is now `rep_5c8d01e28044` (14:08:52Z). Latency cells are stale:
  - A `0.271` vs `0.267` / `0.251`;
  - B `4.866` vs `4.474` / `3.996`;
  - C `634.087` vs `635.682` / `605.372`;
  - every ablation latency also differs (e.g. `C_no_module_g` `645.542` vs `779.599` / `769.453`).
- **What does match**: accuracy, solved counts, verified rate/count, refutation accuracy, false-promotion rate, per-split accuracy, ablation accuracies, Lean task count, axiom sets and the complete failure-analysis table.
- **Impact**: a reader cannot tell which report the document describes; provenance is lost (`M-05`, `M-07`).
- **Action**: regenerate `BENCHMARKS.md` from the current `latest_report.json`, pin its `report_id`/`created_at`, and state that latencies are single-run noise.

#### C2-M-02 — `SECURITY.md` / `LIMITATIONS.md` say "no authentication", but REST bearer authentication is implemented

- **Evidence**: `SECURITY.md:9` ("have no authentication or authorization"), `LIMITATIONS.md:30` ("No Authentication; Loopback Is the Boundary") versus `app.py:346-347` (`BearerTokenAuthMiddleware` when `MATHMIND_API_TOKEN` is set), `core/config.py:32,70` and `API_REFERENCE.md:9-19`. The MCP server indeed has no authentication.
- **Impact**: the security model understates the REST control and overstates uniformity across the two interfaces; `W1-09`'s ledger status is stale as a result.
- **Action**: document optional REST bearer auth and the (absent) MCP auth separately, and update `W1-09`.

#### C2-M-03 — Documented test-suite size is stale

- **Evidence**: `LIMITATIONS.md:75` and `docs/DEVELOPMENT_LOG.md:138` report `122 passed, 1 failed` (123 tests). This audit collected **106** tests and ran `105 passed, 1 failed`. With no Git history, the cause of the 17-test difference cannot be determined.
- **Impact**: the release evidence in `LIMITATIONS.md`/`DEVELOPMENT_LOG.md` no longer describes the tree.
- **Action**: after fixing `C2-H-01`, record the exact fresh count and command in the docs.

#### C2-M-04 — Config C is benchmarked with `in_process` execution while the docs claim sandboxed execution

- **Evidence**: `benchmarks/agents.py:995,1078` call `orchestrate_reasoning(..., execution_mode="in_process")`, and `agents.py:719` uses `invoke_operator(..., execution_mode="in_process")` for ablations. `BENCHMARKS.md:56-59` lists "sandboxed execution" for Config C. The report's `environment.sandboxed` is `false`. `SECURITY.md:64` states `in_process` is **not** a security boundary.
- **Impact**: benchmark latency measures a mode that is not the shipped default (`subprocess` with Win32 Job Object), and the word "sandboxed" overstates what was exercised.
- **Action**: either benchmark the default subprocess mode or label the mode explicitly in `BENCHMARKS.md` and the report metadata.

#### C2-M-05 — The ablation harness reimplements the orchestrator loop

- **Evidence**: `benchmarks/agents.py:637-767` defines `_run_ablation_orchestration`, which imports private helpers from `orchestrator/engine.py` (`_build_operator_input`, `_init_context`, `_update_context_from_output`, lines 36-41) and reimplements the step loop, while Config C calls the real `orchestrate_reasoning`. Ablation deltas therefore compare two code paths, not only a disabled module.
- **Impact**: ablation deltas are confounded by implementation drift; this is the `M-15`/Wave-1 §4.2 concern.
- **Action**: implement ablations as the real orchestrator with a disabled-operator filter, and assert equivalence when the filter is empty.

#### C2-M-06 — Benchmark saturation and missing statistics

- **Evidence**: Config C is `40/40 = 1.0` on every recent report; n = 40, one seed, no confidence intervals, no repeated runs (`BENCHMARKS.md:88-114`). Latency differs across reports by ~5-20% while the docs quote a single run.
- **Impact**: the suite cannot discriminate further improvement in C, and ablation deltas (one task = 2.5 points) are not tested for significance (`M-01`).
- **Action**: add harder tasks, multiple seeds and Wilson/bootstrap intervals, and report latency as a median over repeats.

#### C2-M-07 — The results directory is mutable; checked-in reports are not pinned (`M-05`, `M-08`)

- **Evidence**: §2.2 above. `benchmarks/runner.py:280-303` always writes `<report_id>.json` and `latest_report.json` into `benchmarks/results/`, regardless of the CLI `--output` path. Six reports are checked in and `latest_report.json` changed during this audit.
- **Impact**: the release evidence can silently change; a "latest" report is not a stable artifact; the clean-room script cannot honestly claim to leave the tree untouched.
- **Action**: add a `--no-persist`/results-dir option, use it in clean-room runs, and assert the tree is unchanged afterwards.

#### C2-M-08 — Ledger says `INV-01` is open, but the code now rejects multi-branch recurrences

- **Evidence**: `docs/ISSUE_LEDGER.md:134` lists `INV-01` as **Open** ("multi-branch recurrences silently pick `solutions[0]`"). `engines/invariant.py:187-192` now raises `UnsupportedNotationError` when more than one solution exists, before `solutions[0]` is used.
- **Impact**: the ledger overstates the open High backlog; the gate status cannot be trusted if dispositions are stale.
- **Action**: re-verify and mark `INV-01` resolved (with its pinning test), and audit the ledger for other stale dispositions.

#### C2-M-09 — CI does not exercise the full release surface

- **Evidence**: `.github/workflows/ci.yml` runs lint + pytest + Lean-backed pytest + frontend checks. It never runs `demos/run_all_demos.py` as a CLI, the benchmark CLI with ablations, the examples as programs, `scripts/clean_room_verify.ps1`, or any coverage measurement (`M-09`).
- **Impact**: demos, benchmark persistence, examples and clean-room behavior can regress silently.
- **Action**: add a Windows job for demos/benchmark/examples and a scheduled clean-room job; add coverage with a floor.

#### C2-M-10 — Host-specific absolute path in shipped docs and scripts

- **Evidence**: `README.md:45`, `CONTRIBUTING.md:29`, `backend/mathmind/core/config.py` defaults and the PowerShell scripts hard-code `C:\Users\davea\.elan\bin` (`M-10`).
- **Impact**: the documented quick start only works on this host/user.
- **Action**: use PATH discovery with a `MATHMIND_ELAN_BIN` override, and make the docs platform-neutral.

---

### 3.4 Low

| ID | Finding | Evidence | Action |
| :--- | :--- | :--- | :--- |
| `C2-L-01` | README still calls `BENCHMARKS.md` a draft | `README.md:88` says "Draft — final numbers in M9" while `BENCHMARKS.md:3` says "Status: measured" | Update the index row |
| `C2-L-02` | `LICENSE` is not referenced by `README.md` or `pyproject.toml` | MIT `LICENSE` exists; no `license` field or README mention | Add a license field/section |
| `C2-L-03` | Bibliography editing artifact | `docs/REFERENCES.md:62` still contains "wait: $n=41 \implies 41^2$" and a garbled Euler statement | Rewrite the Euler-polynomial sentence |
| `C2-L-04` | Report metadata inconsistent with the verifier | Report `environment.lean_version` is the host 4.37.1 while `lean_workspace` pins 4.37.0; `environment.sandboxed=false` while ablation metadata hardcodes `sandboxed=True` (`agents.py:757`) | Record the actual toolchain/execution mode |
| `C2-L-05` | MCP dependency drift | `pyproject.toml:19` declares `mcp>=2.0.0`; code/docs target 2.3.0 (`LIMITATIONS.md:23`); `uv.lock` pins 2.3.0 | Tighten to `>=2.3,<3` |
| `C2-L-06` | Frontend test depth | 15 Vitest tests for 10 views | Add per-view tests |
| `C2-L-07` | CI supply-chain hygiene | Actions pinned by tag (`checkout@v4`, `setup-uv@v5`, …); no top-level `permissions:` block | Pin by SHA; least-privilege permissions |
| `C2-L-08` | `--seed` does not regenerate the datasets | `benchmarks/runner.py` loads static JSON; the seed only affects operator randomness | Document or regenerate from the seed |
| `C2-L-09` | Lean benchmark datasets still ship complete proofs | All 6 Lean tasks still contain `lean_spec.lean_source`; `_synthesize_lean_formalization` ignores it today (`agents.py:916-944,1014-1016`), but no test prevents future reuse | Remove the proofs or add a guard test |

---

## 4. Carried-over Ledger High Items

This table checks every High item the ledger still lists as open/partial against the current tree.

| Ledger ID | Ledger status | Current state | This audit |
| :--- | :--- | :--- | :--- |
| `ARCH-03` | Open (`ISSUE_LEDGER.md:76`) | Per-call subprocess still present (`worker_runner.py:429-465`) | **Open** → `C2-H-03` |
| `ARCH-07` / `W1-07` | Partial (`:80`, `:217`) | Containment present; no cancellation token, no Lean concurrency cap | **Open** → `C2-H-04` |
| `INV-01` | Open (`:134`) | Multi-branch now rejected (`invariant.py:187-192`) | **Fixed in code**, ledger stale → `C2-M-08` |
| `W1-09` | Open (`:219`) | MCP unauthenticated; REST token optional; remote bind warned only | **Open** → `C2-H-05` |
| `H-05` | Open (`:244`) | No `.git` directory | **Open**, deferred by brief |
| `H-06` | Open (`:245`) | No `FINAL_REPORT.md` | **Open** → `C2-H-02` |
| `ISS-019` | Open (`:51`) | Test still asserts 512, code defaults 1024 | **Open** → `C2-H-01` |

The ledger's own gate statement (`docs/ISSUE_LEDGER.md:5-7`) requires **zero unresolved Critical or High** findings across two consecutive independent cycles. With at least five High findings unresolved (excluding the deferred Git item), the gate is not met by inspection.

---

## 5. Documentation vs Implementation Matrix

| Document | Claim | Actual state | Verdict |
| :--- | :--- | :--- | :--- |
| `README.md:3,30-32,86` | 8 engines, 11 operators, 18 MCP tools/2 resources, 10 views | Verified in code | **Match** |
| `README.md:32,48` | REST at `127.0.0.1:8000`, frontend at `127.0.0.1:5173` | `api/app.py:419-420`, `frontend/vite.config.ts:8-16` | **Match** |
| `README.md:31` | "Lean 4.37.0 kernel audit" | Workspace pins 4.37.0; host default 4.37.1 | Match for verifier, drift in report metadata (`C2-L-04`) |
| `README.md:45` | elan path `C:\Users\davea\.elan\bin` | Host-specific | `C2-M-10` |
| `README.md:88` | `BENCHMARKS.md` is a draft | It is measured | `C2-L-01` |
| `MCP_INTEGRATION.md:3,25-53` | MCP 2.3.0, 18 tools, 2 resources | Verified (mcp 2.3.0 installed) | **Match** |
| `BENCHMARKS.md:3-8` | Reports `latest_report.json` = `rep_95a2101a4d46` | Latest is `rep_5c8d01e28044` (was `rep_a565f7f36756`) | **Mismatch** (`C2-M-01`) |
| `BENCHMARKS.md:88-114` | Latency cells | Differ from every recent report | **Mismatch** (`C2-M-01`) |
| `BENCHMARKS.md:88-167` | Accuracy, verified, refutation, false promotion, per-split, ablation accuracy, Lean count, axioms, failure analysis | Reproduced exactly from the report JSON | **Match** |
| `BENCHMARKS.md:21-33` | Dataset composition and 360 evaluations | Reproduced from dataset JSON and report | **Match** |
| `BENCHMARKS.md:56-59` | Config C includes "sandboxed execution" | Runs `in_process`; report says `sandboxed: false` | **Mismatch** (`C2-M-04`) |
| `SECURITY.md:9`, `LIMITATIONS.md:30` | No authentication at all | REST has optional bearer auth; MCP has none | **Partial mismatch** (`C2-M-02`) |
| `SECURITY.md:19-31,51-54,65-67,75-80,97` | Sandbox/Lean/body-limit constants and residual risks | Verified against code | **Match** |
| `LIMITATIONS.md:9-12` | Mathlib absent, no LLM keys, toolchain drift | Verified (`mathlib_available=false`, report notes, versions) | **Match** |
| `LIMITATIONS.md:33-49` | Defence-in-depth limits, no auth, partial budgets | Verified | **Match** |
| `LIMITATIONS.md:75` | "122 passed, 1 failed" | 105 passed, 1 failed (106 collected) | **Mismatch** (`C2-M-03`) |
| `LIMITATIONS.md:76` | Release gate not met | Still true | **Match** |
| `CONTRIBUTING.md:13` | `FINAL_REPORT.md` must reflect measurements | File missing | **Mismatch** (`C2-H-02`) |
| `docs/REFERENCES.md:62` | Euler polynomial citation | Contains editing artifact | `C2-L-03` |
| `LICENSE` | MIT license | Present, valid | **Match** (but unreferenced, `C2-L-02`) |

---

## 6. Benchmark Verification Detail

Compared `BENCHMARKS.md` against `benchmarks/results/latest_report.json` (`rep_5c8d01e28044`) and the two preceding full reports (`rep_a565f7f36756`, `rep_95a2101a4d46`).

| Metric group | `BENCHMARKS.md` | Report | Verdict |
| :--- | :--- | :--- | :--- |
| Report identity (`report_id`, `created_at`) | `rep_95a2101a4d46`, 10:16:10Z | `rep_5c8d01e28044`, 14:08:52Z | **Mismatch** |
| A accuracy / solved / verified / refutation / false promo | 0.075 / 3 / 0 / 0.3 / 0.125 | identical | **Match** |
| B accuracy / solved / verified / refutation / false promo | 0.375 / 15 / 0 / 0.6 / 0.075 | identical | **Match** |
| C accuracy / solved / verified / refutation / false promo | 1.0 / 40 / 6 / 1.0 / 0.0 | identical | **Match** |
| A/B/C mean latency (ms) | 0.271 / 4.866 / 634.087 | 0.267 / 4.474 / 635.682 | **Mismatch** |
| Per-split accuracy A/B/C | 0.1,0.05 / 0.4,0.35 / 1.0,1.0 | identical | **Match** |
| Ablation accuracy (6 ablations) | 1.0, 0.8, 0.95, 0.95, 0.95, 0.85 | identical | **Match** |
| Ablation verified rate | 0.15 except `C_no_lean` 0.0 | identical | **Match** |
| Ablation mean latency (ms) | e.g. `C_no_module_g` 645.542 | 779.599 | **Mismatch** |
| Lean tasks verified by C | 6/6 | 6/6 | **Match** |
| Lean axioms | `propext` (+ `Classical.choice`, `Quot.sound` on 5) | identical in candidate evidence | **Match** |
| Lean durations (ms) | 1123.0 … 1070.3 | 1082.4 … 1082.0 | **Mismatch** |
| Failure analysis (20 groups, per-config totals 37/25/0/0/8/2/2/2/6) | complete table | identical | **Match** |
| Environment block | Python 3.15.2, Windows-11, SymPy 1.14.0, NumPy 2.5.5, SciPy 1.18.1, NetworkX 3.7, Lean 4.37.1, Mathlib false, sandboxed false | identical | **Match** |
| Notes (4 verbatim bullets) | §4.4 | identical | **Match** |

**Assessment**: the benchmark's mathematical/capability claims are honest and reproducible at the metric level; the report's *provenance and timing* claims are stale. Config C saturation (1.0) means the suite cannot support further capability claims, and the latency column must not be treated as a stable measurement.

---

## 7. Release Gate Assessment

### 7.1 What is release-ready

- **No Critical defects**: all Wave-1 Criticals are repaired and regression-pinned.
- **Lint**: `ruff check backend tests benchmarks demos examples` passes.
- **Frontend**: typecheck, 15 Vitest tests and production build all pass.
- **Lean workspace**: `lake build` passes (7 jobs).
- **Lockfile**: `uv lock --check` passes, so `uv sync --frozen --dev` is consistent.
- **Benchmark integrity**: datasets are reproducible, the non-leak fingerprint check passes, the report metrics are internally consistent, and the Lean-verified tasks use only standard axioms.
- **Documentation truthfulness**: SECURITY.md and LIMITATIONS.md describe the real residual risks rather than aspirational controls.

### 7.2 What blocks release

1. `C2-H-01` / `ISS-019`: the backend suite fails, so CI is red.
2. `C2-H-02` / `H-06`: `FINAL_REPORT.md` is missing.
3. `C2-H-03`, `C2-H-04`, `C2-H-05`: carried-over High findings (performance, Lean containment, authentication) remain open under the project's gate.
4. `H-05`: Git provenance is deferred to the end-of-cycle commit step per the audit brief.
5. The Cycle-2 independent review is incomplete as a cycle: only this Release & Benchmark report exists in `docs/reviews/`; the other required roles have not produced Cycle-2 reports, so the two-consecutive-cycle gate cannot be declared met by this document alone.

### 7.3 Ordered actions

1. Fix `ISS-019` (assertion 512 → 1024), rerun `pytest tests/ -q`, require exit 0.
2. Write `FINAL_REPORT.md` from the measured evidence (report IDs, metric table, environment, open limitations).
3. Update `BENCHMARKS.md` from the current `latest_report.json` and label latency as single-run noise.
4. Correct `SECURITY.md`/`LIMITATIONS.md` on REST bearer auth and refresh the `W1-09` ledger entry.
5. Refresh the test-count evidence after step 1.
6. Decide and document the disposition of `ARCH-03`, `ARCH-07`/`W1-07` and the MCP authentication model (fix or explicit waiver).
7. Add `--no-persist` to the benchmark runner and use it for clean-room runs.
8. Complete the remaining Cycle-2 role reviews, then create the Git history/commits and tag the release.

---

## Appendix A — Commands Executed

```powershell
.venv\Scripts\python.exe -m ruff check backend tests benchmarks demos examples
.venv\Scripts\python.exe -m pytest tests/ -q
.venv\Scripts\python.exe -m pytest tests/ --collect-only -q
.venv\Scripts\python.exe -m pytest tests/unit/test_schemas_and_enums.py::test_resource_budget_defaults_and_bounds -q
uv lock --check
Push-Location frontend; npm run typecheck; npm test -- --run; npm run build; Pop-Location
Push-Location lean_workspace; lake build; Pop-Location
```

No file other than this report was created or edited by the audit. `benchmarks/results/latest_report.json` changed during the audit window because of a concurrent full benchmark run (§2.2), not because of an audit command.
