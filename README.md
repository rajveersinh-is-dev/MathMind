# MathMind

**MathMind** is a deterministic, algorithmic **Mathematical Reasoning Augmentation Engine** designed as a callable computational tool for LLMs and AI research agents (never an LLM wrapper itself). It combines eight pure symbolic/graph/matrix/numerical/formal reasoning engines (Modules A–H), eleven typed and resource-budgeted reasoning operators, an adaptive UCB1 orchestrator backed by SQLite telemetry, a strictly tiered persistent mathematical memory system, a 4-stage Lean 4 formal verification backend, a native Rust MCP server (with a Python fallback), a FastAPI REST API, and a 10-view React + TypeScript web workbench. It ships as a zero-API-key MCP server and plugin for Claude Code, OpenCode, Antigravity, Cursor and Python agents.

---

## Core Design Principles

1. **Algorithmic, Not Heuristic-Text Wrapping**: Every mathematical computation runs genuine symbolic algebra (SymPy), linear/polynomial/graph algorithms (NumPy, SciPy, NetworkX), or Lean 4 kernel checking—never LLM generation.
2. **Strict Epistemic Anti-Conflation**:
   - Four mutually exclusive storage tiers: `VERIFIED_KNOWLEDGE`, `CANDIDATE_KNOWLEDGE`, `EXPERIMENTAL_EVIDENCE`, and `REJECTED_OR_INVALID_RESULTS`.
   - `VERIFIED_KNOWLEDGE` strictly requires `VerificationStatus.VERIFIED` **and** a non-null `verification_artifact_id` referencing a passing 4-stage Lean 4 `VerificationArtifact` (`exit_code=0`, `has_sorry=False`, `forbidden_constructs=[]`, `unintended_axioms=[]`, `statement_matched=True`).
   - Violations raise `TierPromotionError` (HTTP `422 TIER_PROMOTION_ERROR`).
