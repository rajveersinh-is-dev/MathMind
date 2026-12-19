# Wave 1 Architect Review — MathMind Backend

| Field | Value |
| :--- | :--- |
| **Role** | Architect reviewer |
| **Date** | 2026-12-19 |
| **Scope** | `backend/mathmind/core/`, `knowledge/`, `operators/`, `orchestrator/`, `api/`, `mcp/`, `ARCHITECTURE.md` (cross-checked against `demos/`, `tests/`, `benchmarks/`, `scripts/` for the performance question) |
| **Repository** | `C:\Users\davea\OneDrive\Desktop\MathMind` (not a git repository; no commit hash available) |
| **Environment** | Windows (`win32`), Python 3.15.2, Lean 4.37.1 (`C:\Users\davea\.elan\bin`), SQLite via SQLAlchemy 2.x, FastAPI + MCP 2.3.0 |
| **Method** | Full source read of the scoped modules, plus targeted timing/behaviour probes executed against the project venv. No source files were modified; this document is the only artifact created. |

---

## 1. Executive Summary

The backend is well-structured at the contract level: the epistemic tier matrix is enforced centrally, the SQLite pragmas are correct, the worker subprocess executor has real Win32 Job Object integration and 50 ms cancellation polling, and the DTO layer is consistently frozen. The architecture is nevertheless carrying five structural weaknesses:

1. **A trust-boundary hole in knowledge import** that lets a crafted bundle plant a "verified" verification artifact and then unlock `VERIFIED_KNOWLEDGE` without any Lean run (Critical).
2. **Multi-process job-state corruption**: the API server and the MCP server share the default database and each calls `reconcile_orphaned_jobs()` at startup, which marks the *other* process's live jobs `FAILED` (High). Cancellation from the non-owning process is likewise cosmetic (High).
3. **Resource enforcement is only partial**: the 512 MB default memory budget is ~94 % consumed by baseline imports (479 MB measured), concurrency is unbounded, CPU budget is declared but never enforced, and the Lean verifier has no memory/output/cancellation controls (High).
4. **Per-operator subprocess cold start dominates latency**: 2.26 s of overhead for a 0.049 s computation (46×), which is the primary reason demos and E2E tests are slow (High).
5. **Hot paths are O(N) full-table scans** (hybrid search, telemetry per orchestration step, dependency graph), with no retention policy on ever-growing tables (Medium).

**Finding counts: 1 Critical, 7 High, 13 Medium, 5 Low.**

---

## 2. Severity Model

Severities follow `docs/ISSUE_LEDGER.md`: **Critical** = correctness breach / anti-conflation failure / security escape / data loss; **High** = broken core contract, unhandled crash in a valid workflow, or a systemic architectural defect; **Medium** = non-critical behavioural edge case or incomplete error detail; **Low** = documentation drift or non-blocking enhancement.

---

## 3. Findings Index

| ID | Severity | Area | One-line summary |
| :--- | :--- | :--- | :--- |
| ARCH-01 | **Critical** | Knowledge import | Forged verification artifact from an imported bundle unlocks `VERIFIED_KNOWLEDGE` without Lean verification |
| ARCH-02 | **High** | SQLite / jobs | `reconcile_orphaned_jobs()` at startup marks live jobs of another process `FAILED` |
| ARCH-03 | **High** | Performance | One cold Python subprocess per operator call: 2.26 s overhead on a 49 ms computation |
| ARCH-04 | **High** | Resource limits | Default 512 MB memory budget vs 479 MB baseline import footprint → spurious memory kills |
| ARCH-05 | **High** | Concurrency | No semaphore/queue cap on jobs or sync invocations; DB pool exhaustion at 15 concurrent sessions |
| ARCH-06 | **High** | Job state machine | A failed job-status write inside the exception handler wedges a job in `RUNNING` forever |
| ARCH-07 | **High** | Lean verifier | No cancellation token, no output cap, no memory limit, no process-tree kill on timeout |
| ARCH-08 | **High** | Cancellation | Cancelling from a non-owning process only relabels the DB row; the worker keeps running |
| ARCH-09 | Medium | Resource limits | `max_cpu_time_s` never enforced; `max_iterations` ignored by 9/11 operators; in-process mode enforces only wall time |
| ARCH-10 | Medium | Cancellation | In-process mode raises to the caller but leaks the worker thread until natural completion |
| ARCH-11 | Medium | Resource limits | Predicate evaluation slice uses `max()` instead of `min()`: the iteration cap is never applied |
| ARCH-12 | Medium | Performance | O(N) scans in search, telemetry-per-step, dependency graph, and export |
| ARCH-13 | Medium | Persistence | No retention/cleanup; artifact stdout/stderr stored unbounded; `jobs` lacks a `created_at` index |
| ARCH-14 | Medium | Transactions | Repository commits internally; bundle import can partially commit and leave half-applied state |
| ARCH-15 | Medium | Migrations | `executescript` is non-atomic and two processes starting together can race into a duplicate version insert |
| ARCH-16 | Medium | Consistency | App-level `execution_mode` is not propagated to demos; benchmarks force `in_process` |
| ARCH-17 | Medium | Cancellation | Sync API routes cannot be cancelled on client disconnect; `asyncio.to_thread` is shielded |
| ARCH-18 | Medium | Sandbox | Level-2 AST guard is bypassed by `str.format` field attribute access (confirmed) |
| ARCH-19 | Medium | Resource limits | `AssignProcessToJobObject` failure is silent: memory limit and tree kill silently absent |
| ARCH-20 | Medium | Error handling | 71 broad `except Exception` sites in the backend, no backend logging at all |
| ARCH-21 | Medium | Config / probes | A failed Lean probe is cached as `None` forever; per-user elan path hardcoded in source |
| ARCH-22 | Low | Documentation | `ARCHITECTURE.md` describes the `JobManager` as "ThreadPool-backed" (it is asyncio + `to_thread`) |
| ARCH-23 | Low | Consistency | Dead/duplicated surfaces: unused repository methods, session-less `get_learning_layer`, duplicated operator entry points |
| ARCH-24 | Low | SQLite | The pragma listener is registered on the global `Engine` class, not on the SQLite engine |
| ARCH-25 | Low | Interface parity | MCP and REST expose different knowledge/job capabilities; no auth on either transport |
| ARCH-26 | Low | Schema | `jobs` index exists only on `status`; `list_jobs` sorts by unindexed `created_at` |

