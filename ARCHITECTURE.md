# MathMind Architecture

This document describes the layered architecture, execution model, persistence design, formal verification pipeline, and interface boundaries of **MathMind**.

---

## 1. High-Level Layered Design

```text
+-------------------------------------------------------------------------+
|                           Clients & Workbench                           |
|  React 19 + TypeScript UI (10 Views) | OpenCode | Antigravity | Python  |
+-----------------------------------+-------------------------------------+
                                    | HTTP/JSON (:8000)      | MCP 2.3.0 (stdio/HTTP/SSE)
                                    v                        v
+-------------------------------------------------------------------------+
|                        Interface & Transport Layer                      |
|  FastAPI REST API (backend/mathmind/api/)  | MCPServer (mathmind/mcp/)  |
+-----------------------------------+-------------------------------------+
                                    |
                                    v
+-------------------------------------------------------------------------+
|                  Orchestration, Operators & Job Layer                   |
|  AdaptiveOrchestrator (engine.py, classifier.py, learning.py)           |
|  11 Standardized Operators (registry.py, lemma_generator.py,            |
|  path_ranker.py) | JobManager (job_manager.py) | Protocol Registries    |
+-------------------+---------------------------+-------------------------+
                    |                           |
      +-------------+-------------+             |
      v                           v             v
+------------------+   +------------------+   +---------------------------+
| Worker Subprocess|   | Persistent Store |   | Lean 4 Formal Verifier    |
| worker_runner.py |   | SQLite (WAL, FK) |   | lean_backend.py           |
| Win32JobObject   |   | KnowledgeRepo    |   | 4-stage audit +           |
| sandbox.py (L1/2)|   | Similarity/DAG   |   | lean_workspace (Lean 4.37)|
+--------+---------+   +------------------+   +---------------------------+
         |
         v
+-------------------------------------------------------------------------+
|                 Computational Reasoning Engines (A – H)                 |
|  A: structure | B: representation | C: invariant  | D: analogy          |
|  E: recursion | F: counterexample | G: abstraction| H: experiment       |
+-------------------------------------------------------------------------+
```

The MCP interface has a native Rust implementation in `rust/crates/mathmind-mcp` (stdio) alongside the Python `MCPServer`; `scripts/launch_mcp.py` prefers the Rust release binary.

---

## 2. Package & Directory Layout

| Path | Responsibility |
| :--- | :--- |
| `backend/mathmind/core/` | Runtime settings (`config.py`), enums (`enums.py`), error hierarchy (`errors.py`), frozen Pydantic v2 DTOs (`schemas.py`), cooperative cancellation (`cancellation.py`), reproducibility metadata (`reproducibility.py`), two-level sandbox (`sandbox.py`), Win32 Job Object worker executor (`worker_runner.py`), and protocol registries (`registries.py`). |
| `backend/mathmind/engines/` | Modules A–H pure algorithmic engines (`structure.py`, `representation.py`, `invariant.py`, `analogy.py`, `recursion.py`, `counterexample.py`, `abstraction.py`, `experiment.py`). |
| `backend/mathmind/operators/` | All 11 standardized operators (`registry.py`, `_workers.py`, `lemma_generator.py`, `path_ranker.py`) and ThreadPool-backed SQLite `JobManager` (`job_manager.py`). |
| `backend/mathmind/orchestrator/` | Deterministic 7-class problem classifier (`classifier.py`), real-telemetry UCB1 `LearningLayer` (`learning.py`), and multi-step `AdaptiveOrchestrator` (`engine.py`). |
| `backend/mathmind/knowledge/` | SQLite + SQLAlchemy 2.x ORM (`models.py`), WAL/FK connection hooks & idempotent SQL migrations (`db.py`, `migrations/001_initial.sql`), hybrid structural similarity (`similarity.py`), and `KnowledgeRepository` (`repository.py`). |
| `backend/mathmind/verification/` | 4-stage Lean 4 formal verification backend (`lean_backend.py`). |
| `backend/mathmind/api/` | FastAPI application factory (`app.py`), dependency injection (`dependencies.py`), and 8 modular routers (`routes/*.py`). |
| `backend/mathmind/mcp/` | MCP 2.3.0 `MCPServer` (`server.py`) exposing 18 tools and 2 resources over `stdio`, `streamable-http`, and `sse` (Python fallback; the Rust server is stdio-only). |
| `rust/` | Six-crate Cargo workspace implementing MathMind natively: `mathmind-core` (domain types + exact expression engine), `mathmind-engines` (Modules A–H), `mathmind-orchestrator` (11 operators, UCB1, adaptive engine), `mathmind-knowledge` (SQLite tiered memory + hybrid search), `mathmind-lean` (4-stage Lean audit), and `mathmind-mcp` (MCP stdio JSON-RPC server with 23 tools, 4 prompts, 2 resources). |
| `lean_workspace/` | Standalone Lean 4.37.0 Lake package (`MathMindLean`) compiling against Lean core/`Init`/`Std` without network Mathlib fetches. |
| `frontend/` | React 19 + TypeScript + Vite 6 + Vitest 3 application serving 10 views with accessible ARIA navigation and inline SVG graphs. |
| `benchmarks/` | Non-leaking seed dataset, `public_core` and `synthetic_heldout` splits, deterministic Configs A/B/C, ablations, and runner. |
| `demos/` | Five live end-to-end demonstrations (`demo_01`–`demo_05`) and `DemoRegistry`. |
| `examples/` | Verified integration configs and runnable clients for OpenCode, Antigravity, Python Agent, and generic MCP `stdio`. |

