# MathMind Development Guide

Conventions, local dev workflows, linting, testing, database migrations, and repository maintenance procedures for **MathMind**.

---

## 1. Local Development Workflow

### Starting the Backend & Frontend

Terminal 1 — FastAPI REST API (`http://127.0.0.1:8000`):
```powershell
powershell -ExecutionPolicy Bypass -File scripts/dev_backend.ps1
```

Terminal 2 — React + Vite Dev Server (`http://127.0.0.1:5173`, proxying `/api` and `/health` to `:8000`):
```powershell
powershell -ExecutionPolicy Bypass -File scripts/dev_frontend.ps1
```

### Running the MCP Server Directly

```powershell
# Preferred stdio launch: Rust release binary if present, else cargo build, else Python
uv run python scripts/launch_mcp.py --transport stdio

# Inspect the resolved backend/command without starting the server
uv run python scripts/launch_mcp.py --print-command --no-build --transport stdio

# stdio transport, Python server directly (logs strictly to stderr)
uv run mathmind-mcp --transport stdio

# streamable-http transport
uv run mathmind-mcp --transport streamable-http --host 127.0.0.1 --port 8001

# sse transport
uv run mathmind-mcp --transport sse --host 127.0.0.1 --port 8001
```

---

## 2. Code Quality, Linting & Type Checking

Ruff is configured in `pyproject.toml` (`line-length = 100`, `target-version = "py312"`, rules `E`, `F`, `I`, `W` with `E501` ignored):

```powershell
# Backend & Python lint
uv run ruff check backend tests benchmarks demos examples

# Frontend TypeScript check
Push-Location frontend; npm run typecheck; Pop-Location
```

---

## 3. Running Test Suites

`pyproject.toml` sets `[tool.pytest.ini_options] pythonpath = ["backend", "."]` and `asyncio_mode = "auto"`:

```powershell
# Full Python test suite (unit, mathematical, integration, API, MCP, E2E, regression)
uv run pytest tests/ -v --tb=short

# Frontend Vitest suite
Push-Location frontend; npm test -- --run; Pop-Location
```

### Testing Guidelines
- **Subprocess vs. In-Process Mode**: Production defaults to `MATHMIND_EXECUTION_MODE=subprocess`. Unit tests that exercise fast internal paths may pass `execution_mode="in_process"` where appropriate, while worker/sandbox/timeout/cancellation tests must verify real subprocess isolation.
- **Database Isolation**: Tests should always use temporary SQLite paths (`tmp_path / "test.db"`) via `init_db` or `create_app(db_path=...)` rather than touching `data/mathmind.db`.
- **Settings Cache**: When modifying environment variables in tests, call `mathmind.core.config.reset_settings_cache()` and `mathmind.core.reproducibility.clear_environment_probe_cache()`.

### Rust Workspace Checks

Run from `rust/` (the `rust-checks` CI job does exactly this on Ubuntu and Windows):

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p mathmind-mcp
```

The Lean-backed tests in `crates/mathmind-lean/tests/lean_verification.rs` print `skipping: Lean 4 executable not installed on host` and return early when no `lean` is on `PATH`; the pure cancellation test still runs. The `rust-checks` CI job intentionally does not install Lean, while the separate `lean-verification` job exercises the real Lean 4 toolchain.

---

## 4. Database Migrations

SQL migrations live in `backend/mathmind/knowledge/migrations/` as numbered `.sql` files (e.g., `001_initial.sql`).
- `apply_migrations(engine)` in `backend/mathmind/knowledge/db.py` applies pending scripts in lexicographical order inside `schema_migrations`.
- Migrations run automatically during `init_db()` and FastAPI lifespan startup.
- Keep migrations idempotent (`CREATE TABLE IF NOT EXISTS`, `CREATE INDEX IF NOT EXISTS`).

---

## 5. Frozen Cross-Layer Contracts

`backend/mathmind/core/schemas.py` and `backend/mathmind/core/enums.py` define the canonical contracts shared across:
1. Reasoning engines and operators
2. FastAPI REST routes
3. MCP 2.3.0 tool signatures
4. Frontend TypeScript interfaces (`frontend/src/types/mathmind.ts` and `frontend/src/api/client.ts`)

Any schema modification must update Pydantic models, MCP tool arguments, TypeScript interfaces, and contract tests together.

---

## 6. Atomic Commit Helper

Review or stage milestone-by-milestone commits without running destructive Git commands:

```powershell
# Dry-run overview of the full M1-M9 commit plan
powershell -ExecutionPolicy Bypass -File scripts/atomic_commits.ps1

# Stage files for a single milestone cleanly
powershell -ExecutionPolicy Bypass -File scripts/atomic_commits.ps1 -StageMilestone M7c -DryRun:$false
```
