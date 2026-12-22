# Changelog

All notable changes to MathMind are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this
project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> **Version note.** `0.2.0` is declared by `pyproject.toml`, the Rust workspace
> (`rust/Cargo.toml`), and `frontend/package.json` (Evolution Wave 5 aligned the
> previously drifted manifests). No annotated git tag exists in this checkout, so
> version headings record shipped version strings, not tag dates. The `0.1.0`
> heading below remains the historical record of the first shipped version.

## [Unreleased] - 0.2.0

### Evolution waves 1–5 (2026-12-21/22)

- Exact monomial-coefficient polynomial invariants (Rust + Python parity) with
  derivation metadata, replacing the trajectory-sampled ansatz for polynomial
  transitions.
- Universe-suffix axiom parsing fix (`Classical.choice.{u}`/`sorryAx.{u}`) in
  both Lean verifiers, and proof-attempt verification (bounded
  `omega`/`simp`/`decide` completions of bare skeletons, kernel-gated) in the
  Rust and Python orchestrators.
- Uniform `max_depth` representation search for equation domains.
- `detect_contradictions()` in both knowledge stores: hard/soft canonical-form
  conflicts, exact dedup-key collisions, and stale-dependent invalidation.
- Orchestration checkpoint/resume (fingerprint-bound, MCP-accessible) and
  opt-in seeded Thompson sampling (Rust + Python).
- Rust/Python differential test harness over MCP stdio.
- Negative-controls evaluation dataset with multi-seed Config C statistics and
  false-verification accounting; domain-aware counterexample shrinking fix
  (invalid naturals witness).

### Added

- `benchmarks/datasets/hard_math_eval.json`: curated 16-problem hard-mathematics set spanning
  invariants, linear recurrences, counterexamples, a bounded-support inequality, cross-domain
  analogies, algebraic abstraction, number theory, and Lean 4 kernel verification. Every task
  carries an exact ground-truth status/witness and an honesty label (`exact_operator_witness`,
  `bounded_support_not_proof`, `kernel_verified`, `adversarial_negative_control`).
- `benchmarks/eval_harness.py`: reproducible harness comparing Config A (no-tool stub),
  Config B (retrieval-only), and Config C (live Rust MCP tools over stdio). It reports exact
  solve/refute/verify accuracy, exact wire bytes plus a labelled token estimate
  (`ceil(bytes / 4)`), and Lean 4 kernel verification counts. Configs A and B are explicitly
  tool-access baselines: a full LLM-in-the-loop comparison needs an external LLM driver, and
  the harness never fabricates an LLM score.
- `benchmarks/results/hard_math_eval_results.json`: measured results of the harness against
  `rust/target/release/mathmind-mcp.exe` on this host, including binary/dataset SHA-256
  digests, git revision, Lean toolchain, per-task checks, and per-config wire accounting.
- `docs/WORKED_TRANSCRIPT.md`: real captured stdio JSON-RPC transcript against the release
  binary showing (a) invariant discovery for the 90-degree rotation, (b) the Euler-polynomial
  counterexample at `n = 40`, and (c) kernel verification of a Lean 4 theorem (`verified: true`).
- `batch_verify_lean` composite on the Rust MCP server: several Lean 4 audits in one bounded
  call with one 4-stage artifact per item, bringing the native surface to **23 tools**.
- `verbosity: "minimal"` on tool calls and `--compact` on `serve`: trimmed JSON for
  context-tight agent loops while the full payload stays available per call.
- One-line installers (`scripts/install.ps1`, `scripts/install.sh`) backed by
  `.github/workflows/release.yml`, which builds Windows x64, Linux x64, macOS arm64 and
  macOS x64 assets with SHA-256 checksums.
- Exact calculus (`mathmind-engines/src/calculus.rs`: pattern-table integration, rational
  Taylor series, constant-coefficient linear ODEs) and number theory
  (`number_theory.rs`: deterministic Miller-Rabin, Pollard rho, CRT, Diophantine solving,
  totient, generating-function coefficients, sequence pattern detection).
