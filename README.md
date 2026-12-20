# MathMind

**A deterministic, kernel-verified Mathematical Reasoning Augmentation Engine built for AI research agents.**

[![CI](https://github.com/rajveersinh-is-dev/MathMind/actions/workflows/ci.yml/badge.svg)](https://github.com/rajveersinh-is-dev/MathMind/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-orange.svg)](rust/Cargo.toml)
[![Lean 4](https://img.shields.io/badge/Lean%204-Mathlib%20Kernel%20Audit-4b8bbe.svg)](lean_workspace/)
[![MCP](https://img.shields.io/badge/MCP-2025--06--18%20%E2%80%A2%2023%20Tools-10b981.svg)](MCP_INTEGRATION.md)
[![Zero API Keys](https://img.shields.io/badge/LLM%20API%20Keys-None%20Required-6366f1.svg)](#agent-integration-zero-api-keys)

MathMind gives coding and research agents (**Claude Code**, **OpenCode**, **Antigravity**, **Cursor**, and custom Python agents) genuine computational mathematics tools—not another chatbot or prompt wrapper. Every reasoning step executes real symbolic, algebraic, matrix, graph, numerical, or formal algorithms and returns compact, typed, reproducible JSON with strict epistemic verification tags.

It ships as a **native 6-crate Rust MCP server** (`mathmind-mcp`, **~76× faster cold start** and **~23× faster median operator latency** than Python), with a full **Python + FastAPI fallback**, a **4-stage Lean 4 + Mathlib kernel verifier**, and a **10-view React + TypeScript workbench**.

### What's new in 0.2.0

- **23-tool native MCP surface**: the Rust server now also ships `batch_verify_lean` (several Lean 4 audits in one bounded call); the Python fallback keeps its 18 tools.
- **Output verbosity**: every tool accepts `verbosity: "minimal"`, and `--compact` makes it the server default for context-tight agent loops.
- **One-line installers**: [`scripts/install.ps1`](scripts/install.ps1) / [`scripts/install.sh`](scripts/install.sh) fetch a checksum-verified release binary; [`.github/workflows/release.yml`](.github/workflows/release.yml) builds Windows x64, Linux x64 and macOS arm64/x64 assets.
- **Lean memory caps**: each Lean process runs with `-M <mb>` (default 2048 MiB) plus a Unix `ulimit -v` backstop, mitigating `W22-L-03` (see [SECURITY.md](SECURITY.md) §4.1).
- **Knowledge upgrades**: SQLite FTS5 full-text pushdown with graceful fallback, and HMAC-SHA256-signed export bundles verified in constant time.
- **New native engines**: exact calculus (integration table, rational Taylor series, linear ODEs), number theory (deterministic Miller-Rabin, Pollard rho, CRT, Diophantine solving, totient, generating-function coefficients) and Markov-chain / generating-function analogies.
- **Hard-math evaluation**: [`benchmarks/datasets/hard_math_eval.json`](benchmarks/datasets/hard_math_eval.json) driven by [`benchmarks/eval_harness.py`](benchmarks/eval_harness.py), with measured results in [BENCHMARKS.md](BENCHMARKS.md).
- **Evidence on the record**: [CHANGELOG.md](CHANGELOG.md) and a real captured [docs/WORKED_TRANSCRIPT.md](docs/WORKED_TRANSCRIPT.md).

---

## Install in one line

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/rajveersinh-is-dev/MathMind/main/scripts/install.ps1 | iex
```

Linux/macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/rajveersinh-is-dev/MathMind/main/scripts/install.sh | bash
```

Both scripts download the matching `mathmind-mcp` binary from the latest GitHub Release, verify it against `SHA256SUMS.txt`, run `mathmind-mcp health`, and print ready-to-paste MCP configs. Pin a release with `MATHMIND_VERSION` or change the destination with `MATHMIND_INSTALL_DIR`.

---

## Why MathMind?

LLMs routinely confuse plausible algebra with proof, miss edge-case counterexamples, and drift across domains. MathMind gives agents an honest computational co-processor:

| MathMind **is** | MathMind **is not** |
| :--- | :--- |
| Genuine algorithms (exact `BigRational`, polynomial/matrix/graph algebra, Lean 4 kernel checking) | An LLM wrapper or prompt pack |
| Strictly separated **4-tier knowledge memory** (never conflating conjectures with theorems) | A store that trusts unverified claims |
| **Zero-API-key** local MCP server & plugin with concurrent stdio dispatch | A cloud SaaS requiring provider keys |
| Reproducible & auditable (`ReproducibilityMetadata` on every result) | A black-box answer generator |

---

## Send This to Your AI to Get Started

Copy and paste this into Claude Code, OpenCode, Antigravity, Cursor, or any MCP-capable coding agent:

```text
Set up MathMind (https://github.com/rajveersinh-is-dev/MathMind.git) as a zero-API-key local MCP server for yourself:

1. Clone https://github.com/rajveersinh-is-dev/MathMind.git and enter the repo directory.
2. Run `uv sync --dev` to install the Python launcher/fallback environment.
3. If `cargo` is installed, run `cargo build --release -p mathmind-mcp` inside `rust/`; otherwise install a prebuilt binary with `scripts/install.ps1` (Windows) / `scripts/install.sh` (Linux/macOS), or let the launcher fall back to Python automatically.
4. Configure your MCP client to run:
   command: `uv`
   args: `["run", "python", "scripts/launch_mcp.py", "--no-build", "--transport", "stdio"]`
   cwd: `<path-to-cloned-MathMind>`
   (No LLM API keys are needed. Or load the repo directly as a plugin via `.claude-plugin/plugin.json` / `.mcp.json`.)
5. Verify the install by running `uv run python examples/claude_code/verify_claude_code.py` (or `.\rust\target\release\mathmind-mcp.exe health` on Windows / `./rust/target/release/mathmind-mcp health` on macOS/Linux).
6. Call `system_health` or `analyze_structure` to confirm it works, and remember: never treat `CANDIDATE` or `EXPERIMENTAL` results as `VERIFIED`—only a passing Lean 4 kernel check via `verify_lean` / `verify_and_store` certifies `VERIFIED_KNOWLEDGE`.
```

---

## A Real MCP Exchange

Abridged from the captured stdio session in [docs/WORKED_TRANSCRIPT.md](docs/WORKED_TRANSCRIPT.md) (release binary, MCP `2025-06-18`), attacking Euler's polynomial:

Request:

```json
{"jsonrpc": "2.0", "id": 3, "method": "tools/call",
 "params": {"name": "attack_conjecture",
            "arguments": {"conjecture": "n^2 + n + 41 is prime",
                          "domain": "naturals", "search_bound": 60}}}
```

Response (`result.content[0].text`, abridged; the full frame is in the transcript):

```json
{"operation_id": "op_attack_conjecture_82a998b52f07f323",
 "verification_status": "REFUTED",
 "evidence": [{"kind": "counterexample_witness",
               "counterexample": {"n": "40"},
               "data": {"lhs_value": "1681", "rhs_value": "prime",
                        "total_counterexamples": 18}}]}
```

`n = 40` gives `40² + 40 + 41 = 1681 = 41²`, so the conjecture is refuted with an independently checkable witness. The same transcript also captures an invariant-discovery call and a kernel-verified Lean 4 theorem (`verified: true`, axioms `["propext"]`).

---

## Measured Performance (Rust vs. Python MCP)

Measured end-to-end over stdio JSON-RPC 2.0 on Windows 11 (11th Gen Intel i5-11260H, 12 logical CPUs; Python 3.15.2 `in_process` vs. release `mathmind-mcp.exe` 0.1.0, `rustc 1.100.1`). Full methodology, raw samples, and per-problem breakdowns are in [benchmarks/RUST_BENCHMARK_REPORT.md](benchmarks/RUST_BENCHMARK_REPORT.md) and [`benchmarks/results/rust_vs_python_benchmark.json`](benchmarks/results/rust_vs_python_benchmark.json).

| Metric | Native Rust (`mathmind-mcp`) | Python Fallback (`in_process`) | Speed-up |
| :--- | ---: | ---: | ---: |
| **Cold-start `initialize` (median / p95)** | **41.92 ms** / 55.25 ms | 3,175.97 ms / 4,574.42 ms | **75.76×** |
| **Cold-start `tools/list` (median / p95)** | **46.67 ms** / 59.54 ms | 3,180.34 ms / 4,579.62 ms | **68.15×** |
| **Operator median / p95 latency (32 problems × 5)** | **1.08 ms** / 10.11 ms | 24.71 ms / 346.47 ms | **22.90×** (p95 **34.27×**) |
| **Operator throughput** | **351.76 calls/s** | 9.27 calls/s | **37.9×** |
| **Highlight: Fibonacci recurrence recovery** | **0.90 ms** | 224.04 ms | **248.74×** |
| **Highlight: Polynomial identity counterexample** | **11.55 ms** | 1,079.41 ms | **93.47×** |
| **Capability parity / Negative controls / Services** | **32/32 · 8/8 · 5/5** | **32/32 · 8/8 · 5/5** | — |
| **False `VERIFIED` / Failure modes / Divergences** | **0 / 0 / 0** | **0 / 0 / 0** | — |

---

## Architecture

```mermaid
flowchart LR
    Agents["AI Agents<br/>(Claude Code, OpenCode,<br/>Antigravity, Cursor, Python)"]
    Launcher["scripts/launch_mcp.py<br/>(--build-timeout 20s)"]
    MCP["mathmind-mcp (Rust)<br/>Concurrent stdio · 23 Tools<br/>4 Prompts · 2 Resources"]
    PyMCP["Python MCP / FastAPI<br/>(Fallback · 18 Tools · REST)"]
    UI["React + TS Workbench<br/>(10 Inspection Views)"]

    subgraph Core["Native Rust Engine Stack (unsafe_code = forbid)"]
        Orch["mathmind-orchestrator<br/>11 Operators · UCB1 Bandit"]
        Eng["mathmind-engines<br/>Modules A–H (Exact Math)"]
        Know["mathmind-knowledge<br/>SQLite WAL · 4-Tier DAG"]
        Lean["mathmind-lean<br/>4-Stage Kernel Audit"]
        CoreCrate["mathmind-core<br/>AST · BigRational · Sandbox"]
    end

    Agents -->|MCP JSON-RPC 2.0| Launcher
    Launcher -->|preferred| MCP
    Launcher -.->|fallback| PyMCP
    UI -->|HTTP| PyMCP
    MCP --> Orch
    Orch --> Eng
    Orch --> Know
    Orch --> Lean
    Eng --> CoreCrate
    Know --> CoreCrate
    Lean --> CoreCrate
```

### The 6-Crate Rust Workspace (`rust/`)

| Crate | Responsibility |
| :--- | :--- |
| [`mathmind-core`](rust/crates/mathmind-core/) | `unsafe_code = "forbid"`, 6 enums & 4-tier compatibility matrix, typed serde DTOs, recursive-descent parser, exact `BigRational` evaluator, bounded `expand`/`differentiate` budgets, `MAX_POWER_RESULT_BITS = 1_000_000`, guarded `u/u` simplification, SHA-256 fingerprints, Level-1/2 sandboxes |
| [`mathmind-engines`](rust/crates/mathmind-engines/) | All 8 mathematical reasoning modules (A–H) over shared exact polynomial, linear algebra, and graph primitives—zero production `unwrap`/`expect`/`panic!` |
| [`mathmind-orchestrator`](rust/crates/mathmind-orchestrator/) | Problem classifier, SQLite-backed UCB1 `LearningLayer`, all 11 standardized reasoning operators, cumulative `ResourceBudget` enforcement, Lean deadline + cancellation threading, central `VERIFIED` downgrade guard, and full artifact contract re-check |
| [`mathmind-knowledge`](rust/crates/mathmind-knowledge/) | Bundled SQLite (WAL mode, `foreign_keys = ON`, `uq_knowledge_dedup_version`), strict 4-tier anti-conflation, literal-aware `statement_text` binding, `import_bundle` cross-item edge-injection guard, hybrid similarity search, cycle-guarded DAG traversal, `prune_history`, `checkpoint()`, and SQL aggregate telemetry |
| [`mathmind-lean`](rust/crates/mathmind-lean/) | 4-stage Lean 4 + safe Mathlib verifier (`Data`/`Algebra`/`NumberTheory`/`Logic`), strict `ALLOWED_ATTRIBUTES` allowlist, residual raw-`#` ban, `-t 0` (`--trust=0`), kernel-level binding probe (`def _root_._mathmind_expected_...` + bare constant `#print`), bounded concurrency semaphore, UTF-8-safe output capping, and absolute workspace resolution |
| [`mathmind-mcp`](rust/crates/mathmind-mcp/) | Zero-API-key concurrent stdio JSON-RPC 2.0 server (`ping`, `get_job_status`, `cancel_job`, and `notifications/cancelled` stay responsive mid-flight), 2 MiB frame cap, MCP `2025-06-18` `outputSchema` on all 23 tools, `--compact` minimal-output mode, `-32002` resource errors, plus `serve`, `health`, `bench`, `schema`, and `verify` CLI subcommands |

---

## Reasoning Engines (Modules A–H)

| Module | Engine | Core Capabilities |
| :---: | :--- | :--- |
| **A** | **Structure Engine** | Parses 8 domains (`expression`, `equation`, `sequence`, `recurrence`, `matrix`, `graph`, `set_relation`, `combinatorics`), builds canonical AST/DAG & SHA-256 fingerprints, finds exact symmetries, and runs guarded symbolic equivalence (including `x = 0` pole checks so `x/x` vs `1` is `REFUTED`). |
| **B** | **Representation Discovery** | Builds typed `RepresentationGraph` (`EQUIVALENT`, `IMPLIES`, `APPROXIMATION`) across expansion, bounded factorization, Horner, partial fractions, symmetric elementary basis, quadratic-form diagonalization, log linearization, KKT/Hessian optimization, companion matrices, generating functions, and graph Laplacians. |
| **C** | **Invariant Discovery** | Exact rational linear nullspace, degree-2/3 polynomial Vandermonde invariants, **monotone/Lyapunov quantity detection**, modular congruences (`GF(p)` and composite), matrix invariants (rank, trace, determinant, charpoly, spectrum), graph invariants (bipartiteness, Fiedler value, Matrix-Tree count), and Lean 4 skeletons. |
| **D** | **Cross-Domain Analogy** | Extracts 1-WL color histograms, exact spectra, Cayley tables, recurrence orders, and AST signatures; pairs Markov chains with weighted digraphs and rational generating functions with recurrences; classifies `EXACT_ISOMORPHISM` down to `SUPERFICIAL_RESEMBLANCE`; validates transferred claims without false refutation on non-constant residuals. |
| **E** | **Recursive Structure** | Exact Hankel RREF & Berlekamp–Massey linear recurrence recovery (including higher-order **Tribonacci**, **Padovan**, **Perrin** and **non-homogeneous affine** recurrences like `a(n)=2a(n-1)+1`, `a(n)=a(n-1)+n`), generating functions, finite differences, fixed-point diagnostics, **weight-aware** graph decomposition, and non-circularity guards. |
| **F** | **Counterexample & Conjecture** | 4-stage attack (degenerate/boundary probes, seeded sweeps, lazy bounded exhaustive search, symbolic difference check); delta-shrinking witness minimization for scalars, graphs, and matrices; weakest-restriction repair proposals; explicit 4-way verdict (`COUNTEREXAMPLE_FOUND`, `NO_COUNTEREXAMPLE_WITHIN_BOUNDS`, `SYMBOLICALLY_VERIFIED`, `INCONCLUSIVE`). |
| **G** | **Abstraction & Refinement** | Checks explicit axioms across 17 structures (`Magma` → `Field`, `VectorSpace`, `Relation`/`Poset`/`Lattice`, graph, metric, finite topological space); tracks preserved vs. lost properties, concrete↔abstract mappings, and refinement. |
| **H** | **Mathematical Experimentation** | Seeded reproducible parameter sweeps, Monte Carlo trials, bounded exhaustive checks (propagating grid truncation honestly), relational predicates (`=`, `==`, `!=`, `<`, `<=`, `>`, `>=`), exact pattern detection, and asymptotic regressions—never auto-promoting experimental findings. |

Beyond A–H, the native engine crate also ships exact **calculus** ([`calculus.rs`](rust/crates/mathmind-engines/src/calculus.rs): pattern-table integration, rational Taylor series, constant-coefficient linear ODEs) and **number theory** ([`number_theory.rs`](rust/crates/mathmind-engines/src/number_theory.rs): deterministic Miller–Rabin, Pollard rho, GCD/CRT, Diophantine solving, Euler's totient, generating-function coefficients, sequence pattern detection).

---

## Epistemic Integrity & Security Guarantees

1. **Strict 4-Tier Separation**: `VERIFIED_KNOWLEDGE`, `CANDIDATE_KNOWLEDGE`, `EXPERIMENTAL_EVIDENCE`, and `REJECTED_OR_INVALID_RESULTS`. Promoting a claim to `VERIFIED_KNOWLEDGE` requires `VerificationStatus::Verified` **and** a passing Lean 4 artifact (`backend == "lean4"`, `exit_code == 0`, `has_sorry == false`, `forbidden_constructs == []`, standard axioms only, `statement_matched == true`). `REJECTED_OR_INVALID_RESULTS` items are never used as supporting lemma premises.
2. **Hardened Lean 4 Kernel Audit**:
   - Rejects **any** residual `#` outside comments/literals (closes adjacent-token escapes like `1#eval` / `x#eval`).
   - Strict `ALLOWED_ATTRIBUTES` allowlist blocks `@[formatter]`, `@[parenthesizer]`, `@[delab]`, `@[init]`, `@[builtin_term_elab]`, and unknown metaprogramming attributes.
   - Blocks `native_decide`, `decide +native`, `bv_decide`, `native := true`, `run_cmd`, `run_tac`, `init`, `builtin_init`, `initialize`, and `builtin_initialize`.
   - Runs with `-t 0` (`--trust=0`) and verifies a clean-context kernel binding probe (`def _root_._mathmind_expected_...` + bare constant `#print`) plus literal-aware statement normalization.
3. **Import & Sandbox Safety**:
   - `import_bundle` tracks `actually_imported_ids` and blocks untrusted bundles from injecting dependency edges between pre-existing local items.
   - All Rust crates enforce `unsafe_code = "forbid"`.
   - Python backend adds Win32 Job Object memory containment (`2048 MB`) and `python -I -S` isolation for untrusted predicates. *(The Rust Lean backend caps each Lean process with `-M <mb>` (default 2048 MiB) and, on Unix, an additional `ulimit -v` address-space backstop; Windows still has no OS-level job object—documented honestly in [SECURITY.md](SECURITY.md) §4.1.)*
4. **Knowledge Memory Hardening**: SQLite FTS5 full-text pushdown when the SQLite build provides it (graceful fallback to in-memory hybrid scoring), and HMAC-SHA256-signed export bundles verified in constant time (`import_bundle_verified`), with empty signing keys rejected. A bare `checksum_sha256` remains integrity-only.
5. **Independently Re-Audited**: [docs/reviews/wave24_reverify.md](docs/reviews/wave24_reverify.md) verified **0 CRITICAL and 0 HIGH** findings remaining across all 11 items from the [Wave 22 S+ audit](docs/reviews/wave22_s_plus_audit.md).

---

## Agent Integration (Zero API Keys)

The root [`.mcp.json`](.mcp.json) launches `scripts/launch_mcp.py --build-timeout 20 --transport stdio` with **no external API keys required**. The launcher prefers the native Rust release binary (`rust/target/release/mathmind-mcp[.exe]`), streams any bounded build output to stderr only, and falls back cleanly to Python on timeout or missing `cargo`.

| Client | What Ships | Verification Command |
| :--- | :--- | :--- |
| **Claude Code** | `.claude-plugin/plugin.json`, `.claude-plugin/skills/mathmind/SKILL.md`, `.mcp.json` | `uv run python examples/claude_code/verify_claude_code.py` |
| **OpenCode** | `.opencode/skills/mathmind/SKILL.md`, `examples/opencode/opencode.json` | `uv run python examples/opencode/verify_opencode.py` |
| **Antigravity** | `examples/antigravity/mcp_config.json` | `uv run python examples/antigravity/verify_antigravity.py` |
| **Python / Generic MCP** | `examples/generic_mcp_client/mcp_client_demo.py`, `examples/python_agent/agent_workflow.py` | `uv run python examples/generic_mcp_client/mcp_client_demo.py` |

### MCP Surface & CLI Subcommands

- **23 tools on Rust** (**18** on Python fallback):
  - **11 reasoning operators**: `analyze_structure`, `search_representations`, `discover_invariants`, `transfer_analogy`, `find_recursive_structure`, `attack_conjecture`, `abstract_problem`, `refine_abstraction`, `experiment`, `generate_intermediate_lemmas`, `rank_reasoning_paths`
  - **9 service tools**: `orchestrate_reasoning`, `verify_lean`, `knowledge_query` *(Rust)*, `knowledge_search`, `knowledge_dependencies`, `knowledge_store`, `get_job_status`, `cancel_job`, `system_health` *(Rust)*
  - **3 machine-oriented composites** *(Rust)*: `batch_investigate`, `verify_and_store`, `batch_verify_lean`
- **Output verbosity**: every tool accepts `verbosity: "minimal"`; `--compact` makes it the server default.
- **4 guided prompts**: `investigate_problem`, `discover_and_verify_invariant`, `refute_or_repair_conjecture`, `formalize_and_verify_lean4`
- **2 read-only resources**: `mathmind://operators/catalog`, `mathmind://knowledge/tiers`
- **Native CLI** (`mathmind-mcp`): `serve` (default stdio; `--compact` for minimal tool output), `health`, `bench`, `schema` (compact JSON catalog with `outputSchema`), and `verify` (direct Lean 4 audit returning exit `0` only when verified).

See [MCP_INTEGRATION.md](MCP_INTEGRATION.md) for per-client configuration (including Cursor).

---

## Quick Start

From the repository root:

```powershell
# 1. Install Python dependencies (uv-managed)
uv sync --dev

# 2. Build the native Rust MCP release binary
Push-Location rust; cargo build --release -p mathmind-mcp; Pop-Location

# 3. Smoke-test the native binary (health, schema, and micro-benchmarks)
.\rust\target\release\mathmind-mcp.exe health
.\rust\target\release\mathmind-mcp.exe bench

# 4. (Optional) Build the standalone Lean 4 + Mathlib workspace
Push-Location lean_workspace; lake build; Pop-Location

# 5. (Optional) Start the FastAPI REST API (http://127.0.0.1:8000)
powershell -ExecutionPolicy Bypass -File scripts/dev_backend.ps1

# 6. (Optional) Start the 10-view React workbench (http://127.0.0.1:5173)
Push-Location frontend; npm ci; Pop-Location
powershell -ExecutionPolicy Bypass -File scripts/dev_frontend.ps1
```

### Verification Commands

```powershell
# Full Rust checks (format, clippy, workspace tests incl. real-Lean adversarial suite)
Push-Location rust
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --test-threads=2
Pop-Location

# Python lint & tests
uv run ruff check .
uv run pytest tests/ -q --tb=short

# Frontend typecheck, Vitest & production build
Push-Location frontend; npm run typecheck; npm test -- --run; npm run build; Pop-Location

# 5 live end-to-end demonstrations & Rust-vs-Python benchmark suite
uv run python demos/run_all_demos.py
uv run python benchmarks/run_rust_comparison.py

# Clean-room verification against an isolated temp DB
powershell -ExecutionPolicy Bypass -File scripts/clean_room_verify.ps1
```

---

## Documentation

| Document | Purpose |
| :--- | :--- |
| [ARCHITECTURE.md](ARCHITECTURE.md) | System layers, data flow, Rust workspace, DB schema, and frontend views |
| [INSTALLATION.md](INSTALLATION.md) | Prerequisites, environment variables, Rust/Python/Lean 4/Node setup |
| [DEVELOPMENT.md](DEVELOPMENT.md) | Coding conventions, linting, testing, migrations, and dev scripts |
| [MATHEMATICAL_METHODS.md](MATHEMATICAL_METHODS.md) | Algorithmic details of Modules A–H, Lemma Generator, Path Ranker, UCB1, and Lean 4 audit |
| [API_REFERENCE.md](API_REFERENCE.md) | FastAPI REST endpoints, frozen DTO contracts, and error codes |
| [MCP_INTEGRATION.md](MCP_INTEGRATION.md) | MCP transports, 23/18 tool surfaces, `outputSchema`, `--compact` verbosity, `schema`/`verify` CLI, and client configs |
| [SECURITY.md](SECURITY.md) | Sandboxes, Lean 4 audit hardening, Win32 Job Objects, and honest containment notes |
| [BENCHMARKS.md](BENCHMARKS.md) & [RUST_BENCHMARK_REPORT.md](benchmarks/RUST_BENCHMARK_REPORT.md) | Methodology, ablations, measured Rust-vs-Python stdio performance, and the hard-math MCP evaluation |
| [benchmarks/results/hard_math_eval_results.json](benchmarks/results/hard_math_eval_results.json) | Measured `hard_math_eval` results (Configs A/B/C, wire accounting, binary and dataset digests) |
| [docs/WORKED_TRANSCRIPT.md](docs/WORKED_TRANSCRIPT.md) | Captured stdio JSON-RPC session: invariant discovery, a counterexample, and kernel-verified Lean 4 |
| [CHANGELOG.md](CHANGELOG.md) | Release history and the 0.2.0 wave summary |
| [LIMITATIONS.md](LIMITATIONS.md) | Honest host, toolchain, and architectural limitations |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Contribution workflow and anti-conflation rules |
| [docs/reviews/wave24_reverify.md](docs/reviews/wave24_reverify.md) | Latest independent adversarial re-audit (0 Critical, 0 High remaining) |
| [docs/REFERENCES.md](docs/REFERENCES.md) | Verified mathematical and CS bibliography |
| [docs/ISSUE_LEDGER.md](docs/ISSUE_LEDGER.md) & [docs/DEVELOPMENT_LOG.md](docs/DEVELOPMENT_LOG.md) | Defect ledger and chronological engineering log |

---

## License

Released under the [MIT License](LICENSE).