---

## 4. Detailed Findings

### ARCH-01 — Imported verification artifacts are trusted; a forged bundle artifact unlocks `VERIFIED_KNOWLEDGE`

- **Severity**: Critical
- **Category**: Anti-conflation / trust boundary
- **Locations**:
  - `backend/mathmind/knowledge/repository.py:173-197` (`_validate_artifact_for_verified`)
  - `backend/mathmind/knowledge/repository.py:744-754` (import persists bundle artifacts verbatim)
  - `backend/mathmind/knowledge/repository.py:817-840` (`save_verification_artifact` performs no validation)
  - `backend/mathmind/verification/lean_backend.py:459-466` (only this path ever computes `verified` honestly)
  - `ARCHITECTURE.md:74`, `SECURITY.md:52` ("never trusts remote verification flags")
- **Description**: `_validate_artifact_for_verified` trusts the stored boolean columns (`verified`, `has_sorry`, `statement_matched`) and the JSON lists `unintended_axioms_json` / `forbidden_constructs_json`. It does **not** check `exit_code == 0` (despite `ARCHITECTURE.md:74` requiring it) and does not check that `axioms_used_json` is a subset of the allowed standard axioms. `import_bundle` re-verifies items that *claim* `VERIFIED_KNOWLEDGE`, but for non-verified items it calls `save_verification_artifact(orig)` with whatever flags the bundle contains. The bundle checksum is computed by the same public function with no secret, so any bundle can be made self-consistent. An imported artifact with forged flags can then be referenced by `POST /api/v1/knowledge` to store a `VERIFIED_KNOWLEDGE` item that no Lean process ever checked.
- **Reproduction**:
  1. On a scratch DB, run `POST /api/v1/verify/lean` with a `sorry` proof so a *failing* artifact is persisted, and store a `CANDIDATE_KNOWLEDGE` item referencing it.
  2. `GET /api/v1/knowledge/export`, then edit the exported JSON: for that artifact set `verified=true`, `has_sorry=false`, `forbidden_constructs=[]`, `unintended_axioms=[]`, `statement_matched=true`.
  3. Recompute `checksum_sha256` with `mathmind.knowledge.repository.compute_bundle_checksum` over the edited DTOs and `POST /api/v1/knowledge/import` into a *fresh* DB.
  4. `POST /api/v1/knowledge` with `tier=VERIFIED_KNOWLEDGE`, `verification_status=VERIFIED`, and the imported artifact id → **HTTP 201**, stored as verified knowledge.
- **Impact**: The central anti-conflation invariant of the product can be defeated with a self-made JSON bundle and no Lean proof. Because the API is local-only this is not remote code execution, but it is exactly the failure the tier system exists to prevent, and it contradicts a documented security claim.
- **Proposed fix**:
  1. Never persist bundle artifacts with `verified=true`. On import, coerce imported artifacts to `verified=false` (or store them in a quarantined table) and require local re-verification before they can be referenced.
  2. In `_validate_artifact_for_verified`, additionally require `exit_code == 0`, `axioms_used ⊆ {propext, Classical.choice, Quot.sound}`, and that the artifact was produced locally (add a `locally_verified` / `source` column, set only by `verify_lean_code`).
  3. Add a regression test that imports a forged bundle and asserts the subsequent promotion returns HTTP 422.

---

### ARCH-02 — `reconcile_orphaned_jobs()` at startup marks another process's live jobs `FAILED`

- **Severity**: High
- **Category**: SQLite / multi-process state
- **Locations**:
  - `backend/mathmind/knowledge/db.py:94-108` (`reconcile_orphaned_jobs`)
  - `backend/mathmind/api/app.py:113-115` (API lifespan)
  - `backend/mathmind/mcp/server.py:75-77` (`_MCPRuntime.ensure_initialized`)
  - `backend/mathmind/core/config.py:22` (both processes default to `data/mathmind.db`)
  - `ARCHITECTURE.md:93`
- **Description**: Both the REST server and the MCP server open the same default database and unconditionally execute `UPDATE jobs SET status='FAILED' WHERE status IN ('PENDING','RUNNING')` at startup. Neither can know whether those rows belong to a live process. Starting the MCP server while the API is running (the normal way to use both interfaces) kills every running async job from the API's point of view; the API's workers keep running and their results are then discarded (`_safe_update_job` with `preserve_cancelled` semantics).
- **Reproduction**:
  1. Start `mathmind-api` and submit a slow async job (`POST /api/v1/operators/experiment` with `async_mode=true`).
  2. In another terminal: `python -c "from mathmind.knowledge.db import init_db, reconcile_orphaned_jobs; e,f=init_db(); s=f(); print(reconcile_orphaned_jobs(s))"` (this is exactly what MCP startup does).
  3. Poll `GET /api/v1/jobs/{id}` → `FAILED` with `error="Orphaned by server restart before completion"`, while the worker subprocess is still alive.
- **Impact**: Lost job results, misleading state, orphaned compute. Also affects a second API worker or a restarted server racing the old one.
- **Proposed fix**: Add an owner identity to `jobs` (`owner_pid`, `owner_instance_id`, `heartbeat_at`). Reconcile only rows whose owner process is known dead (PID not alive / heartbeat older than N seconds). Alternatively, keep the job queue in a single owning process, or give each server its own DB. Document the single-owner assumption if the simple fix is preferred.

---

### ARCH-03 — One cold Python subprocess per operator call: 2.26 s overhead on a 49 ms computation

- **Severity**: High
- **Category**: Performance
- **Locations**:
  - `backend/mathmind/core/worker_runner.py:420-455` (fresh `python -m mathmind.core.worker_runner` per call)
  - `backend/mathmind/operators/__init__.py:3-12` (eager package imports)
  - `backend/mathmind/core/__init__.py:34-41` (eager sandbox/worker imports)
  - `backend/mathmind/core/reproducibility.py:59-82`, `106-122`, `125-151` (Lean probe inside every worker process)
- **Measured** (project venv, same host):

  | Operation | Wall time |
  | :--- | ---: |
  | `analyze_structure`, `execution_mode="in_process"` | **0.049 s** |
  | `analyze_structure`, `execution_mode="subprocess"` | **2.309 s** |
  | Overhead attributable to process startup | **2.260 s (46×)** |
  | Import of `mathmind.operators.registry` in a fresh process | 1.53–1.66 s |
  | `build_execution_environment()` cold / warm | 0.358 s / 0.006 s |

  `-X importtime` attributes the import cost mainly to `mathmind.core.sandbox → sympy` (~463 ms), `mathmind.engines.abstraction → networkx` (~236 ms), and `sqlalchemy` (~211 ms). Every worker process additionally probes `lean --version` because `_cached_versions` is per-process.