- Markov-chain and generating-function correspondences in cross-domain analogy.
- SQLite FTS5 full-text pushdown for knowledge search (with graceful in-memory fallback) and
  HMAC-SHA256-signed knowledge bundles verified in constant time.
- MCP `outputSchema` for all 23 Rust tools, `-32002` resource-not-found errors, and the
  `schema`/`verify` CLI subcommands (`feat(rust,mcp)` commit `745d193`).
- Native Rust-vs-Python stdio benchmark suite and measured report
  (`benchmarks/run_rust_comparison.py`, `benchmarks/RUST_BENCHMARK_REPORT.md`,
  `benchmarks/results/rust_vs_python_benchmark.json`, commit `e161f4d`).

### Changed

- README overhauled with architecture diagram, badges, the measured Rust-vs-Python performance
  table, and copy-paste AI setup instructions.
- MCP, security, and benchmark documentation synced with the shipped 23-tool Rust surface
  (`batch_verify_lean`), `verbosity: "minimal"` / `--compact`, and `--no-build` in the
  shipped MCP launch configs.
- CI Lean verification now installs elan's default toolchain from `lean-toolchain` and runs the
  real-Lean Rust tests with the Mathlib cache (commits `cb7010b`, `4f755eb`).

### Security

- `W22-L-03` mitigated: the native Lean backend now passes Lean `-M <mb>` (default 2048 MiB)
  and, on Unix, applies an additional `ulimit -v` address-space backstop (see
  `SECURITY.md` §4.1).
- Knowledge bundles can be signed with HMAC-SHA256 and verified in constant time on import;
  FTS5 text pushdown quotes every user term before `MATCH`.

Security hardening across Waves 16-24, culminating in the Wave 22 S+ audit
(`docs/reviews/wave22_s_plus_audit.md`) and the independent Wave 24 re-audit
(`docs/reviews/wave24_reverify.md`). Individual Wave 16-21 review documents are not present in
this checkout (the Wave 22 audit notes the same gap), so only outcomes evidenced by the tree,
`SECURITY.md`, and git history are listed. Wave 24 re-checked all 11 CRITICAL/HIGH items and
found **0 CRITICAL and 0 HIGH remaining**:

- Lean Stage-1 deny-list bypass (`1#eval`, `x#eval`, ...) closed; all 10 escape payloads rejected.
- Lean verification works when `MATHMIND_LEAN_WORKSPACE` is unset (relative workspace fallback).
- Power-bomb evaluation bounded; `x/x` vs `1` correctly reports the `x = 0` domain counterexample.
- Per-candidate Lean deadlines, cumulative iteration/output-byte budgets, and cancellation
  threaded through the orchestrator.
- Rejected-tier knowledge filtered out of queries and premise construction.
- Knowledge import can no longer inject cross-item dependency edges.
- CI installs Rust and runs the real-Lean `mathmind-lean` tests with the `.lake` cache.

Earlier waves hardened the expression sandbox (AST node/depth/exponent caps), the Level-2
predicate subprocess allowlist, Win32 Job Object containment in the Python backend, Lean import
and attribute allowlists, MCP host/origin validation and payload caps, and the knowledge tier
matrix (anti-conflation). The Python suite was green at **173 passed** in Wave 21
(389.81 s, `uv run ruff check .` clean) and independently re-ran **173 passed** in 404.62 s
during the Wave 22 audit.

### Known limitations

- `W22-L-03` is mitigated but not closed: Lean runs with `-M <mb>` (default 2048 MiB) and, on
  Unix, an additional `ulimit -v`, yet Windows still has no OS-level job object and the Rust
  orchestrator treats `max_memory_mb` as advisory (`SECURITY.md` §4.1). Run it under an
  external memory limit for untrusted Lean source, or use the Python backend's 2048 MB Job
  Object.