The `rust/` workspace is the native implementation preferred by the launcher: it mirrors the Python JSON contracts and epistemic rules but runs the engines in-process with no Python runtime. It does not replace the FastAPI/frontend stack; the Python server remains the fallback and the only HTTP/SSE transport.

---

## 3. Epistemic Tiers & Anti-Conflation Architecture

MathMind strictly separates computational discovery from formal mathematical proof via two coupled enumerations in `backend/mathmind/core/enums.py`:

| `KnowledgeTier` | Permitted `VerificationStatus` | `verification_artifact_id` Requirement |
| :--- | :--- | :--- |
| `VERIFIED_KNOWLEDGE` | `VERIFIED` only | **Mandatory non-null** ID referencing a `VerificationArtifact` with `verified=True`, `has_sorry=False`, `forbidden_constructs=[]`, `unintended_axioms=[]`, `statement_matched=True`, `exit_code=0`. |
| `CANDIDATE_KNOWLEDGE` | `CANDIDATE` | Optional / null (symbolic algebra, analytical constructions, Python-only bounded checks). |
| `EXPERIMENTAL_EVIDENCE` | `EXPERIMENTAL`, `INCONCLUSIVE` | Optional / null (numerical sweeps, Monte Carlo, asymptotic fits, exhausted budgets). |
| `REJECTED_OR_INVALID_RESULTS` | `REFUTED`, `ERROR` | Optional / null (counterexample witnesses, execution errors). |

`KnowledgeRepository` enforces this invariant on creation, version promotion, and bundle import (`POST /api/v1/knowledge/import` re-runs local 4-stage Lean 4 verification on every imported `VERIFIED_KNOWLEDGE` item and downgrades any unverified item to `CANDIDATE_KNOWLEDGE`).

---

## 4. Worker Subprocess & Job Execution Model