- **Impact**: Every operator call in subprocess mode pays ~2 s before doing any math. This is the dominant cost of demos and E2E: the 5-demo E2E test takes **50.54 s** and the benchmark E2E test **30.86 s** (whole file: **81.47 s** on this host).
- **Proposed fix** (in order of payoff):
  1. Introduce a **persistent, pre-warmed worker pool** (N processes started at app lifespan, request/response via pickle files or pipes) instead of one process per call. This alone removes ~2 s per call.
  2. Make `mathmind/operators/__init__.py` and `mathmind/core/__init__.py` lazy (PEP 562 `__getattr__`) so importing a worker does not import the entire package graph.
  3. Compute the `ExecutionEnvironment` once in the parent and pass it in the worker payload; do not probe Lean inside workers.
  4. For tests/demos, default to `in_process` or expose the execution mode explicitly (see ARCH-16).

---

### ARCH-04 — Default 512 MB memory budget vs 479 MB baseline import footprint

- **Severity**: High
- **Category**: Resource limits
- **Locations**:
  - `backend/mathmind/core/schemas.py:53-60` (`ResourceBudget.max_memory_mb` default 512)
  - `backend/mathmind/core/worker_runner.py:442` (Job Object limit), `529-535` (memory classification)
- **Measured**: `analyze_structure` in subprocess mode reports `memory_peak_mb = 479.4` MB (Job Object `PeakProcessMemoryUsed`). That is **93.6 %** of the default budget before the operator allocates anything. With `max_memory_mb=512`, a workload that needs >~32 MB of working memory is killed by the Job Object; the error is only classified as `BudgetExceededError(memory)` when `peak_mb >= 0.9 * max_memory_mb`, otherwise it surfaces as a generic worker exit error.
- **Impact**: Ordinary operators can fail "out of memory" even though the machine has plenty of RAM, and the failure message is misleading. It also makes the default budget meaningless as a computational limit.
- **Proposed fix**: Raise the default (e.g., 1024–2048 MB), and/or reduce the baseline by lazy imports (ARCH-03). Measure a per-operator baseline at startup and subtract it from the enforced limit. Always classify a Job-Object kill as a memory-budget error.

---

### ARCH-05 — Unbounded concurrency: no semaphore, queue cap, or pool sizing

- **Severity**: High
- **Category**: Concurrency / resource limits
- **Locations**:
  - `backend/mathmind/operators/job_manager.py:168-173`, `267-272` (a task per submitted job, no cap)
  - `backend/mathmind/api/routes/operators.py:73`, `orchestrator.py:56`, `knowledge.py:86`, `verification.py:29`, `experiments.py:73`, `benchmarks_demos.py:70,105` (`asyncio.to_thread` per request)
  - `backend/mathmind/knowledge/db.py:37-41` (default QueuePool: 5 + 10 overflow, 30 s checkout timeout)
  - `backend/mathmind/orchestrator/engine.py:512` (orchestrator session runs a SELECT before the multi-step loop, holding a pooled connection for the whole run)
- **Description**: Nothing bounds the number of concurrent jobs, operator invocations, subprocesses, or Lean runs. Each async job occupies a default-executor thread for seconds and may spawn a 480 MB worker process. Each concurrent orchestration holds a pooled SQLite connection while its subprocess steps run. Beyond 15 concurrent sessions, new requests block up to 30 s in the pool and then raise `QueuePool limit ... reached`.
- **Reproduction**: Submit 20 async jobs (`attack_conjecture` with a large `trials`) and watch the process tree grow to 20 Python workers; with the orchestrator endpoint, run 20 concurrent `/api/v1/orchestrate` requests and observe pool checkout timeouts at 30 s.
- **Impact**: Memory/process exhaustion, 30 s stalls, and cascading failures under any parallel client (benchmarks, frontend, MCP + API together).
- **Proposed fix**: Add an `asyncio.Semaphore(N)` (configurable, default e.g. 2–4) around job execution and sync operator invocations, a bounded queue for submitted jobs, and explicit pool configuration (`pool_size`, `max_overflow`, or `NullPool` for short-lived sessions). Expose the limit in `Settings`.

---

### ARCH-06 — A failed status write inside the exception handler wedges jobs in `RUNNING`

- **Severity**: High
- **Category**: Error handling / job state machine
- **Locations**:
  - `backend/mathmind/operators/job_manager.py:53-74` (`_safe_update_job`)
  - `backend/mathmind/operators/job_manager.py:140-166`, `239-265` (updates inside `except` handlers)
  - `backend/mathmind/operators/job_manager.py:48-51`, `173`, `272` (done callback never retrieves the task exception)
- **Description**: `_safe_update_job` performs blocking DB work that can raise `KnowledgeNotFoundError` (row missing), `OperationalError` (SQLite locked beyond the 5 s busy timeout), or a Pydantic `ValidationError` (invalid status/progress persisted). If it raises while handling an operator failure, the exception escapes `_runner`, the task dies, and the row keeps its last state (`PENDING`/`RUNNING`). The done callback only pops bookkeeping entries; `task.exception()` is never called, so the failure is only visible as an asyncio "Task exception was never retrieved" log at GC.
- **Reproduction**: Hold a write lock on `data/mathmind.db` from another connection (`BEGIN IMMEDIATE` + sleep 6 s), submit a fast async job, and observe that after the lock is released the job remains `PENDING` (if the lock hit the initial `RUNNING` update) or `RUNNING` (if it hit the completion update) with no result until the server restarts.
- **Impact**: Stuck jobs with no error surface; requires a server restart to recover.
- **Proposed fix**: Make terminal transitions guaranteed: wrap each `_safe_update_job` call in its own `try/except` with logging, retry `OperationalError` with backoff, and add a final fallback `UPDATE jobs SET status='FAILED'` executed from the done callback. Call `task.exception()` in `_on_task_done` to consume and log it.

---

### ARCH-07 — Lean verification has no cancellation, output cap, memory limit, or process-tree kill

