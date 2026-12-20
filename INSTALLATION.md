# MathMind Installation Guide

This guide covers setting up **MathMind** from scratch on Windows (primary verified host) and Linux/macOS CI environments.

---

## 1. Prerequisites

| Tool | Required Version | Verified Host Version | Notes |
| :--- | :--- | :--- | :--- |
| **Python** | `>=3.12, <3.16` | `3.15.2` (`.python-version`: `3.15`) | Managed via `uv`. |
| **uv** | Latest | Installed at `C:\Users\davea\.local\bin\uv.exe` | Handles virtualenvs, `uv.lock`, and script entrypoints. |
| **Node.js & npm** | Node `>=20` / npm `>=10` | Node `v26.14.0`, npm `11.21.3` | Required for `frontend/` Vite + React + TypeScript + Vitest. |
| **Lean 4 & Lake (elan)** | `leanprover/lean4:v4.37.0` | Lean `4.37.0`, Lake `5.0.0` | Optional for basic exploration, **required** for `VERIFIED_KNOWLEDGE` proofs (`C:\Users\davea\.elan\bin`). |
| **Rust (optional)** | stable toolchain | `cargo 1.100.1`, `rustfmt`, `clippy` | Only for `rust-checks` and the native MCP binary. `scripts/launch_mcp.py` falls back to Python when cargo or the binary is absent. |

> **Mathlib Note**: MathMind's `lean_workspace/` is configured as a standalone Lean `4.37.0` package (`MathMindLean`) using Lean 4 core/`Init`/`Std` only. It does **not** require downloading or caching Mathlib.

---

## 2. Backend Installation (`uv`)

From the repository root (`MathMind/`):

```powershell
# Install all runtime and development dependencies from uv.lock
uv sync --dev
```

Key pinned dependencies installed via `pyproject.toml` / `uv.lock`:
- Symbolic & Scientific: `sympy>=1.14.0`, `numpy>=2.0.0`, `scipy>=1.14.0`, `networkx>=3.3`
- API & MCP: `fastapi>=0.115.0`, `uvicorn>=0.32.0`, `pydantic>=2.10.0`, `sqlalchemy>=2.0.35`, `mcp>=2.0.0`, `httpx>=0.28.0`
- Dev/Test: `pytest>=8.3.0`, `pytest-asyncio>=0.24.0`, `ruff>=0.8.0`

Console script entrypoints installed into `.venv`:
- `mathmind-api` -> `mathmind.api.app:main`
- `mathmind-mcp` -> `mathmind.mcp.server:main`

The shipped MCP configs launch `uv run python scripts/launch_mcp.py --transport stdio`. The launcher prefers `rust/target/release/mathmind-mcp[.exe]`, builds it with cargo when cargo is available, and otherwise uses the `mathmind-mcp` Python entrypoint, so no Rust toolchain is required for a working setup.

---

## 3. Lean 4 Workspace Setup

Ensure `elan` / `lean` / `lake` are on `PATH` (or configure `MATHMIND_ELAN_BIN`):

```powershell
$env:PATH = "C:\Users\davea\.elan\bin;" + $env:PATH
lean --version
Push-Location lean_workspace
lake build
Pop-Location
```

Expected `lean --version` output on the verified Windows host:
`Lean (version 4.37.0, x86_64-w64-windows-gnu)`

---

## 4. Frontend Installation (`frontend/`)

```powershell
Push-Location frontend
npm ci
npm run typecheck
npm test -- --run
npm run build
Pop-Location
```

---

## 5. Environment Configuration (`.env.example`)

Copy `.env.example` if overriding defaults:

| Variable | Default | Description |
| :--- | :--- | :--- |
| `MATHMIND_PROJECT_ROOT` | Auto-detected repo root | Overrides workspace root resolution. |
| `MATHMIND_DB_PATH` | `data/mathmind.db` | SQLite database path (relative to `project_root` or absolute). |
| `MATHMIND_HOST` | `127.0.0.1` | FastAPI Uvicorn bind host. |
| `MATHMIND_PORT` | `8000` | FastAPI Uvicorn bind port. |
| `MATHMIND_MCP_HOST` | `127.0.0.1` | MCP HTTP/SSE bind host. |
| `MATHMIND_MCP_PORT` | `8001` | MCP HTTP/SSE bind port. |
| `MATHMIND_EXECUTION_MODE` | `subprocess` | Operator execution mode: `subprocess` (Win32 Job Object isolated) or `in_process`. |
| `MATHMIND_LEAN_WORKSPACE` | `lean_workspace` | Directory containing `lakefile.toml` and `lean-toolchain`. |
| `MATHMIND_ELAN_BIN` | `C:\Users\davea\.elan\bin` | Directory containing `lean` and `lake` executables. |
| `MATHMIND_LEAN_TIMEOUT_S` | `30.0` | Default Lean 4 compilation timeout in seconds. |
| `MATHMIND_LOG_LEVEL` | `INFO` | Logging verbosity (`DEBUG`, `INFO`, `WARNING`, `ERROR`). |
| `OPENAI_API_KEY` | *(unset)* | Optional external LLM key for benchmark comparison only (never used by MathMind core). |

---

## 6. Clean-Room Verification

Run the automated clean-room verification script to validate Python sync, Lean build, frontend build/tests, live API health, operator calls, anti-conflation `422`, Lean 4 verification, all 5 demos, benchmarks, and MCP `stdio` client connectivity against an isolated temporary SQLite database:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/clean_room_verify.ps1
```