1. **Synchronous & Async Operator Execution**:
   - `invoke_operator` validates input against `OPERATOR_INPUT_SCHEMAS[name]` and runs the operator worker through `run_with_budget(..., execution_mode="subprocess")` by default.
   - `worker_runner.py` spawns `python -m mathmind.core.worker_runner <in.pkl> <out.pkl>` inside an isolated temporary directory.
   - On Windows (`sys.platform == "win32"`), `Win32JobObject` attaches the child PID via `kernel32.CreateJobObjectW`, `SetInformationJobObject` (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` + `ProcessMemoryLimit`), and `AssignProcessToJobObject`.
   - Every 50 ms (`_POLL_INTERVAL_S = 0.05`), the parent checks `CancellationToken.is_cancelled()` and wall-clock elapsed time; breaching either calls `TerminateJobObject` to kill the entire process tree immediately.
2. **Async Job Lifecycle (`JobManager`)**:
   - Requests with `async_mode=true` return HTTP `202` (`JobSubmittedResponse`) with `poll_url = "/api/v1/jobs/{job_id}"`.
   - `JobManager` persists job state transitions (`PENDING` -> `RUNNING` -> `COMPLETED` / `FAILED` / `CANCELLED`) in SQLite.
   - On FastAPI/MCP startup, `reconcile_orphaned_jobs` marks any stale `PENDING` or `RUNNING` jobs left over from a prior crashed server process as `FAILED`.

---

## 5. SQLite Persistence Schema (`001_initial.sql`)

All SQLite connections execute `PRAGMA journal_mode=WAL;`, `PRAGMA foreign_keys=ON;`, and `PRAGMA busy_timeout=5000;`.

- `schema_migrations`: Tracks applied numbered SQL migrations (`001_initial`, etc.).
- `verification_artifacts`: Stores full Lean 4 stdout/stderr, `has_sorry`, `forbidden_constructs_json`, `axioms_used_json`, `unintended_axioms_json`, `statement_matched`, `verified`, and `environment_json`.
- `knowledge_items`: Stores title, domain, tier, verification_status, statement_text, canonical_form, SHA-256 `structural_fingerprint`, `reproducibility_json`, `version`, `parent_version_id`, and `verification_artifact_id`. Indexed on `(structural_fingerprint, canonical_form, tier)`, `domain`, `tier`, and `verification_status`.
- `knowledge_dependencies`: Directed typed edges (`DEPENDS_ON`, `DERIVED_FROM`, `ANALOGOUS_TO`, `REFUTES`, `REFINES`) with `ON DELETE CASCADE`.
- `experiments`: Persisted seeded experiment records from Module H.
- `operator_executions`: Real execution telemetry consumed by `LearningLayer` (`operator_name`, `problem_class`, `success`, `verified_yield`, `refuted`, `duration_ms`, `cost_score`).
- `jobs`: Persistent async job queue and result payloads.

---

## 6. Decoupling via Protocol Registries

To prevent `backend/mathmind/api/` from having any import-time dependency on `benchmarks/` or `demos/`, `core/registries.py` defines `DemoRegistryProtocol` and `BenchmarkServiceProtocol`. During FastAPI lifespan startup (`_auto_register_optional_services`), `api/app.py` attempts lazy registration of `demos.registry` and `benchmarks.runner`; if unavailable, `/api/v1/benchmarks/*` and `/api/v1/demos/*` return HTTP `503 SERVICE_UNAVAILABLE` cleanly.

---

## 7. Frontend Architecture (`frontend/src/`)

- **10 Application Views**:
  1. `DashboardView` — System health, tier/job counts, UCB1 learning telemetry, and quick navigation.
  2. `ProblemExplorerView` — Module A structure analysis & Module B representation graph explorer (with `RepresentationGraphSvg`).
  3. `InvariantExplorerView` — Module C invariant discovery with one-click prefill handoff to Verification Center.
  4. `AnalogyExplorerView` — Module D cross-domain structural alignment & claim transfer.
  5. `ConjectureLaboratoryView` — Module F conjecture attack, minimal counterexamples, domain restriction suggestions, and Operator 10 lemma decomposition.
  6. `ExperimentLaboratoryView` — Module H seeded experiments and asymptotic scaling plots (`AsymptoticChartSvg`).
  7. `KnowledgeGraphView` — Tier-filtered browsing, hybrid search, dependency DAG visualization (`KnowledgeDagSvg`), export/import, and guarded knowledge creation.
  8. `AgentPlaygroundView` — Adaptive orchestrator multi-step execution, Operator 11 path ranking, async job polling/cancellation, and `ScoreFactor` rationale inspection.
  9. `VerificationCenterView` — Lean 4 4-stage verification workbench with theorem source editor and audit artifact inspection.
  10. `BenchmarkCenterView` — Non-leaking dataset runner (Configs A/B/C + ablations), comparison SVG chart (`BenchmarkComparisonSvg`), and live execution of the 5 demos.