- **Severity**: High
- **Category**: Resource limits / cancellation
- **Locations**:
  - `backend/mathmind/verification/lean_backend.py:275-286` (signature: no `CancellationToken`)
  - `backend/mathmind/verification/lean_backend.py:391-393` (temp audit file), `417-425` (`subprocess.run`)
  - `backend/mathmind/verification/lean_backend.py:429-440` (timeout / cleanup)
- **Description**: Lean runs via blocking `subprocess.run(capture_output=True, text=True, timeout=...)`. `capture_output` buffers unbounded stdout/stderr in memory (Lean printing a large term or error dump can allocate hundreds of MB). There is no Win32 Job Object, so a Lean process that exceeds memory can take the host down, and on timeout `subprocess.run` kills only the direct `lake` process on Windows; the `lean` grandchild can survive. There is no way to cancel a verification once started (`verify_lean_code` is called from sync routes and imports).
- **Reproduction**: `POST /api/v1/verify/lean` with `theorem t : 1 = 1 := rfl` followed by `#eval List.range 1000000` (the stage-1 scan does not reject `#eval`) and observe API memory growth from the captured stdout; or set `timeout_s=1` on a slow file and observe a leftover `lean.exe` in the process tree.
- **Impact**: Host OOM / stuck verification / unkillable request; a slow Lean run also blocks an API thread and (for import) the whole bundle.
- **Proposed fix**: Reuse the `worker_runner` machinery: `Popen` + `Win32JobObject(max_memory_mb)` + `_PipeDrainer(max_output_bytes)` + a 50 ms poll loop that honours a `CancellationToken`. Thread the token from the API route and from `import_bundle`. Cap `stdout`+`stderr` (e.g., 1 MB) and truncate before persisting.

---

### ARCH-08 — Cross-process cancellation is cosmetic

- **Severity**: High
- **Category**: Cancellation
- **Locations**:
  - `backend/mathmind/operators/job_manager.py:292-318` (`cancel_job`)
  - `backend/mathmind/mcp/server.py:770-780` (`cancel_job` tool)
  - `backend/mathmind/core/cancellation.py:11-54` (marker-file support exists but is never used by `JobManager`)
- **Description**: Cancellation is an in-memory `CancellationToken` held in the owning process's `_tokens` map. A `cancel_job` request from another process (MCP cancelling an API job, or vice versa) finds no token, writes `CANCELLED` to the DB, and returns success. The worker keeps running until budget exhaustion and its result is silently discarded.
- **Measured reproduction** (two `JobManager` instances on one DB, simulating two processes):

  ```
  cancel from non-owner returned status=CANCELLED in 0.003s
  owner task still running 0.5s after cancel: True
  owner token cancelled: False
  ```
- **Impact**: A user sees "cancelled" while CPU/memory continue to be consumed; the 202/200 contract is misleading.
- **Proposed fix**: Persist a cancellation request (`jobs.cancel_requested_at`) and have the owning `JobManager` poll it (it already has a 50 ms loop in the worker path), or construct the `CancellationToken` with a shared marker file (already supported) so `is_cancelled()` observes the request across processes. Return the actual observed state, not an optimistic one.

---

### ARCH-09 — Declared budget fields are mostly not enforced

- **Severity**: Medium
- **Category**: Resource limits
- **Locations**:
  - `backend/mathmind/core/schemas.py:53-60` (`max_cpu_time_s` declared)
  - `backend/mathmind/core/worker_runner.py:323-371` (in-process only checks wall time), `442` (memory only via Job Object)
  - `backend/mathmind/operators/_workers.py:50-55, 77-82, ...` (`max_iterations`/`max_wall_time_s` are accepted but ignored by 7 of the 9 `_workers` functions; only `attack_conjecture` at 250 and `experiment` at 542 use them, and the lemma/path workers accept no budget arguments at all → 9 of 11 operators ignore `max_iterations`)
- **Description**: `max_cpu_time_s` has no consumer anywhere in the backend (grep confirms). `max_iterations` is advisory only for most operators; the parent wall-clock kill is the only real budget. In in-process mode, memory, output bytes, CPU, and iterations are all unenforced.
- **Impact**: Users passing a tighter `ResourceBudget` get no tighter behaviour for most operators; budgets mean different things per operator and per execution mode.
- **Proposed fix**: Enforce iterations centrally where the engine exposes a loop counter, or document per-operator support; drop `max_cpu_time_s` or implement it via Job Object `PerProcessUserTimeLimit`; make in-process mode reject budgets it cannot honour (or document it as "best effort").

---

### ARCH-10 — In-process mode leaks worker threads on timeout/cancel

- **Severity**: Medium
- **Category**: Cancellation
- **Locations**: `backend/mathmind/core/worker_runner.py:337-371`
- **Description**: `_run_in_process` starts a daemon thread and raises `BudgetExceededError`/`CancelledError` in the caller when the poll loop notices. The thread has no stop mechanism and keeps executing the target to completion. Repeated timeouts accumulate live threads and CPU/memory use.
- **Measured reproduction** (0.1 s budget, 2 s target):

  ```
  caller got BudgetExceededError after 0.12s
  live threads right after error: 2
  target finished 0.2s later? False
  target finished 2.2s later?  True
  ```
- **Impact**: In `in_process` mode (used by tests and by `MATHMIND_EXECUTION_MODE=in_process`) a cancelled job continues to consume resources; the API reports it cancelled.
- **Proposed fix**: Document in-process as non-interruptible and refuse to report `CANCELLED` until the thread completes; or drop in-process mode for cancellable paths; or run the target in a separate process. At minimum join with a grace period and record `cancel_requested` separately from `CANCELLED`.

---

### ARCH-11 — Predicate evaluation cap is never applied (`max` instead of `min`)

- **Severity**: Medium
- **Category**: Resource limits
- **Location**: `backend/mathmind/engines/experiment.py:459-467` (line 461: `eval_rows = predicate_bindings[: max(budget_cap, len(predicate_bindings))]`)
- **Description**: `max(budget_cap, len(predicate_bindings))` is never smaller than `len(predicate_bindings)`, so the slice always returns every binding: the intended cap is dead code. A large parameter grid sends every binding through the Level-2 sandbox.
- **Reproduction**: Run the `experiment` operator with `experiment_type="symbolic_sweep"`, a large parameter grid (e.g., `x,y,z ∈ 1..20` → 8000 bindings), a predicate, and `trials=10`; observe that all 8000 rows are evaluated by the predicate instead of `budget_cap=10`.
- **Impact**: Unbounded predicate payloads; longer runs; larger JSON to the sandbox child (only the 8 s timeout bounds it).
- **Proposed fix**: `eval_rows = predicate_bindings[: min(budget_cap, len(predicate_bindings))]` (the slice already clamps, so `[:budget_cap]` suffices), with a regression test asserting the cap.

