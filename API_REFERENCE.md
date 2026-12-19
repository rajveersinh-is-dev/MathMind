# MathMind REST API Reference

Base URL (default): `http://127.0.0.1:8000`
CORS origins enabled: `http://127.0.0.1:5173`, `http://localhost:5173`.
All request/response models are defined in `backend/mathmind/core/schemas.py`.

## Authentication

Bearer authentication is optional and controlled by the `MATHMIND_API_TOKEN`
environment variable:

- When `MATHMIND_API_TOKEN` is **unset**, no credentials are required. This is
  only appropriate for the default loopback bind (`127.0.0.1`); binding to a
  non-loopback host without a token logs a startup security warning.
- When `MATHMIND_API_TOKEN` is **set**, every `/api/v1/*` request must send
  `Authorization: Bearer <token>`. `GET /api/v1/health` and CORS preflight
  (`OPTIONS`) are exempt so liveness probes keep working.
- A missing, malformed, or incorrect token returns `401` with
  `error_code: "UNAUTHORIZED"` and a `WWW-Authenticate: Bearer` header. Token
  comparison uses a constant-time digest comparison.

```http
GET /api/v1/operators HTTP/1.1
Authorization: Bearer <MATHMIND_API_TOKEN>
```

---

## 1. Error Envelope & HTTP Status Codes

Domain and validation errors return a uniform JSON envelope:

```json
{
  "detail": "Human-readable error description",
  "message": "Human-readable error description",
  "error_type": "TierPromotionError",
  "error_code": "TIER_PROMOTION_ERROR",
  "details": {}
}
```

| Exception / Condition | HTTP Status | `error_code` |
| :--- | :---: | :--- |
| `UnsupportedNotationError` | `400` | `UNSUPPORTED_NOTATION` |
| `SandboxViolationError` | `400` | `SANDBOX_VIOLATION` |
| Missing/invalid bearer token (when `MATHMIND_API_TOKEN` is set) | `401` | `UNAUTHORIZED` |
| `MathMindError` (base) | `400` | `MATHMIND_ERROR` |
| `KnowledgeNotFoundError` | `404` | `NOT_FOUND` |
| `BudgetExceededError` | `408` | `BUDGET_EXCEEDED` |
| `CancelledError` | `409` | `OPERATION_CANCELLED` |
| `DuplicateKnowledgeError` | `409` | `DUPLICATE_KNOWLEDGE` |
| `TierPromotionError` | `422` | `TIER_PROMOTION_ERROR` |
| `VerificationError` | `422` | `VERIFICATION_ERROR` |
| `RequestValidationError` / `ValidationError` | `422` | `VALIDATION_ERROR` |
| Unmounted optional Benchmark/Demo service | `503` | `SERVICE_UNAVAILABLE` |

---

## 2. System & Telemetry Endpoints

### `GET /health` and `GET /api/v1/health`
Probes SQLite connectivity, Level 1 sandbox parser health, Lean 4 binary availability/version, and Mathlib presence.

**Response `200`**:
```json
{
  "status": "ok",
  "db_ok": true,
  "lean_available": true,
  "lean_version": "Lean (version 4.37.0, x86_64-w64-windows-gnu)",
  "mathlib_available": false,
  "sandbox_ok": true
}
```

### `GET /api/v1/metrics`
Returns `MetricsResponse`:
- `knowledge_counts_by_tier`: counts across all 4 `KnowledgeTier` values
- `job_counts_by_status`: counts across job states
- `total_operator_executions`: integer count from `operator_executions`
- `learning_stats`: list of `OperatorLearningStat`

---

## 3. Reasoning Operators (`/api/v1/operators`)

### `GET /api/v1/operators`
Returns `{ "operators": [ { "name", "description", "module", "input_schema" }, ... ] }` for all **11** standardized reasoning operators.

### `POST /api/v1/operators/{operator_name}`
Invokes one of the 11 operators synchronously (`200 OperatorOutput`) or asynchronously (`202 JobSubmittedResponse` when `async_mode: true`).

**Request Envelope (`OperatorInvokeRequest`)**:
```json
{
  "input": {},
  "budget": {
    "max_wall_time_s": 15.0,
    "max_cpu_time_s": 10.0,
    "max_memory_mb": 1024,
    "max_iterations": 5000,
    "max_output_bytes": 262144
  },
  "async_mode": false,
  "seed": 20261215
}
```

**Valid `operator_name` values and `input` schemas**:
1. `analyze_structure` (`AnalyzeStructureInput`): `expression`, `domain` (`"auto" | "expression" | "equation" | "sequence" | "recurrence" | "matrix" | "graph" | "set_relation" | "combinatorics"`), `payload`, `compare_with`.
2. `search_representations` (`SearchRepresentationsInput`): `expression`, `domain`, `payload`, `target_forms`, `max_depth` (`1..6`).
3. `discover_invariants` (`DiscoverInvariantsInput`): `system_type` (`"recurrence" | "transition" | "matrix" | "graph" | "algebraic"`), `transitions`, `initial_state`, `matrix`, `edges`, `expression`, `max_degree` (`1..4`), `modulus` (`2..10007`).
4. `transfer_analogy` (`TransferAnalogyInput`): `source` (required dict), `target` (required dict), `source_claim`.
5. `find_recursive_structure` (`FindRecursiveStructureInput`): `sequence`, `expression`, `matrix`, `max_order` (`1..20`).
6. `attack_conjecture` (`AttackConjectureInput`): `conjecture` (required), `domain` (`"integers" | "naturals" | "reals" | "algebra" | "graph" | "matrix"`), `variables`, `assumptions`, `search_bound` (`1..500`), `trials` (`1..50000`).
7. `abstract_problem` (`AbstractProblemInput`): `problem` (required dict), `target_structures`.
8. `refine_abstraction` (`RefineAbstractionInput`): `problem` (required dict), `current_abstraction` (required), `counterexample`, `required_properties`.
9. `experiment` (`ExperimentInput`): `experiment_type` (`"symbolic_sweep" | "numerical_eval" | "monte_carlo" | "bounded_exhaustive" | "asymptotic_scaling"`), `expression` (required), `parameters`, `predicate`, `trials` (`1..50000`).
10. `generate_intermediate_lemmas` (`GenerateIntermediateLemmasInput`): `target_statement` (required), `domain`, `assumptions`, `max_lemmas` (`1..20`).
11. `rank_reasoning_paths` (`RankReasoningPathsInput`): `problem` (required dict), `candidate_paths`, `objective` (`"accuracy" | "verification_yield" | "low_cost" | "balanced"`), `max_paths` (`1..20`).