3. **Full Reproducibility Metadata**: Every operator invocation, orchestrator run, experiment, and stored knowledge item records `ReproducibilityMetadata` (inputs, algorithm/version, parameters, seed, outputs, dynamic `ExecutionEnvironment`, timestamp, duration).
4. **Budgeted Subprocess Isolation**: Operator executions run in dedicated worker subprocesses enforced on Windows via pure-ctypes Win32 Job Objects (`ProcessMemoryLimit`, `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) and 50 ms cooperative cancellation polling; untrusted experiment predicates run in `python -I -S` with stripped `__builtins__`.

---

## Architecture at a Glance

- **Engines (Modules A–H)** (`backend/mathmind/engines/`):
  - **Module A (`structure.py`)**: Multi-domain parser (`expression`, `equation`, `sequence`, `recurrence`, `matrix`, `graph`, `set_relation`, `combinatorics`), canonical AST & dependency DAG, SHA-256 `structural_fingerprint`, symmetry group generators, equivalence checking.
  - **Module B (`representation.py`)**: NetworkX `RepresentationGraph` (`EQUIVALENT`, `IMPLIES`, `APPROXIMATION`) across algebraic forms, variable changes, KKT/Hessian optimization, companion matrices, generating functions, graph Laplacians, and elementary symmetric polynomials.
  - **Module C (`invariant.py`)**: Linear nullspace, degree-2/3 polynomial Vandermonde nullspace, modular congruences, matrix spectral/characteristic invariants, graph invariants, counterexample probes, and Lean-4 skeletons.
  - **Module D (`analogy.py`)**: Domain-independent structural signatures (1-WL graph color hash, spectra, algebraic axioms, recurrence order/roots), alignment classification (`EXACT_ISOMORPHISM` down to `SUPERFICIAL_RESEMBLANCE`), and target-domain claim validation.
  - **Module E (`recursion.py`)**: Exact rational Hankel RREF & Berlekamp–Massey linear recurrences, finite-difference polynomials, generating functions, `rsolve` closed forms, fixed-point diagnostics, matrix block/Kronecker self-similarity, and well-foundedness checks.
  - **Module F (`counterexample.py`)**: 4-stage conjecture attack (boundary/degenerate cases, seeded sweeps, bounded exhaustive search, symbolic difference solving), witness minimization, and weakest domain-restriction suggestions.
  - **Module G (`abstraction.py`)**: Explicit axiom checking (`Magma` through `Field`, `Poset`, `Lattice`, `Relation`, `UndirectedGraph`, `MetricSpace`, `FiniteTopologicalSpace`), preserved vs. lost properties, concrete back-transfer, and counterexample-driven refinement.
  - **Module H (`experiment.py`)**: Seeded (`PCG64`) symbolic sweeps, numerical evaluations, Monte Carlo trials, bounded exhaustive checks, and asymptotic scaling regressions ($O(1)$ to $O(2^n)$ with $R^2$).
- **11 Reasoning Operators & Adaptive Orchestrator** (`backend/mathmind/operators/`, `backend/mathmind/orchestrator/`): 9 module wrappers plus `generate_intermediate_lemmas` and `rank_reasoning_paths`, orchestrated by `AdaptiveOrchestrator` + `LearningLayer` (real SQLite UCB1 telemetry).
- **Persistent Knowledge & Lean 4 Verifier** (`backend/mathmind/knowledge/`, `backend/mathmind/verification/`, `lean_workspace/`): SQLite WAL-mode DB with SQL migrations, hybrid retrieval (fingerprint + feature cosine + AST Jaccard + text), dependency DAG traversal, checksummed export + Lean-reverified import, and 4-stage Lean 4.37.0 kernel audit.
- **Interfaces & Workbench** (`backend/mathmind/api/`, `backend/mathmind/mcp/`, `rust/`, `examples/`, `frontend/`): FastAPI REST API (`127.0.0.1:8000`), MCP 2.3.0 server (`stdio`, `streamable-http`, `sse`; 22 tools on the native Rust server, 18 on the Python fallback, 4 guided prompts, 2 resources), Claude Code plugin (`.claude-plugin/`, root `.mcp.json`), OpenCode skill (`.opencode/skills/mathmind/`), agent examples (Claude Code, OpenCode, Antigravity, Python Agent, Generic MCP), and a 10-view React/TypeScript/Vite frontend (`127.0.0.1:5173`).
- **Native Rust Workspace** (`rust/`): a six-crate Cargo workspace (`mathmind-core`, `mathmind-engines`, `mathmind-orchestrator`, `mathmind-knowledge`, `mathmind-lean`, `mathmind-mcp`) implementing the stdio MCP server, Modules A–H, the 11 operators and UCB1 orchestrator, SQLite knowledge memory, and the 4-stage Lean 4 audit natively. `scripts/launch_mcp.py` prefers its release binary and falls back to the Python server.

---

## Quick Start

From the repository root (`MathMind/`):

```powershell
# 1. Install Python dependencies (uv-managed)
uv sync --dev

# 1b. (Optional) build the native Rust MCP server; the launcher does this
# automatically when cargo is on PATH
Push-Location rust; cargo build --release -p mathmind-mcp; Pop-Location

# 2. Verify standalone Lean 4 workspace (with elan on PATH)
$env:PATH = "C:\Users\davea\.elan\bin;" + $env:PATH
Push-Location lean_workspace; lake build; Pop-Location

# 3. Start backend REST API (http://127.0.0.1:8000)
powershell -ExecutionPolicy Bypass -File scripts/dev_backend.ps1

# 4. In another terminal, install and start frontend (http://127.0.0.1:5173)
Push-Location frontend; npm ci; Pop-Location
powershell -ExecutionPolicy Bypass -File scripts/dev_frontend.ps1
```

### Run Tests, Demos, Benchmarks & Clean-Room Check

```powershell
# Run backend test suites
uv run pytest tests/ -v --tb=short

# Run frontend typecheck, Vitest, and production build
Push-Location frontend; npm run typecheck; npm test -- --run; npm run build; Pop-Location

# Run the 5 live end-to-end demonstrations
uv run python demos/run_all_demos.py

# Run reproducible benchmarks (Configs A, B, C + ablations)
uv run python -m benchmarks.runner --include-ablations --output benchmarks/results/latest_report.json

# Run full clean-room verification against an isolated temp DB
powershell -ExecutionPolicy Bypass -File scripts/clean_room_verify.ps1
```

---

## Agent Integration (Zero API Keys)

MathMind is a first-class plugin and MCP server for AI agents. The root [`.mcp.json`](.mcp.json) launches `scripts/launch_mcp.py --transport stdio` with no external API keys; the launcher prefers the native Rust release binary, builds it when cargo is available, and otherwise uses the Python server. The only optional variable is `MATHMIND_LOG_LEVEL`.

| Agent | What ships | Verify |
| :--- | :--- | :--- |
| **Claude Code** | `.claude-plugin/plugin.json`, `.claude-plugin/skills/mathmind/SKILL.md`, `.mcp.json` | `uv run python examples/claude_code/verify_claude_code.py` |
| **OpenCode** | `.opencode/skills/mathmind/SKILL.md`, `examples/opencode/opencode.json` | `uv run python examples/opencode/verify_opencode.py` |
| **Antigravity** | `examples/antigravity/mcp_config.json` | `uv run python examples/antigravity/verify_antigravity.py` |
| **Python agents** | `examples/generic_mcp_client/mcp_client_demo.py`, `examples/python_agent/agent_workflow.py` | `uv run python examples/generic_mcp_client/mcp_client_demo.py` |

The MCP surface is **22 tools on the native Rust server** (11 reasoning operators, 9 service tools and 2 composites: `batch_investigate`, `verify_and_store`) or **18 tools on the Python fallback** (11 reasoning operators plus orchestrator, knowledge, Lean 4 verification and job control), with the same **4 guided prompts** (`investigate_problem`, `discover_and_verify_invariant`, `refute_or_repair_conjecture`, `formalize_and_verify_lean4`) and **2 read-only resources** (`mathmind://operators/catalog`, `mathmind://knowledge/tiers`). See [MCP_INTEGRATION.md](MCP_INTEGRATION.md) for per-client setup, including Cursor.

---

## Documentation Index

| Document | Purpose |
| :--- | :--- |
| [ARCHITECTURE.md](ARCHITECTURE.md) | System layers, data flow, DB schema, Win32 Job Object worker model, and frontend views |
| [INSTALLATION.md](INSTALLATION.md) | Prerequisites, environment variables, Python/Lean 4/Node setup |
| [DEVELOPMENT.md](DEVELOPMENT.md) | Coding conventions, linting, testing, migrations, and dev scripts |
| [MATHEMATICAL_METHODS.md](MATHEMATICAL_METHODS.md) | Algorithmic details of Modules A–H, Lemma Generator, Path Ranker, UCB1, and Lean 4 audit |
| [API_REFERENCE.md](API_REFERENCE.md) | Complete FastAPI REST endpoints, frozen DTO contracts, and error codes |
| [MCP_INTEGRATION.md](MCP_INTEGRATION.md) | MCP server transports, the Rust/Python tool surfaces, 4 prompts, 2 resources, zero-key plugin setup, and agent client configs (Claude Code, OpenCode, Antigravity, Cursor, Python) |
| [SECURITY.md](SECURITY.md) | Level 1 AST/SymPy sandbox, Level 2 `python -I -S` sandbox, Win32 Job Objects, Lean 4 audit |
| [BENCHMARKS.md](BENCHMARKS.md) | Benchmark methodology, non-leaking seed design, configs A/B/C, ablations (Draft — final numbers in M9) |
| [LIMITATIONS.md](LIMITATIONS.md) | Honest host and architectural limitations (no Mathlib cache, no external LLM keys, etc.) |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Contribution workflow, anti-conflation rules, and milestone commit policy |
| [docs/REFERENCES.md](docs/REFERENCES.md) | Verified mathematical and CS bibliography |
| [docs/ISSUE_LEDGER.md](docs/ISSUE_LEDGER.md) | Persistent defect and autonomous review cycle ledger |
| [docs/DEVELOPMENT_LOG.md](docs/DEVELOPMENT_LOG.md) | Chronological milestone engineering log |