---

### ARCH-12 — O(N) full-table scans in hot paths

- **Severity**: Medium
- **Category**: Performance
- **Locations**:
  - `backend/mathmind/knowledge/repository.py:492-569` (`search_knowledge`: loads every item, re-tokenizes and re-vectorizes each row when payload lacks cached features; `structural_fingerprint` is only used for scoring, never as a filter)
  - `backend/mathmind/knowledge/repository.py:429-486` (`get_dependency_graph`: `select(KnowledgeDependencyModel)` loads **all** edges per request)
  - `backend/mathmind/orchestrator/learning.py:87-149` + `backend/mathmind/orchestrator/engine.py:540` (`get_telemetry` aggregates the entire `operator_executions` table once per orchestration step, and `score_operator` is called per candidate operator)
  - `backend/mathmind/operators/lemma_generator.py:677-705` (`fetch_knowledge_hits` → another full search per lemma generation)
  - `backend/mathmind/knowledge/repository.py:575-631` (`export_bundle` materializes everything in memory)
- **Impact**: Orchestration cost grows with both knowledge-base size and execution history; with 10k items and 100k telemetry rows, each orchestration step does O(100k) work and each knowledge search O(10k) tokenizations. This compounds the ARCH-03 latency and affects `/api/v1/metrics` and MCP tools too.
- **Proposed fix**: Filter by fingerprint/domain/tier in SQL before scoring; persist `features`/`ast_tokens` at write time (already partially done) or add an FTS5 index; replace `get_telemetry` Python aggregation with `GROUP BY` SQL and cache per problem class with invalidation on insert; traverse the DAG with recursive CTE instead of loading all edges; paginate export.

---

### ARCH-13 — Unbounded table growth with no retention policy

- **Severity**: Medium
- **Category**: Persistence
- **Locations**: `backend/mathmind/knowledge/migrations/001_initial.sql:81-111` (`operator_executions`, `jobs`), `99-109` (`jobs` index only on `status`), `backend/mathmind/knowledge/models.py:20-38` (artifact stdout/stderr as `Text`), `backend/mathmind/knowledge/repository.py:938-1001` (job CRUD, no delete)
- **Description**: Every operator run appends an `operator_executions` row; every async request appends a `jobs` row with full request and result JSON; every verification stores complete Lean stdout/stderr. Nothing ever deletes or compacts rows. `list_jobs` orders by `created_at` without an index; `get_telemetry` loads all rows (ARCH-12).
- **Impact**: Linear slowdown of orchestration/metrics over the lifetime of an installation; DB and WAL growth; eventual memory pressure in list endpoints.
- **Proposed fix**: Add a retention job (e.g., keep last N jobs / 30 days), index `jobs(created_at)` and `jobs(status, created_at)`, store artifact output compressed or truncated, and provide a `VACUUM`/checkpoint maintenance command.

---

### ARCH-14 — Repository owns commits; multi-step operations can partially commit

- **Severity**: Medium
- **Category**: Transaction consistency
- **Locations**: `backend/mathmind/knowledge/repository.py:306, 366, 426, 804, 839, 890, 935, 960, 984`; `backend/mathmind/verification/lean_backend.py:271-272`
- **Description**: Every repository method commits internally, so a request-scoped Session becomes a sequence of independent transactions. `import_bundle` is the worst case: it adds item rows without committing, then `save_verification_artifact` commits mid-loop (flushing previously added items), and the final commit at line 804 covers only the tail. If item 3 of 5 fails (e.g., `TierPromotionError` or a Lean error), items 1–2 can remain imported with no way to tell that the response was an error.
- **Reproduction**: Import a bundle with two candidate items where the second violates the tier/status matrix; observe the 422 response while the first item is present in `GET /api/v1/knowledge`.
- **Impact**: Partial state after errors, hard-to-reason-about retries, and cross-thread commit interleaving.
- **Proposed fix**: Repository methods should `flush()` only; the route (or job runner) owns `commit()`/`rollback()`. Use one transaction per request (`get_db_session` can commit on success and roll back on exception) and a savepoint around Lean re-verification if it must run inside the import transaction.

---

### ARCH-15 — Migration runner is non-atomic and racy across processes

- **Severity**: Medium
- **Category**: SQLite / startup
- **Location**: `backend/mathmind/knowledge/db.py:49-84`
- **Description**: `raw_conn.executescript(raw_sql)` issues an implicit `COMMIT` before running, so the SQL file is not covered by the surrounding `engine.begin()` transaction, and the `schema_migrations` insert happens afterwards in a separate transaction. If a migration fails halfway, the version is not recorded and the next start re-runs it. If two processes (API + MCP) start simultaneously, both read the applied-version set before either commits, both execute the script (`IF NOT EXISTS` makes that harmless), and both insert the same version → the second gets a `UNIQUE constraint failed: schema_migrations.version` and its startup crashes.
- **Reproduction**: Start two processes that call `init_db()` on the same fresh DB at the same time (e.g., API lifespan and MCP `ensure_initialized`); one of them can fail with `UNIQUE constraint failed: schema_migrations.version`. The window is small (the version check happens before either process commits), so a loop or an artificial delay between the check and the insert makes it deterministic.
- **Impact**: Flaky startup, possible partially applied schema.
- **Proposed fix**: Serialize migrations with `BEGIN IMMEDIATE` (or a lock file / `PRAGMA locking_mode`), re-check the version inside the write transaction, execute statements one by one through SQLAlchemy (or split the file), and insert the version in the same transaction.

---

### ARCH-16 — `execution_mode` is not propagated consistently

- **Severity**: Medium
- **Category**: Architectural consistency
- **Locations**:
  - `backend/mathmind/api/routes/benchmarks_demos.py:95-107` (demo runs without an execution mode)
  - `demos/demo_01_invariant_discovery.py:55-106` (calls `invoke_operator` with no `execution_mode`)
  - `benchmarks/agents.py:711, 810, 881` (hardcodes `in_process`)
  - `backend/mathmind/api/app.py:111-120` (app-level override)