---

## 4. Adaptive Orchestrator & Learning Layer

### `POST /api/v1/orchestrate`
Runs multi-step adaptive orchestration (`OrchestrateRequest`: `problem`, `goal`, `max_steps` `1..15`, `budget`, `seed`, `async_mode`).
- Returns `200 OrchestrateResponse` (`orchestration_id`, `problem_class`, `steps` with `rationale_breakdown: list[ScoreFactor]`, `final_verification_status`, `summary`, `suggested_next_operations`, `reproducibility`), or `202 JobSubmittedResponse` if `async_mode=true`.

### `GET /api/v1/orchestrator/learning`
Optional query parameter: `problem_class`. Returns `LearningTelemetryResponse` (`total_executions`, `stats: list[OperatorLearningStat]`) computed from real SQLite `operator_executions` rows.

---

## 5. Async Jobs (`/api/v1/jobs`)

- `GET /api/v1/jobs?limit=50`: List recent jobs (`list[JobStatusResponse]`).
- `GET /api/v1/jobs/{job_id}`: Poll job status, progress (`0.0..1.0`), `result`, or `error`.
- `POST /api/v1/jobs/{job_id}/cancel`: Trigger cooperative `CancellationToken` and terminate any running worker subprocess / Win32 Job Object.

---

## 6. Persistent Knowledge System (`/api/v1/knowledge`)

- `GET /api/v1/knowledge`: Query params `tier`, `domain`, `verification_status`, `limit` (`1..500`), `offset` (`>=0`). Returns `list[KnowledgeItemDTO]`.
- `POST /api/v1/knowledge` (`KnowledgeCreateRequest`):
  - Enforces strict anti-conflation (`TIER_PROMOTION_ERROR` HTTP `422` if `VERIFIED_KNOWLEDGE` lacks `VerificationStatus.VERIFIED` and a valid passing `verification_artifact_id`).
  - Handles duplicates on `(structural_fingerprint, canonical_form, tier)` via `on_duplicate`: `"return_existing"` (`200`), `"create_version"` (`201` with `version + 1` and `parent_version_id`), or `"error"` (`409 DUPLICATE_KNOWLEDGE`).
  - Validates and inserts `dependencies` atomically in the same transaction.
- `GET /api/v1/knowledge/{item_id}`: Fetch a single `KnowledgeItemDTO`.
- `GET /api/v1/knowledge/{item_id}/dependencies`: Fetch `KnowledgeGraphResponse` (`nodes`, `edges`, `ancestors`, `descendants`).
- `POST /api/v1/knowledge/search` (`KnowledgeSearchRequest`): Hybrid search combining exact `structural_fingerprint`, feature-vector cosine similarity, AST-token Jaccard similarity, and text match (`KnowledgeSearchResponse`).
- `GET /api/v1/knowledge/export?tier=...`: Export `KnowledgeExportBundle` with SHA-256 `checksum_sha256`, `items`, `dependencies`, and `verification_artifacts`.
- `POST /api/v1/knowledge/import`: Validates checksum and **re-runs local 4-stage Lean 4 verification** on every `VERIFIED_KNOWLEDGE` item; items failing local Lean verification are downgraded to `CANDIDATE_KNOWLEDGE` and listed in `downgraded_ids` + `warnings` (`KnowledgeImportResponse`).

---

## 7. Formal Verification (`/api/v1/verify`)

- `POST /api/v1/verify/lean` (`LeanVerifyRequest`: `lean_source`, `theorem_name`, `expected_statement`, `knowledge_item_id`, `timeout_s`): Executes the 4-stage Lean 4 audit and persists a `VerificationArtifactDTO`.
- `GET /api/v1/verify/artifacts?limit=50`: List verification artifacts.
- `GET /api/v1/verify/artifacts/{artifact_id}`: Fetch a specific verification artifact.

---

## 8. Experiments (`/api/v1/experiments`)

- `GET /api/v1/experiments?limit=50`: List persisted `ExperimentRecordDTO` entries.
- `POST /api/v1/experiments/run` (`ExperimentRunRequest`: `ExperimentInput` + `seed`): Executes Module H (using Level 2 sandbox for any `predicate`) and persists the experiment record.

---

## 9. Benchmarks & Live Demos

Backed lazily via `ServiceRegistry` (`BenchmarkServiceProtocol` and `DemoRegistryProtocol`); returns `503 SERVICE_UNAVAILABLE` if optional packages are unmounted:
- `GET /api/v1/benchmarks/datasets` -> `list[BenchmarkDatasetSummary]`
- `POST /api/v1/benchmarks/run` (`BenchmarkRunRequest`) -> `BenchmarkReportDTO`
- `GET /api/v1/benchmarks/results` -> `list[BenchmarkReportDTO]`
- `GET /api/v1/demos` -> `list[DemoDescriptor]`
- `POST /api/v1/demos/{demo_id}/run` -> `DemoRunResultDTO`