- Wave 24 classified two remediated items as PASS with residuals (advisory CPU/memory budget
  fields and the launcher's bounded cold-start build); MEDIUM/LOW findings remain tracked in
  the reviews. No CRITICAL/HIGH finding remains open.

## [0.1.0] - 2026-12-20

### Added

- **Python reference stack** (`backend/mathmind/`): FastAPI REST API, MCP server, and a
  protocol-decoupled service registry.
- **Eleven standardised reasoning operators**: Modules A-H (`analyze_structure`,
  `search_representations`, `discover_invariants`, `transfer_analogy`,
  `find_recursive_structure`, `attack_conjecture`, `abstract_problem`, `refine_abstraction`,
  `experiment`), the deterministic lemma generator, and the reasoning-path ranker.
- **Adaptive orchestrator** with a deterministic 7-class problem classifier and an
  interpretable UCB1 + domain-fit + cost scorer backed only by real execution telemetry.
- **Persistent knowledge memory**: SQLite repository with strict epistemic tiers
  (`VERIFIED_KNOWLEDGE`, `CANDIDATE_KNOWLEDGE`, `EXPERIMENTAL_EVIDENCE`,
  `REJECTED_OR_INVALID_RESULTS`), anti-conflation enforcement, deduplication/versioning,
  hybrid structural search, and dependency-DAG traversal.
- **Four-stage Lean 4 + Mathlib verifier**: comment-aware lexical scan, kernel compilation,
  unconditional `#print axioms` audit, and elaborated-signature matching (plus a kernel-level
  binding probe in the Rust backend).
- **Native Rust rewrite** of the engine stack in a 6-crate workspace
  (`mathmind-core`, `mathmind-engines`, `mathmind-knowledge`, `mathmind-lean`,
  `mathmind-orchestrator`, `mathmind-mcp`), with `unsafe_code = "forbid"`.
- **Rust MCP server** (`mathmind-mcp`): zero-API-key concurrent stdio JSON-RPC 2.0 server with
  22 tools, 4 guided prompts, 2 resources, a 2 MiB frame cap, bounded background jobs with
  cooperative cancellation, and the `serve`/`health`/`bench`/`schema`/`verify` CLI.
- **Measured Rust-vs-Python performance** on this host: 75.76x faster `initialize` and 22.90x
  aggregate median operator latency, with every number reproduced by
  `benchmarks/run_rust_comparison.py` (single host, single run; see the caveats in the report).
- **Plugin packaging**: Claude Code plugin and OpenCode skill launch the native MCP server with
  no external API key.
- **Benchmarks**: non-leaking prior-knowledge seed, `public_core` and deterministic
  `synthetic_heldout` splits, Configs A/B/C, six ablations, and a structured failure taxonomy.
- **Frontend workbench**: React 19 + TypeScript + Vite with 10 views, inline SVG charts, and
  Vitest coverage.
- **Five live end-to-end demos**, PowerShell development scripts, GitHub Actions CI, and the
  architecture, API, installation, methods, limitations, and security documentation set.

### Security

- The Python backend confines untrusted input with a two-level sandbox: AST/SymPy structural
  guards for symbolic input, and an isolated `python -I -S` subprocess with a capability
  allowlist and Win32 Job Object limits for predicates. The native Rust engine executes
  operators in-process; its boundary is the MCP transport plus the documented input caps and
  `unsafe_code = "forbid"`.
- Lean source is treated as untrusted code. Verification requires an empty forbidden-construct
  scan, a resolved axiom list within `{propext, Classical.choice, Quot.sound}`, and a matched
  elaborated statement; `VERIFIED_KNOWLEDGE` additionally requires a bound verification artifact.

[Unreleased]: https://github.com/rajveersinh-is-dev/MathMind/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/rajveersinh-is-dev/MathMind/releases/tag/v0.1.0