- **Description**: `create_app(execution_mode=...)` only reaches routes that explicitly pass it (`operators`, `orchestrator`, `experiments`, jobs). Demo runs re-read `get_settings().execution_mode` from the environment, and benchmark runs hardcode `in_process`. So an API configured for `in_process` still spawns subprocesses when running demos, and a deployment configured for `subprocess` never exercises that mode in benchmarks.
- **Reproduction**: `create_app(execution_mode="in_process", db_path=tmp)` with `MATHMIND_EXECUTION_MODE` unset; call `POST /api/v1/demos/demo_02_representation_discovery/run` and observe `python -m mathmind.core.worker_runner` child processes.
- **Impact**: Behaviour depends on how a component was entered rather than on configuration; benchmarks don't measure production execution mode; the E2E matrix is inconsistent.
- **Proposed fix**: Put `execution_mode` in a request-scoped `ContextVar` (or pass it explicitly through registry protocols) so demos/benchmarks inherit it; make benchmarks configurable instead of hardcoded.

---

### ARCH-17 — Sync API routes cannot be cancelled on client disconnect

- **Severity**: Medium
- **Category**: Cancellation
- **Locations**: `backend/mathmind/api/routes/operators.py:62-73`, `orchestrator.py:48-56`, `knowledge.py:82-86`, `verification.py:25-29`, `experiments.py:54-73`, `benchmarks_demos.py:62-70, 95-105`
- **Description**: All of these run the work in `asyncio.to_thread`, which is shielded from task cancellation: even if the request task is cancelled on disconnect, the thread keeps running the operator/subprocess to completion. No route creates a `CancellationToken` or watches `Request.is_disconnected()`.
- **Impact**: A user closing a tab/curl does not stop a 15 s (budget-max 120 s) operator, a Lean run, or an entire benchmark/demo run; resources are consumed for work nobody will receive.
- **Proposed fix**: For long work, require async jobs (already available) or add a disconnect watcher that cancels a `CancellationToken` passed into `invoke_operator` / `verify_lean_code`. Keep `to_thread` only for short DB operations.

---

### ARCH-18 — Level-2 sandbox AST guard bypassed by `str.format` field attribute access

- **Severity**: Medium
- **Category**: Security hardening
- **Locations**: `backend/mathmind/core/sandbox.py:630-678` (AST validation), `537-627` (`_LEVEL2_RUNNER_SCRIPT` exposes `str.format` via normal strings)
- **Description**: `_validate_level2_predicate` inspects AST attribute nodes, but attribute chains inside a format string are just string content. `"{0.__class__.__mro__}".format(1)` passes validation and resolves dunder attributes at runtime.
- **Measured reproduction**:

  ```
  ALLOWED -> (<class 'int'>, <class 'object'>)
  CONTROL BLOCKED -> SandboxViolationError Private or dunder attribute access denied: '__mro__'
  ```

  (control: `1 .__class__.__mro__`).
- **Impact**: A guard bypass in a defence-in-depth layer. No direct code execution was found (format returns strings), but it leaks object graph information and violates the documented "Attribute access denied" policy (`SECURITY.md:17`). Combined with any future object exposure it becomes exploitable.
- **Proposed fix**: Validate string literals for format fields (or reject `.format`/`.format_map` attribute calls in the AST), and prefer a whitelist of permitted attribute names over a dunder blacklist. Add the probe above as a regression test.

---

### ARCH-19 — `AssignProcessToJobObject` failure is silent

- **Severity**: Medium
- **Category**: Resource limits
- **Locations**: `backend/mathmind/core/worker_runner.py:143-159` (`assign_pid` returns `False` on failure), `456` (return value ignored)
- **Description**: If `OpenProcess` or `AssignProcessToJobObject` fails, `job.assigned` stays `False`; `_terminate_process_tree` then skips `TerminateJobObject` and only kills the direct child. The memory limit and kill-on-close guarantees silently do not apply. This can happen when the process is already in a non-nested job, under some container/service configurations, or on permission errors.
- **Impact**: Silent loss of the core Windows resource containment; on timeout, grandchildren (e.g., the Level-2 sandbox process) survive.
- **Proposed fix**: Treat assignment failure as an error (raise `MathMindError` with the Win32 error code) or log a warning and fall back to a process-group/`taskkill /T` termination. Verify assignment with `QueryInformationJobObject` in tests.

---

### ARCH-20 — Broad exception swallowing with no backend logging

- **Severity**: Medium
- **Category**: Error handling / observability
- **Locations** (examples; the backend has at least 71 bare `except Exception:` handlers and more `except Exception as exc` variants): `backend/mathmind/orchestrator/engine.py:490-491`, `backend/mathmind/operators/lemma_generator.py:196-197, 244-245, 273-274, 704-705`, `backend/mathmind/operators/path_ranker.py:163-164`, `backend/mathmind/operators/registry.py:271-272`, `backend/mathmind/core/worker_runner.py:585-586`, `backend/mathmind/api/routes/system.py:26, 33`. There is no `logging` import anywhere in the backend except `mcp/server.py:8`.
- **Description**: Errors are silently replaced with empty results (knowledge hits `[]`, module-A features `{}`, telemetry defaults). A failing DB, a broken engine, or a corrupt payload is indistinguishable from "no results". The only log configuration in the product lives in the MCP CLI.
- **Impact**: Debugging a failed demo/orchestration requires instrumenting code; users see plausible but wrong empty outputs.
- **Proposed fix**: Add a module logger per package and log `warning(..., exc_info=True)` (or record the exception in the operator's `known_limitations`/`evidence`) instead of `pass`. Keep truly optional integrations (demos/benchmarks registration) quiet but logged at debug level.

---

### ARCH-21 — Stale negative Lean probe cache and hardcoded elan path

- **Severity**: Medium
- **Category**: Config / reproducibility
- **Locations**: `backend/mathmind/core/reproducibility.py:59-82` (5 s probe timeout), `94-98` (`lru_cache` stores `None` forever), `backend/mathmind/core/config.py:26, 61` (`C:\Users\davea\.elan\bin` hardcoded)
- **Description**: The first probe result, including a failure (`None`), is cached for the process lifetime. This was observed live: while elan was installing a toolchain, `lean --version` blocked, the 5 s timeout expired, and the process would have reported `lean_available=false` forever (the toolchain finished ~108 s later). `clear_environment_probe_cache()` exists but is never called. The elan directory is a per-user absolute path baked into `Settings` defaults and the CLI scripts, so the project does not run for another user without an env var.
- **Impact**: A transient startup condition permanently disables Lean for that process; health and benchmark reports become wrong. Portability issue for any other machine.
- **Proposed fix**: Do not cache negative results (or cache with a short TTL and re-probe on demand); default `elan_bin` to `PATH` resolution (`shutil.which("lean")`) and only use an env var for overrides; document `MATHMIND_ELAN_BIN`.

---

### ARCH-22 — Documentation drift: `JobManager` is not "ThreadPool-backed"

- **Severity**: Low
- **Category**: Documentation
- **Location**: `ARCHITECTURE.md:54`
- **Description**: The architecture document describes the `JobManager` as "ThreadPool-backed". The implementation (`backend/mathmind/operators/job_manager.py`) creates asyncio tasks (`loop.create_task`, lines 168-173/267-272) and offloads blocking work with `asyncio.to_thread` (lines 131, 230) onto the default executor. There is no owned ThreadPool. This matters because readers infer bounded worker semantics from the doc that the code does not provide (see ARCH-05).
- **Proposed fix**: Correct the sentence and document the concurrency model (asyncio tasks + default executor + subprocess workers) explicitly.

---

### ARCH-23 — Dead and duplicated surfaces

- **Severity**: Low
- **Category**: Architectural consistency
- **Locations**:
  - `backend/mathmind/api/dependencies.py:70-72` (`get_learning_layer` is unused and returns `LearningLayer()` without a session, i.e., silently zero telemetry if ever wired)
  - `backend/mathmind/knowledge/repository.py:314-367` (`promote_to_verified`) and `405-427` (`add_dependency`) have no callers
  - `backend/mathmind/operators/lemma_generator.py:708-743` and `path_ranker.py:430-470` duplicate the dispatch logic that `operators/registry.py:213-234` performs directly on the private workers
- **Impact**: Two sources of truth for the same operator; a fix in one path may not reach the other; dead code suggests capabilities that do not exist over the API/MCP.
- **Proposed fix**: Either expose these operations through the routes/MCP tools and use the public entry points in the registry, or delete them. Make `get_learning_layer` session-aware if kept.

---

### ARCH-24 — Global `Engine` event listener

- **Severity**: Low
- **Category**: SQLite / test isolation
- **Location**: `backend/mathmind/knowledge/db.py:17-26`
- **Description**: `@event.listens_for(Engine, "connect")` applies the SQLite pragmas to every SQLAlchemy engine created in the process (including future non-SQLite engines and third-party engines created by tests or embedded libraries). `PRAGMA` statements on a non-SQLite DBAPI raise.
- **Proposed fix**: Attach the listener to the specific engine after creation (`event.listens_for(engine, "connect")`) or check the DBAPI dialect before issuing pragmas.

---

### ARCH-25 — MCP/REST interface parity and authentication

- **Severity**: Low
- **Category**: Interface consistency / security posture
- **Locations**: `backend/mathmind/mcp/server.py:215-780` vs `backend/mathmind/api/routes/*.py`; `backend/mathmind/api/app.py:39-42, 148-154`; `backend/mathmind/mcp/server.py:798-837`
- **Description**: The REST API can list jobs, export/import knowledge, and read metrics; MCP exposes none of these. Conversely MCP resources have no REST equivalent. Neither interface authenticates; both default to loopback, but `mathmind-mcp --transport streamable-http --host 0.0.0.0` and `mathmind-api --host 0.0.0.0` are one flag away from network exposure with full filesystem/Lean/DB access. CORS is configured only for the API.
- **Impact**: Clients cannot rely on equivalent capabilities; an operator can accidentally expose a fully privileged local service.
- **Proposed fix**: Publish a capability parity matrix; add the missing MCP tools (list jobs, metrics, export) or document the intentional difference; refuse non-loopback binding without an explicit `--allow-remote` flag and document the trust model in `SECURITY.md`.

---

### ARCH-26 — Missing index on `jobs.created_at`

- **Severity**: Low
- **Category**: Schema / performance
- **Locations**: `backend/mathmind/knowledge/migrations/001_initial.sql:111` (`idx_jobs_status` only); `backend/mathmind/knowledge/repository.py:993-1001` (`ORDER BY created_at DESC LIMIT`)
- **Description**: `list_jobs` sorts the whole `jobs` table on every poll from the frontend. `knowledge_items` has the same issue for `list_items` (`repository.py:375-399`, ordered by `created_at`).
- **Proposed fix**: Add `idx_jobs_created_at` and `idx_knowledge_created_at` in a new numbered migration.

---

## 5. Performance Analysis: Why Demos and E2E Tests Are Slow

All numbers below were measured on this host with the project venv (`.venv\Scripts\python.exe`).

| Measurement | Result | Where it comes from |
| :--- | ---: | :--- |
| `analyze_structure` in-process | 0.049 s | computation |
| `analyze_structure` subprocess | 2.309 s | `worker_runner` spawn + imports + Lean probe |
| Cold import of `mathmind.operators.registry` | 1.53–1.66 s | eager `__init__` chains |
| `build_execution_environment` cold / warm | 0.358 s / 0.006 s | `lean --version` probe, then `lru_cache` |
| `verify_lean_code` first / second simple theorem | 0.93 s / 0.49 s | `lake env lean` cold start |
| Demo 02 (`representation`) | 17.4 s | 5 operator subprocesses |
| Demo 04 (`conjecture`) | 12.3 s | multiple operator subprocesses |
| Demo 05 (multi-operator + Lean) | 15.8 s | orchestrator steps + 2 Lean checks |
| E2E: `test_all_5_live_demos_execute_and_succeed` | **50.54 s** | pytest `--durations` |
| E2E: `test_benchmark_service_abc_and_ablations_fast_e2e` | **30.86 s** | pytest `--durations` |
| E2E file total | **81.47 s** | 4 passed |

**Root causes, in order of impact:**

1. **One cold interpreter per operator call** (ARCH-03). The actual math is milliseconds; ~2.26 s is startup. Every orchestration step, demo step, and benchmark task pays it. The demos call operators in subprocess mode by default (`core/config.py:27`), while benchmarks hardcode in-process (`benchmarks/agents.py:711`) — this explains why the demo test (50.5 s) is slower than the benchmark test (30.9 s) despite doing less mathematical work.
2. **Eager package `__init__` imports** pull sympy, numpy, networkx, scipy, sqlalchemy and pydantic into every worker even for a trivial operator (`operators/__init__.py:3-12`, `core/__init__.py:34-41`). Import profile: `_workers` ≈ 1.37 s.
3. **Lean probing per worker process** (`reproducibility.py:94-98`): the cache is per-process, so every worker pays ~0.36 s (and up to 5 s when elan is busy/locked, as observed during toolchain installation).
4. **Lean verification cold start** (0.5–0.9 s per call, `lean_backend.py:417-425`) plus no caching of compiled workspace artifacts.
5. **O(N) scans** (ARCH-12) become visible as the demo DBs and the E2E benchmark accumulate knowledge/telemetry rows, since the orchestrator re-aggregates telemetry on every step.

**Proposed fixes (highest ROI first):** a pre-warmed worker pool; lazy package `__init__` exports; pass `ExecutionEnvironment` into workers; default demos/tests to `in_process` (or make the mode explicit); incremental telemetry aggregates. Expected effect: operator call latency from ~2.3 s to ~50–150 ms, demo/E2E time from minutes to seconds.

---

## 6. Architectural Consistency Assessment

**Sound boundaries.** The dependency direction is mostly clean: `api/` and `mcp/` both sit on `operators/` + `orchestrator/` + `knowledge/`; `knowledge/` does not import `api/`; `benchmarks/` and `demos/` are decoupled through `core/registries.py` protocols. The anti-conflation matrix (`core/enums.py:28-44`) is a single source of truth used by both the repository and the MCP tier resource. Error DTOs are shared (`core/errors.py`), and the API/MCP error envelopes carry the same `error_code` vocabulary.

**Inconsistencies found.**
- Execution-mode propagation differs per surface (ARCH-16), so "the same operator call" behaves differently in REST, MCP, demos, and benchmarks.
- The repository owns commits while routes treat sessions as request-scoped; `import_bundle` mixes both (ARCH-14).
- Two parallel dispatch paths exist for `generate_intermediate_lemmas`/`rank_reasoning_paths` (ARCH-23).
- The API and MCP each create their own `JobManager` over the same database with no ownership model (ARCH-02, ARCH-08).
- Error handling strategy differs: FastAPI handlers produce structured envelopes, MCP converts to `ToolError` JSON, but engine-level failures are mostly swallowed (ARCH-20), so the outer envelopes often report "no results" rather than the real error.
- `ARCHITECTURE.md` is accurate about the tier model and storage schema but drifts on the `JobManager` implementation (ARCH-22) and omits the multi-process ownership caveat (ARCH-02).

---

## 7. Verified-Sound Areas (no findings)

- Epistemic tier/status matrix is enforced on create and promotion, and `VERIFIED_KNOWLEDGE` requires a non-null artifact (`repository.py:199-210`).
- SQLite connections do set `journal_mode=WAL`, `foreign_keys=ON`, and `busy_timeout=5000` on every connection (`db.py:17-26`).
- Subprocess execution drains stdout/stderr concurrently with a byte cap, enforces wall time, and terminates the process tree through a Job Object on Windows (`worker_runner.py:220-306, 437-562`).
- `CancellationToken` is thread-safe and supports a cross-process marker file (`cancellation.py:11-59`) — the mechanism exists, it is just not used by `JobManager` (ARCH-08).
- Worker output is size-checked before unpickling and unpickled only from the worker-written file (`worker_runner.py:508-526`).
- Parameterised SQL is used throughout; migration SQL is static (`db.py`, `repository.py`).
- Level-1 symbolic parsing has length, AST depth/node, exponent, and SymPy op-count guards (`sandbox.py:36-42, 340-435`).
- The Lean stage-1 lexical scan is comment-aware and string-aware, checks unauthorized imports, and `verified` requires exit code 0, no sorry, resolved axiom list, no unintended axioms, and statement match (`lean_backend.py:69-156, 459-466`).
- Bundle checksum canonicalisation is deterministic (`repository.py:141-160`).

---

## 8. Recommended Remediation Order

| Order | IDs | Rationale |
| :--- | :--- | :--- |
| 1 | ARCH-01 | Epistemic invariant breach; small, contained fix in import + artifact validation. |
| 2 | ARCH-02, ARCH-08 | Job ownership model; fixes multi-process corruption and fake cancellation together. |
| 3 | ARCH-06 | Guaranteed terminal job state; small change with high operational value. |
| 4 | ARCH-03, ARCH-04 | Worker pool + lazy imports + env snapshot; simultaneously fixes latency and the memory headroom. |
| 5 | ARCH-05, ARCH-07, ARCH-09, ARCH-19 | Bounded concurrency and complete resource enforcement. |
| 6 | ARCH-10, ARCH-11, ARCH-18 | Correctness of cancellation/caps and sandbox hardening. |
| 7 | ARCH-12, ARCH-13, ARCH-26 | Query and retention work; needs measurement after 4. |
| 8 | ARCH-14, ARCH-15 | Transaction and migration hygiene. |
| 9 | ARCH-16, ARCH-17 | Consistency of execution mode and route cancellation. |
| 10 | ARCH-20, ARCH-21 | Observability and probe/config robustness. |
| 11 | ARCH-22, ARCH-23, ARCH-24, ARCH-25 | Documentation and cleanup. |

---

## 9. Appendix: Reproduction Commands Used

```powershell
# Per-operator overhead (in-process vs subprocess)
.venv\Scripts\python.exe - <<'PY'
from mathmind.operators.registry import invoke_operator
import time
payload = {"expression": "(x + 1)^2 - (x^2 + 2*x + 1)", "domain": "expression"}
for mode in ("in_process", "subprocess"):
    t0 = time.perf_counter(); invoke_operator("analyze_structure", payload, execution_mode=mode)
    print(mode, round(time.perf_counter() - t0, 3))
PY

# Import profile of a worker module
.venv\Scripts\python.exe -X importtime -c "import mathmind.operators._workers" 2>&1 | Select-String "mathmind|sympy|networkx|sqlalchemy"

# Demo timings
Measure-Command { .venv\Scripts\python.exe demos\demo_02_representation_discovery.py | Out-Null }

# E2E durations
.venv\Scripts\python.exe -m pytest tests\e2e\test_demos_and_benchmarks_e2e.py --durations=5 -q
```

*No source files were modified during this review; `docs/reviews/wave1_architect.md` is the only file written.*
