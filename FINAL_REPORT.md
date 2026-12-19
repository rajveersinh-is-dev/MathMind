# MathMind Final Report

**Project:** MathMind — a deterministic, algorithmic Mathematical Reasoning Augmentation Engine for LLMs and AI research agents.
**Repository root:** `C:\Users\davea\OneDrive\Desktop\MathMind`
**Report date:** 2026-12-20 (Wave 15 sync)
**Primary benchmark evidence:** `benchmarks/results/latest_report.json` (`report_id` `rep_5c8d01e28044`, created `2026-12-19T14:08:52.685087+00:00`, seed `20261215`).
**Release status: the two-cycle release gate is MET** for the project's own gate definition (Cycle 4 + Cycle 5). Cycle 6 (2026-12-20) re-reviewed the Wave 13 tree: the technical review returned **PASS on the Critical/High gate (0 Critical, 0 Technical High)** (`docs/reviews/cycle6_tech_review.md`), while the release audit confirmed 0 Critical but raised 2 new High release items (`C6-R-H-01` uncommitted/unpublished artifacts, `C6-R-H-02` non-deterministic cancellation regression), 2 Medium (`C6-R-M-01`, `C6-R-M-02`) and 3 Low (`docs/reviews/cycle6_release_review.md`); Wave 15 resolved the two Mediums and the `C6T-01` documentation item. Current full-suite evidence is **165 tests**: `165 passed` in the Cycle-6 technical review (382.58 s) and release audit (387.44 s), and `1 failed, 164 passed` in the Cycle-6 independent test run (376.42 s, the timing-sensitive `test_c2t04_...` regression tracked as `C6-R-H-02`); Ruff clean, frontend typecheck/15 Vitest/build pass. Git provenance (`H-05`) is established by the atomic milestone commits M1–M9 published to GitHub at `https://github.com/rajveersinh-is-dev/MathMind`. No release tag exists; this report is not a release approval.

### Status vocabulary used throughout this report

| Label | Meaning |
| :--- | :--- |
| **Implemented** | The capability exists in code and is exercised by tests, demos or benchmarks. |
| **Experimentally demonstrated** | Measured in a benchmark or demo run; the number is reported, not generalised. |
| **Formally verified** | A specific Lean 4 declaration was accepted by the Lean kernel through the 4-stage audit. It never means the whole system is verified. |
| **Unsupported / limited** | A documented gap, residual risk, or open finding. |

---

## 1. Executive Summary

MathMind is a local-first research service that augments an LLM or agent with deterministic mathematical computation rather than generating mathematics itself. It combines eight symbolic/graph/matrix/numerical engines (Modules A–H), eleven typed reasoning operators, an adaptive UCB1 orchestrator backed by SQLite execution telemetry, a four-tier persistent knowledge memory, a four-stage Lean 4 verification backend, an MCP 2.3.0 server, a FastAPI REST API, and a 10-view React/TypeScript workbench.

What is actually established by the artefacts in this repository:

- **Implemented:** all eight engines, all eleven operators, the orchestrator/learning layer, the tiered knowledge repository, the Lean 4 verifier, both interfaces, the frontend, five demos, and the benchmark runner (see §3).
- **Agent integration:** Claude Code plugin (`.claude-plugin/`, `.mcp.json`) and OpenCode skill (`.opencode/skills/mathmind/`) plus four guided MCP prompts (`investigate_problem`, `discover_and_verify_invariant`, `refute_or_repair_conjecture`, `formalize_and_verify_lean4`); no external API key is needed.
- **Experimentally demonstrated:** on a 40-task, two-split benchmark (seed `20261215`), Configuration C solved 40/40 tasks (accuracy 1.0), versus 15/40 (0.375) for retrieval-augmented Configuration B and 3/40 (0.075) for baseline Configuration A. C recorded 6 Lean-verified tasks (verified rate 0.15) and a false-promotion rate of 0.0 (`benchmarks/results/latest_report.json`).
- **Formally verified:** exactly the six Lean benchmark tasks listed in §6/§8 were kernel-checked by Lean 4.37.1, using only `propext`, `Classical.choice` and `Quot.sound`. No broader formal guarantee is claimed.
- **Unsupported / limited:** Mathlib is installed but only `Mathlib.Data`/`Algebra`/`NumberTheory`/`Logic` modules are accepted as direct imports (`Mathlib.Tactic`/`Meta` remain blocked; the import list is a lexical filter, not a tactic closure); the sandboxes are defence-in-depth, not OS boundaries; authentication is optional (loopback is unauthenticated by design); and the benchmark is saturated, single-seed, and does not evaluate an LLM-backed agent.
- **Test state:** the suite collects and passes **165 tests** on the Wave 13 tree: `165 passed` in the Cycle 6 technical review (`docs/reviews/cycle6_tech_review.md`, 382.58 s) and in the Cycle 6 release audit (`cycle6_release_review.md`, 387.44 s). The Cycle 6 independent test run recorded `1 failed, 164 passed` (376.42 s, `cycle6_test_run.md`) solely from the timing-sensitive cancellation regression `test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks` (open as `C6-R-H-02`). Ruff is clean, and the frontend typecheck, 15 Vitest tests and production build pass. The `152 passed` Cycle 5 run is superseded history.
- **Review state:** Cycle 2 found 3 Critical and 2 High findings in the technical review (`C2T-01`–`C2T-05`); all five were repaired in Wave 6 (see §13 and §14). Cycle 3 found 2 Critical Lean-audit findings (`C3T-01`, `C3T-02`) plus `C3T-07`; all three were repaired in Wave 10. Cycle 4 and Cycle 5 both passed with 0 Critical and 0 new High, completing the two consecutive clean cycles required by the release gate. Wave 13 repaired the Cycle-5 Medium/Low register and selected carried items; remaining Medium/Low findings are registered in `docs/ISSUE_LEDGER.md`. Cycle 6 (2026-12-20) re-reviewed the Wave 13 tree: the technical review returned **PASS on the Critical/High gate** (0 Critical, 0 High) after re-running the named probe groups, and raised 9 new Low (`C6T-01`–`C6T-09`); the release audit raised 2 new High (`C6-R-H-01`, `C6-R-H-02`), 2 Medium (`C6-R-M-01`, `C6-R-M-02`) and 3 Low. Wave 15 resolved `C6-R-M-01` (plugin skill discovery), `C6-R-M-02` (stale full-suite count) and `C6T-01` (Mathlib import-filter documentation).

The honest summary: MathMind is a substantial, working engineering system with a credible anti-conflation architecture and a real Lean-backed verification path. Its benchmark numbers are strong but small-scale and saturated at the top; the project has now met its own two-cycle release gate (Cycle 4 + Cycle 5), and the repository is published on GitHub.

---

## 2. Final Architecture

Documented in `ARCHITECTURE.md`; the layered design is:

```text
Clients & Workbench (React 19 UI, OpenCode, Antigravity, Python)
        | HTTP/JSON :8000                       | MCP 2.3.0 (stdio/HTTP/SSE)
        v                                       v
Interface layer: FastAPI REST (backend/mathmind/api/) | MCPServer (backend/mathmind/mcp/)
        v
Orchestration & job layer:
  AdaptiveOrchestrator (engine.py, classifier.py, learning.py)
  11 operators (registry.py, lemma_generator.py, path_ranker.py)
  JobManager (job_manager.py) + protocol registries
        |                    |                         |
        v                    v                         v
Worker subprocess     Persistent store          Lean 4 verifier
(worker_runner.py,    (SQLite WAL + FK,           (lean_backend.py,
 Win32 Job Object,     KnowledgeRepository,      4-stage audit +
 L1/L2 sandbox)        similarity, DAG)           lean_workspace)
        v
Engines A–H: structure | representation | invariant | analogy |
             recursion | counterexample | abstraction | experiment
```

Key architectural facts, as implemented:

- **Execution isolation.** Operators run by default in a worker subprocess (`execution_mode="subprocess"`), spawned as `python -m mathmind.core.worker_runner <in.pkl> <out.pkl>`. On Windows, a pure-ctypes `Win32JobObject` applies `ProcessMemoryLimit` and `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`; a 50 ms poll loop enforces wall time and cooperative cancellation via `TerminateJobObject` (`ARCHITECTURE.md` §4).
- **Persistence.** SQLite in WAL mode with foreign keys and `busy_timeout=5000`, migrated by numbered SQL (`backend/mathmind/knowledge/migrations/001_initial.sql`). Tables: `schema_migrations`, `verification_artifacts`, `knowledge_items`, `knowledge_dependencies`, `experiments`, `operator_executions`, `jobs`.
- **Epistemic tiers.** `VERIFIED_KNOWLEDGE` requires `VerificationStatus.VERIFIED` **and** a non-null artifact ID referencing a passing 4-stage Lean artifact; `CANDIDATE_KNOWLEDGE`, `EXPERIMENTAL_EVIDENCE`, and `REJECTED_OR_INVALID_RESULTS` cover the remaining statuses. Violations raise `TierPromotionError` (HTTP 422) (`backend/mathmind/core/enums.py`, `knowledge/repository.py`).
- **Decoupling.** `backend/mathmind/core/registries.py` defines `DemoRegistryProtocol` and `BenchmarkServiceProtocol`; benchmark/demo routes return HTTP 503 when the optional services are absent.
- **Interfaces.** FastAPI on `127.0.0.1:8000`; MCP server on stdio by default, or streamable-http/sse on `127.0.0.1:8001`; frontend on `127.0.0.1:5173`.

---

## 3. Implemented Capabilities

All rows are **Implemented**; the last column records how far the capability has been demonstrated.

| Capability | Location | Evidence level |
| :--- | :--- | :--- |
| Module A — multi-domain parser, AST/dependency DAG, SHA-256 fingerprint, symmetry generators, equivalence checks | `backend/mathmind/engines/structure.py` | Implemented; exercised in tests and Config C |
| Module B — representation graph (`EQUIVALENT`, `IMPLIES`, `APPROXIMATION`) across algebraic forms, variable changes, KKT/Hessian, companion matrices, generating functions, graph Laplacians | `backend/mathmind/engines/representation.py` | Implemented; Config C |
| Module C — linear/polynomial/modular invariants, matrix spectral invariants, graph invariants, counterexample probes, Lean skeletons | `backend/mathmind/engines/invariant.py` | Implemented; Config C; the only ablation with a large measured accuracy drop (−0.2) |
| Module D — structural signatures (1-WL, spectra, axioms, recurrence roots), alignment classification, claim transfer | `backend/mathmind/engines/analogy.py` | Implemented; Config C |
| Module E — Hankel RREF, Berlekamp–Massey, finite differences, generating functions, `rsolve`, fixed points, matrix self-similarity | `backend/mathmind/engines/recursion.py` | Implemented; Config C |
| Module F — 4-stage conjecture attack, witness minimisation, domain-restriction suggestions | `backend/mathmind/engines/counterexample.py` | Implemented; Config C |
| Module G — explicit axiom checking (`Magma`…`Field`, `Poset`, `Lattice`, `Relation`, graphs, metric/topological spaces), back-transfer, refinement | `backend/mathmind/engines/abstraction.py` | Implemented; Config C |
| Module H — seeded (PCG64) symbolic sweeps, numerical evaluations, Monte Carlo, exhaustive checks, asymptotic regressions | `backend/mathmind/engines/experiment.py` | Implemented; Level-2 sandbox for predicates |
| 11 operators | `backend/mathmind/operators/registry.py`, `lemma_generator.py`, `path_ranker.py` | Implemented; the benchmark records `operators_used` per task |
| Adaptive orchestrator + UCB1 learning from SQLite telemetry | `backend/mathmind/orchestrator/{engine,classifier,learning}.py` | Implemented; Config C |
| Async job manager (SQLite state machine, cancellation, orphan reconciliation) | `backend/mathmind/operators/job_manager.py` | Implemented; tested |
| Tiered knowledge repository with hybrid retrieval, DAG traversal, checksummed export/Lean-reverified import | `backend/mathmind/knowledge/` | Implemented; anti-conflation regression tests |
| 4-stage Lean 4 verifier | `backend/mathmind/verification/lean_backend.py`, `lean_workspace/` | Implemented; bounded concurrency + cancellation; **formally verified** six benchmark theorems |
| FastAPI REST API (8 routers) | `backend/mathmind/api/` | Implemented; API tests and clean-room script |
| MCP 2.3.0 server: 18 tools, 4 guided prompts, 2 resources, 3 transports | `backend/mathmind/mcp/server.py` | Implemented; MCP tests and examples; Claude Code plugin and OpenCode skill |
| React 19 + TypeScript + Vite frontend, 10 views | `frontend/` | Implemented; typecheck, Vitest and build are part of the documented workflow |
| Five live demos | `demos/demo_01`–`demo_05`, `demos/run_all_demos.py` | Implemented; executed by the clean-room script |
| Benchmark runner (Configs A/B/C + 6 ablations) | `benchmarks/runner.py`, `benchmarks/agents.py`, `benchmarks/datasets/` | Implemented; 360 recorded task evaluations |

Environment note: the benchmark's `environment` block reports `sandboxed: false` for the benchmark process itself (`benchmarks/results/latest_report.json`).

---

## 4. Mathematical Algorithms Used

Compiled from `README.md`, `ARCHITECTURE.md`, `MATHEMATICAL_METHODS.md`, and `docs/REFERENCES.md`:

| Area | Algorithms / methods | Module |
| :--- | :--- | :--- |
| Symbolic algebra | SymPy parsing, simplification, expansion, `rsolve`, matrix RREF, symmetric-polynomial `symmetrize` | A, B, E |
| Linear algebra | Exact rational RREF, nullspace computation, characteristic polynomial, eigenvalues, Vandermonde systems, Hessian classification | B, C, E |
| Invariant generation | Linear invariants `c^T (x_{t+1} − x_t) = 0`, degree-2/3 polynomial nullspace, modular congruence search (modulus 2–10007, max degree 1–4) | C |
| Recurrence theory | Hankel-matrix rank detection, Berlekamp–Massey minimal recurrence, finite-difference tables, rational generating functions, closed forms | E |
| Graph theory | NetworkX representation graphs, Laplacians, complements, degree parity, components, bipartiteness, 1-WL colour refinement | B, C, D |
| Analogy | Structural signatures (1-WL hash, spectra, algebraic axioms, recurrence order/roots) with alignment classes from `EXACT_ISOMORPHISM` to `SUPERFICIAL_RESEMBLANCE` | D |
| Conjecture testing | Boundary/degenerate cases, seeded sweeps, bounded exhaustive search, symbolic difference solving, witness minimisation | F |
| Abstraction | Explicit axiom checking over algebraic/order/metric/topological structures, property preservation/loss, back-transfer | G |
| Experiments | Seeded `PCG64` sweeps, Monte Carlo, bounded exhaustive checks, asymptotic regression over $O(1)$…$O(2^n)$ with $R^2$ | H |
| Decision/learning | UCB1 bandit scoring (Auer–Cesa-Bianchi–Fischer) over real execution telemetry, domain-fit and cost factors | Orchestrator |
| Formal checking | Lean 4 kernel elaboration, `#print axioms`, `#check` signature comparison, provenance probe | Verification |

The project does not implement a new theorem prover or a new computer-algebra kernel; it composes established algorithms and libraries under an epistemic-integrity layer.

---

## 5. Original Algorithmic Contributions

**Honest position: none is claimed as a novel mathematical algorithm, and nothing here has been peer-reviewed or published.**

What is genuinely project-specific design (documented in the repository, originality relative to external literature *not* established):

1. **Anti-conflation knowledge architecture** — a strict tier/status matrix in which `VERIFIED_KNOWLEDGE` is impossible without a kernel artifact bound to the exact claim, and bundle import never trusts supplied artifacts but re-verifies locally and downgrades on failure (`knowledge/repository.py`, `SECURITY.md` §5).
2. **Hybrid structural retrieval** — SHA-256 structural fingerprint + feature cosine similarity + AST token Jaccard (`knowledge/similarity.py`).
3. **Telemetry-grounded UCB1 orchestration** — operator selection driven exclusively by persisted `operator_executions` rows with itemized `ScoreFactor` rationales, plus a deterministic path ranker combining domain compatibility, telemetry, producer–consumer synergy, and cost (`orchestrator/learning.py`, `operators/path_ranker.py`).
4. **Sentinel-separated Lean audit** with a Lean-authoritative provenance probe and exact fully-qualified axiom matching (`verification/lean_backend.py`).
5. **Non-leaking benchmark seeding** by runtime enforcement of zero structural-fingerprint overlap between the prior-knowledge seed and evaluation splits (`benchmarks/runner.py`).

These are engineering contributions to trustworthy agent tooling. Whether they are novel in a research sense would require a literature review and external review that have not been done.

---

## 6. Formal Verification Capabilities

**Implemented.** `backend/mathmind/verification/lean_backend.py` runs a 4-stage pipeline against `lean_workspace/` (a standalone Lean 4 Lake package, `MathMindLean`, on toolchain `leanprover/lean4:v4.38.0-rc2`, using core/`Init`/`Std` plus the safe Mathlib modules):

1. **Lexical pre-check** — comment/string/char/guillemet-aware masking, then rejection of `sorry`, `admit`, `axiom`, `constant`, `opaque`, `unsafe`, `partial`, `native_decide`, metaprogramming (`macro`, `elab`, `notation`, `infix`, `initialize`, `run_cmd`, `run_tac`, …), execution commands (`#eval`, `#reduce`, `#compile`, …), forbidden dotted identifiers, and imports outside `Init`/`Std`/`MathMindLean` plus the pure Mathlib roots `Mathlib.Data`/`Algebra`/`NumberTheory`/`Logic` (accepted only while Mathlib is available; `Mathlib.Tactic`/`Meta` and all other Mathlib roots are rejected).
2. **Kernel compilation** of the submitted source.
3. **Axiom audit** via `#print axioms`, enclosed between per-run begin/end sentinels and parsed only from that segment with exact fully-qualified name matching.
4. **Elaborated signature check** via `#check @<theorem_name>` against `expected_statement`, both printed with `pp.explicit`, `pp.proofs` and `pp.universes` enabled.

`verified` requires exit code 0, no `sorry`, no forbidden constructs, a resolved axiom list with zero axioms outside `{propext, Classical.choice, Quot.sound}`, and a matched signature. Provenance is enforced by a declared-name pre-check plus a `#check_failure @_root_.<name>` probe.

**Formally verified in this project's evidence:** the six Lean benchmark theorems `mm_pub_lean_01`–`03` and `mm_syn_lean_01`–`03` were accepted by the kernel in the benchmark report, with axioms exactly `['propext']` (one task) or `['propext', 'Classical.choice', 'Quot.sound']` (five tasks). No `sorry`, custom axiom, or forbidden construct was accepted.

**Limits (documented, not hidden):**
- Mathlib is installed, but `Mathlib.Tactic`/`Meta` are rejected as direct imports (a lexical filter, not a tactic closure): statements needing `ring`, `linarith`, real analysis tactics, etc. still cannot be elaborated (`LIMITATIONS.md` §1).
- Statement matching is still normalised pretty-printed text, not elaborated `Expr` equality, but it is hardened: `notation`, `notation3`, `infix`, `infixl`, `infixr`, `prefix`, `postfix`, `scoped` and pretty-printer/elaborator attributes are rejected in Stage 1 (`C2T-02`, Wave 6); `expected_statement` is elaborated in a clean context with `pp.notation false` and its core-syntax print must equal the theorem's core-syntax print. Since Wave 10 (`C3T-01`) both prints also enable `pp.explicit`, `pp.proofs` and `pp.universes`, so hidden implicit arguments no longer print identically. A notation-enabled comparison remains only as a fallback for statements that reference source-declared names (`LEAN-5` residual).
- The lexical filter is a deny-list, not a formal non-executability guarantee.
- Request-scoped cancellation is now threaded into the synchronous REST and MCP verify paths (`C3T-03`, Wave 13); the semaphore and cancellation-aware backend remain in place.
- Automated synthesis is limited: Module C and Operator 10 export Lean-ready skeletons; non-trivial proofs need tactic completion.

---

## 7. Benchmark Methodology

From `BENCHMARKS.md` and the benchmark report:

- **Datasets** (`benchmarks/datasets/`):
  - `prior_knowledge_seed.json` — 16 background items (13 `CANDIDATE_KNOWLEDGE`, 3 `VERIFIED_KNOWLEDGE`), seeded into an isolated SQLite DB for Configs B and C.
  - `public_core.json` — 20 curated tasks.
  - `synthetic_heldout.json` — 20 deterministically generated tasks (`seed=20261215`, `benchmarks/datasets/generator.py`).
- **Leak control:** zero `structural_fingerprint` overlap between the seed set and both evaluation splits, checked at runtime by the runner.
- **Composition** per 20-task split: 4 `algebraic_identity`, 4 `invariant`, 4 `false_conjecture`, 3 `recurrence`, 3 `lean_theorem`, 1 `cross_domain_analogy`, 1 `abstraction_refinement`; expected statuses 12 `CANDIDATE`, 5 `REFUTED`, 3 `VERIFIED`.
- **Scale:** 40 tasks per configuration × 9 runs (A, B, C + 6 ablations) = **360 recorded task evaluations**.
- **Configurations:** (A) naive syntactic/numeric spot-check baseline, no knowledge DB, no modules, no Lean; (B) A + seeded SQLite knowledge DB with hybrid retrieval; (C) full MathMind stack including orchestrator, Modules A–H, the Lean audit, and `in_process` execution (the benchmark runs in-process; it does not exercise the shipped subprocess sandbox, `C2-M-04`).
- **Ablations:** `C_no_module_b`, `C_no_module_c`, `C_no_module_d`, `C_no_module_f`, `C_no_module_g`, `C_no_lean`.
- **Command:**
  ```powershell
  uv run python -m benchmarks.runner --datasets public_core synthetic_heldout --configs A B C --include-ablations --seed 20261215 --output benchmarks/results/latest_report.json
  ```
- **Report provenance:** the checked-in `latest_report.json` is `rep_5c8d01e28044`, produced by a full A/B/C + ablation run. The runner persists into `benchmarks/results/` regardless of `--output` (`M-05`/`M-08`, `C2-M-07`), so a clean-room or ad-hoc run can replace it; any older `report_id` cited elsewhere is an earlier snapshot.

**Methodological caveats (documented open findings, not defects of the report):** the benchmark saturates at 1.0 for Config C with no confidence intervals (`M-01`); "non-leaking" means exact-fingerprint non-duplication (`M-02`); `synthetic_heldout` is a template replicate rather than a held-out distribution (`M-03`); grading accepts status-only evidence (`M-04`); UCB1 learning is reset before every Config-C task (`M-06`); A/B are not a clean retrieval ablation (`M-15`). Configs A/B/C are deterministic local algorithmic agents, not LLM-backed agents, because no LLM API key is present.

---

## 8. Actual Benchmark Results

Source: `benchmarks/results/latest_report.json` (`rep_5c8d01e28044`). These are **experimentally demonstrated** numbers on one seed; they are not proof of general capability.

### 8.1 Primary configurations (40 tasks each)

| Config | Accuracy | Solved / Total | Verified rate | Verified count | Refutation accuracy | False promotion rate | Mean duration (ms) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| A — Baseline | 0.075 | 3 / 40 | 0.0 | 0 | 0.3 | 0.125 | 0.267 |
| B — Retrieval-augmented | 0.375 | 15 / 40 | 0.0 | 0 | 0.6 | 0.075 | 4.474 |
| C — MathMind-augmented | **1.0** | **40 / 40** | **0.15** | **6** | **1.0** | **0.0** | 635.682 |

### 8.2 Per-split accuracy (recomputed directly from `task_results`)

| Config | `public_core` (20) | `synthetic_heldout` (20) |
| :--- | :---: | :---: |
| A | 0.1 (2 solved) | 0.05 (1 solved) |
| B | 0.4 (8 solved) | 0.35 (7 solved) |
| C | 1.0 (20 solved) | 1.0 (20 solved) |

### 8.3 Lean verification (Config C)

Six tasks verified, durations 1041.67–1125.04 ms: `pub_lean_01` (`propext`, `Classical.choice`, `Quot.sound`), `pub_lean_02` (`propext` only), `pub_lean_03`, `syn_lean_01`, `syn_lean_02`, `syn_lean_03` (all three standard axioms). Non-Lean ablations also verified the same six tasks; `C_no_lean` verified none.

### 8.4 Failure analysis (complete in the report)

Per-configuration failure totals: A = 37, B = 25, C = 0, `C_no_module_b` = 0, `C_no_module_c` = 8, `C_no_module_d` = 2, `C_no_module_f` = 2, `C_no_module_g` = 2, `C_no_lean` = 6. Dominant categories: missing invariant discovery (8 in A, 8 in B), missing symbolic representation (8 in A), missed counterexample/refutation (7 in A, 4 in B), missing recurrence solver (6 in A, 6 in B), unverified formal claim (6 in A, 6 in B, 6 in `C_no_lean`). `C_no_module_f` produced 2 `execution_error` outcomes (`pub_false_04`, `syn_false_04`).

### 8.5 Execution environment (report `environment`)

Python 3.15.2; Windows-11-10.0.22631-SP0; SymPy 1.14.0; NumPy 2.5.5; SciPy 1.18.1; NetworkX 3.7; Lean 4.37.1 (x86_64-w64-windows-gnu); `mathlib_available: false`; `sandboxed: false`. (These are the values recorded in `rep_5c8d01e28044` before Wave 13 installed Mathlib; the current workspace probes `mathlib_available: true` and pins Lean `v4.38.0-rc2`.)

### 8.6 Report provenance (honesty note)

Six full reports are checked in under `benchmarks/results/`. Five of them (`rep_5c8d01e28044`, `rep_95a2101a4d46`, `rep_99331c92bc10`, `rep_9fae71cc4c38`, `rep_a565f7f36756`) share identical accuracy, verified-rate, refutation and false-promotion figures (Config C: 1.0 / 0.15 / 1.0 / 0.0), but latencies differ between runs (Config C: 506.105–635.682 ms). The sixth, `rep_a01bf508fe32.json`, is an outlier: Config C accuracy 0.85 (34/40) and verified rate 0.0 (0/6 Lean tasks verified; refutation 1.0 and false-promotion 0.0 are unchanged), with a 744.113 ms mean duration. It is the run that motivates the "Lean verification is run-sensitive" caveat (`C3-R-M-06`). Only the current JSON's numbers are cited as measurements above; the latency column is single-run noise, not a stable measurement.

---

## 9. Comparison with Baseline Agents

All three configurations are deterministic local algorithmic agents evaluated on the same 40 tasks with the same seed.

| Comparison | Observed |
| :--- | :--- |
| C vs A | Accuracy 1.0 vs 0.075 (+0.925); A produced 5 false promotions (rate 0.125) vs C's 0 |
| C vs B | Accuracy 1.0 vs 0.375 (+0.625); B produced 3 false promotions (rate 0.075) vs C's 0 |
| B vs A | Accuracy 0.375 vs 0.075 (+0.3), attributable to seeded knowledge retrieval in this setup |

Interpretation: the anti-conflation grading does penalise unverified promotions, and the full stack is the only configuration that both solves everything and never falsely promotes. However, these are **not** comparisons against LLM agents: no external LLM API was enabled (`OPENAI_API_KEY present=False` per the report notes), and Configs A/B are project-defined baselines. The result therefore does not demonstrate superiority over any published agent. The benchmark is also saturated for C, so it cannot discriminate further improvements (`M-01`).

---

## 10. Ablation Results

From `ablation_metrics` in `benchmarks/results/latest_report.json` (40 tasks each):

| Ablation | Accuracy | Δ vs C | Verified rate | Δ verified | Refutation accuracy | False promotion | Mean duration (ms) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `C_no_module_b` | 1.0 | 0.0 | 0.15 | 0.0 | 1.0 | 0.0 | 908.597 |
| `C_no_module_c` | 0.8 | **−0.2** | 0.15 | 0.0 | 1.0 | 0.0 | 628.182 |
| `C_no_module_d` | 0.95 | −0.05 | 0.15 | 0.0 | 0.9 | 0.0 | 707.116 |
| `C_no_module_f` | 0.95 | −0.05 | 0.15 | 0.0 | 0.8 | 0.0 | 517.69 |
| `C_no_module_g` | 0.95 | −0.05 | 0.15 | 0.0 | 0.9 | 0.0 | 779.599 |
| `C_no_lean` | 0.85 | −0.15 | 0.0 | −0.15 | 1.0 | 0.0 | 507.047 |

Reading: Module C is the only component whose removal produces a large measured accuracy drop; Module B's removal changed nothing in this run, which `BENCHMARKS.md` explicitly says is a single-seed measurement and not evidence that B is unnecessary. `C_no_lean` falls by exactly the six Lean tasks. No ablation was repeated across seeds and no confidence intervals are reported.

---

## 11. Security Audit

**Implemented controls** (`SECURITY.md`, written from the code):

| Layer | Control |
| :--- | :--- |
| Trust model | Local-first; REST/MCP bind to `127.0.0.1` by default. Non-loopback binds are refused without `MATHMIND_API_TOKEN` (explicit `MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1` override); optional bearer auth covers REST and MCP HTTP/SSE; MCP stdio is local-trust. There is no authorization model beyond the shared token; loopback remains the normal boundary; CORS allowlist for browsers |
| Level 1 (expressions) | No `eval`/`sympify` of user strings; length 4096, AST depth 32, 256 nodes, exponent magnitude ≤ 1000, SymPy ops ≤ 512, depth ≤ 32; forbidden node/name lists |
| Level 2 (predicates) | `python -I -S` child, no module objects, attribute access banned, bare whitelisted calls only, format-field traversal blocked, stripped `__builtins__`, scrubbed env, Win32 Job Object (256 MB, one process), 5 s default timeout, 262144-byte output cap |
| Workers | Subprocess by default; Win32 Job Object 1024 MB default (hard cap 2048), 120 s hard wall cap, 50 ms cancellation polling, process-tree kill, concurrent pipe draining |
| Lean | Untrusted-code lexical denial (including notation/`infix`/syntax/attribute spoofers and `debug.skipKernelTC`/`unsafeCast`/`lcProof`), theorem-name regex, provenance probe, sentinel audit tail, sentinel-delimited axiom segment with exact-name parsing, clean-context statement elaboration with `pp.explicit`/`pp.proofs`/`pp.universes`, dual core/notation `#check`, axiom whitelist, Job Object 2048 MB, output cap, timeout, 50 ms cancellation polling, bounded concurrency (default 4) |
| Knowledge | Tier matrix enforced; artifacts must be bound to the claim; bundle checksums are integrity-only; import re-verifies and can downgrade |
| API | 2 MiB body cap → HTTP 413 `PAYLOAD_TOO_LARGE`; sanitised validation envelope |

**Audit history:** the Wave 1 Adversarial Security review returned **FAIL** with six Critical findings and live reproductions: Level-2 escape (`fractions.sys.modules["builtins"]`), `sympify` RCE, Lean audit spoofing, `#eval` code execution plus theorem-name injection, forged imported artifacts, and unbound artifacts. All six were repaired in Wave 2 and pinned by regression tests (`docs/ISSUE_LEDGER.md` §3.4).

**Cycle 2 (2026-12-19):** two independent reviews re-attacked the repaired tree. The technical review returned **FAIL** with 3 Critical and 2 High findings, all with live reproductions: `sympify` RCE through nested containers (`C2T-01`), Lean notation spoofing of the statement audit (`C2T-02`), `canonical_form` artifact mis-binding (`C2T-03`), unbounded Lean concurrency/no cancellation (`C2T-04`), and missing MCP auth/optional REST auth (`C2T-05`). The release audit found 0 Critical and 5 High findings (red backend suite, missing `FINAL_REPORT.md`, `ARCH-03`, `ARCH-07`, `W1-09`) plus deferred Git provenance. All five technical findings were repaired in Wave 6 (§14); the two review documents record the pre-repair state.

**Residual risks (open, documented):** authentication is optional and loopback remains unauthenticated by design; non-loopback binds require a token or an explicit override (`W1-09` residual); sandboxes are not OS security boundaries and children run as the host user; Win32 Job Objects are Windows-only; the Lean lexical filter is a deny-list; statement matching is textual (hardened, `LEAN-5`); request-scoped cancellation is now wired into the synchronous REST and MCP verify paths (`C3T-03` resolved in Wave 13); `max_cpu_time_s` and `max_iterations` are largely unenforced (`ARCH-09`); bundle checksums are not authenticity.

---

## 12. Test Results

| Suite | Observed result | Source |
| :--- | :--- | :--- |
| Backend Python (unit, mathematical, integration, API, MCP, E2E, regression) | **165 passed**, 0 failed, 0 skipped in the Cycle 6 full runs (2026-12-20: 382.58 s technical review; 387.44 s release audit). The Cycle 6 independent test run recorded **1 failed, 164 passed** (376.42 s) from the timing-sensitive `test_c2t04_...` regression (`C6-R-H-02`, open). Cycle 5's `152 passed` run is superseded history. | `docs/reviews/cycle6_tech_review.md`; `docs/reviews/cycle6_release_review.md`; `docs/reviews/cycle6_test_run.md` |
| Known failure | `test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks` is timing-sensitive and failed in the Cycle-6 independent test run (open as `C6-R-H-02`); the earlier `ISS-019` (stale 512 MB assertion) is fixed | `docs/reviews/cycle6_test_run.md`; `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md` |
| Ruff | `ruff check backend tests benchmarks demos examples` — All checks passed | `docs/reviews/cycle5_test_run.md`; `docs/DEVELOPMENT_LOG.md` |
| Frontend | Typecheck PASS; Vitest PASS (15 tests in 4 files); production build PASS (46 modules) | Cycle 5 independent test run (`docs/reviews/cycle5_test_run.md`) |
| Lean workspace | `lake build` PASS (7 jobs) | Cycle-2 release audit |
| Clean-room (10 steps) | **PASS** on all 10 steps in the Wave 6 verification record: dependency sync, Lean workspace build, frontend install/typecheck/tests/build, backend startup on an ephemeral loopback port, health + 11 operators + operator calls, anti-conflation 422, Lean valid/`sorry` checks, five demos, benchmark runner, MCP 2.3.0 stdio client | Wave 6 verification; `scripts/clean_room_verify.ps1`. No console transcript is checked into the repository, and the script's benchmark step rewrites `benchmarks/results/` (`M-08`) |

The suite now collects **165 tests** (Wave 13 added 13 to the Cycle-5 count of 152). Cycle 6 measured `165 passed` twice (382.58 s technical review, 387.44 s release audit) and `1 failed, 164 passed` once (376.42 s independent test run, the timing-sensitive `test_c2t04_...` regression tracked as `C6-R-H-02`). The earlier Cycle-3 figure of `140 passed` and Cycle-5 figure of `152 passed` are marked history.

---

## 13. Independent Review Findings

Wave 1 (2026-12-19) comprised five independent reviews against the pre-repair tree (`docs/reviews/`):

| Review | Critical | High | Medium | Low | Total | Verdict at review time |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| Architect (`wave1_architect.md`) | 1 | 7 | 13 | 5 | 26 | Structural weaknesses; import trust-boundary hole |
| Mathematical A–D (`wave1_math_a_d.md`) | 3 | 10 | 28 | 17 | 58 | Misclassified verdicts; `sympify` RCE |
| Mathematical E–H & Lean (`wave1_math_e_h.md`) | 2 | 6 | 13 | 15 | 36 | Lean audit bypass and `#eval` execution |
| Adversarial Security (`wave1_adversarial.md`) | 6 | 3 | 7 | 6 | 22 | **FAIL** |
| Release & Benchmark (`wave1_release.md`) | 0 | 7 | 16 | 8 | 31 | **NOT RELEASE-READY** |
| **Total** | **12** | **33** | **77** | **51** | **173** | |

All 173 findings are registered with dispositions in `docs/ISSUE_LEDGER.md` §3. Every Critical finding had a live reproduction. Wave 2 closed all Criticals plus many High/Medium items; Wave 3 closed five more and two partials. The ledger's severity counts are per-review and overlap across reviews (the same defect can appear under two IDs).

**Cycle 2 (two independent reviews of the repaired tree, 2026-12-19; see `docs/reviews/cycle2_tech_review.md` and `docs/reviews/cycle2_release_review.md`):**

| Review | Critical | High | Medium | Low | Verdict at review time |
| :--- | ---: | ---: | ---: | ---: | :--- |
| Technical (Architecture · Mathematics · Adversarial Security) | 3 | 2 | 12 | 8 | **FAIL** |
| Release & Benchmark | 0 | 5 (+1 deferred: Git) | 10 | 9 | **NOT RELEASE-READY** |

The five Critical/High technical findings were repaired in Wave 6: `C2T-01` (nested-container `sympify` RCE), `C2T-02` (Lean notation spoofing), `C2T-03` (`canonical_form` artifact mis-binding), `C2T-04` (Lean admission control/cancellation), `C2T-05` (authentication/remote binds). The release audit's five Highs map to `ISS-019` (fixed in Wave 5), `FINAL_REPORT.md` missing (resolved by this document), `ARCH-03` (accepted trade-off), `ARCH-07` (`C2T-04`), and `W1-09` (`C2T-05`); `H-05` (Git) was deferred to the final commit step and is now closed by the M1–M9 commit series published on GitHub (§13).

**Cycle 3 (third independent review, 2026-12-19; see `docs/reviews/cycle3_tech_review.md`, `cycle3_release_review.md` and `cycle3_test_run.md`):** the technical review returned **FAIL** with 2 Critical Lean-audit findings (`C3T-01`, `C3T-02`), 5 Medium (`C3T-03`–`C3T-07`) and 1 Low (`C3T-08`); the release audit returned **PASS on artifact integrity** with 0 Critical, 0 new High, 7 Medium and 6 Low, and an overall **NOT RELEASE-READY** verdict; the independent test run **PASSED** (140 backend tests, Ruff, frontend typecheck, 15 Vitest tests, production build). `C3T-01`, `C3T-02` and `C3T-07` were repaired in Wave 10 (see §14); `C3T-08` and four release-audit Mediums were closed by documentation in Wave 9; Wave 13 repaired `C3T-03`–`C3T-06`; the remaining Cycle-3 release Medium/Low items are carried in the review documents and the ledger.

**Cycle 4 (first clean cycle, 2026-12-19; see `docs/reviews/cycle4_tech_review.md`, `cycle4_release_review.md` and `cycle4_test_run.md`):** the technical review returned **PASS on the Critical/High gate** with 0 Critical and 0 High (1 new Medium `C4T-01`, 2 new Low `C4T-02`/`C4T-03`); the release audit returned **PASS on artifact integrity** with 0 Critical and 0 new High (1 Medium `C4-R-M-01`, 4 Low `C4-R-L-01`–`04`); the independent test run passed (152 backend tests, Ruff, frontend typecheck, 15 Vitest tests, production build). `C4-R-M-01` was fixed in Wave 11; `C4T-01` and `C4T-02` were repaired in Wave 13.

**Cycle 5 (second clean cycle, 2026-12-19; see `docs/reviews/cycle5_tech_review.md`, `cycle5_release_review.md` and `cycle5_test_run.md`):** the technical review returned **PASS on the Critical/High gate** with 0 Critical and 0 High (4 new Medium `C5T-01`, `C5T-05`, `C5T-06`, `C5T-07`; 9 new Low `C5T-02`–`C5T-04`, `C5T-08`–`C5T-13`); the release audit returned **PASS on artifact integrity** with 0 Critical, 0 new High, 0 new Medium and 0 new Low, and verified `C4-R-M-01` resolved; the independent test run passed (152 backend tests, Ruff, frontend typecheck, 15 Vitest tests, production build). Together with Cycle 4 this completes the two consecutive clean cycles required by the release gate. Wave 13 then repaired the Cycle-5 Medium/Low register (`C5T-01`–`C5T-13`) and the carried `C3T-03`–`C3T-06`, `C2T-07`, `C2T-09`, `C2T-10` (see §14).

**Git provenance:** `H-05` (no Git repository/commit history) is closed by the atomic milestone commits M1–M9 published to GitHub (`https://github.com/rajveersinh-is-dev/MathMind`). `ARCH-03` is dispositioned as an accepted design trade-off (per-call subprocess isolation), and `ARCH-07`/`W1-09` retain documented residual scope (loopback remains unauthenticated by design; the synchronous REST and MCP verify paths now carry a request-scoped cancellation token). `INV-01` and `ISS-019` are fixed in code; Wave 13 repaired the Cycle-5 register and selected carried items, while the remaining Medium/Low findings from Cycles 1–5 stay open (see the review documents and the ledger).

---

## 14. Resolved Issues

Earlier host/integration issues (`ISS-001`–`ISS-006`): MCP 2.3.0 API changes; Mathlib availability (now installed, with a restricted import policy); snake_case MCP client attributes; natural-language conjecture normalisation; absent LLM keys documented; PowerShell 5.1 HTTP 422 parsing in the clean-room script.

Wave 2 repairs (`ISS-007`–`ISS-018`), each pinned by regression tests where noted:

- **Sandbox/security:** concurrent pipe draining (`ISS-007`); Level-2 escape closure (`ISS-008`); removal of `sympify` from user-string paths (`ISS-009`); Lean sentinel audit parsing (`ISS-010`); Lean execution-command rejection and theorem-name validation (`ISS-011`); newline import, provenance and guillemet handling (`ISS-012`).
- **Anti-conflation:** untrusted bundle artifacts discarded and claims re-verified on import (`ISS-013`); artifacts bound to the exact claim (`ISS-014`).
- **API/jobs:** 2 MiB body limit (`ISS-015`); job ownership/heartbeat and cross-process cancellation (`ISS-016`).
- **Orchestrator:** per-operator domain normalisation (`ISS-017`).
- **Benchmarks:** Lean tasks synthesised from statements rather than shipping proofs; ablations run the real loop (`ISS-018`).
- **Engine correctness:** `STR-01`–`03`, `REP-02`–`04`, `INV-02`, `ANA-01`–`04`, `REC-1`, `CEX-1`, `ABS-1`/`ABS-2`, `EXP-4`/`ARCH-11`, plus `ARCH-04`, `ARCH-05`, `ARCH-06`, `ARCH-08`, `ARCH-18`.
- **Release engineering:** `H-01` Ruff; `W1-15`/`W1-20` security documentation corrected; `H-07` Lean tests in CI; `M-11` MIT LICENSE; `M-16` ledger entry.

The ledger records 42 findings resolved in Wave 2 and 5 more (plus 2 partials) in Wave 3.

Wave 4 (second repair pass) closed `ARCH-03` (accepted design trade-off: the per-call worker subprocess is retained for untrusted input; `in_process` mode is available for trusted workloads), `ARCH-04` (1024 MB budget default), `ARCH-08` (cross-process cancellation via the persisted job row), and `W1-09` (optional REST bearer token). Wave 5 fixed `ISS-019` and added regressions for `ARCH-08` and `W1-09`.

Wave 6 (Cycle-2 repair pass, 2026-12-19) closed the five Critical/High technical findings from the Cycle-2 review:

- `C2T-01` — nested containers are rejected before `sp.N`/`sp.sympify` in `engines/abstraction.py` (`_to_sympy_scalar`) and `engines/counterexample.py` (`_shrink_candidates`); container entries raise `SandboxViolationError`/`UnsupportedNotationError`.
- `C2T-02` — `verification/lean_backend.py` rejects `notation`, `notation3`, `infix`, `infixl`, `infixr`, `prefix`, `postfix`, `scoped` and pretty-printer/elaborator attributes in Stage 1, elaborates `expected_statement` in a clean context with `pp.notation false`, and compares core-syntax prints; a notation-enabled comparison remains only as a documented fallback (`LEAN-5` residual).
- `C2T-03` — `knowledge/repository.py::_statement_matches_claim` binds artifacts to `statement_text` only; `canonical_form` is never authoritative (promotion and import both use the strict check).
- `C2T-04` — Lean runs are admission-controlled by a process-wide `BoundedSemaphore` (default 4, `MATHMIND_MAX_CONCURRENT_LEAN`), and `CancellationToken` is polled every 50 ms in `_run_lean_process`, including while waiting for a slot; temp checks are removed in `finally`.
- `C2T-05` — REST and MCP HTTP/SSE binds fail closed on non-loopback hosts without `MATHMIND_API_TOKEN` (explicit `MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1` override), and MCP HTTP/SSE supports the same shared bearer token; MCP stdio is documented as local-trust.

Wave 10 (Cycle-3 Lean-audit repair, 2026-12-19) resolved the three Lean-audit findings from the Cycle-3 technical review:

- `C3T-01` (reopened `C2T-02`) — both the audit `#check @t` prints and the clean-context expected-statement check now set `pp.explicit true`, `pp.proofs true` and `pp.universes true` (notation stays disabled for the core print), so hidden implicit arguments are printed and distinct propositions cannot compare equal. The `Fin 1` payload now returns `verified=False`, `statement_matched=False`.
- `C3T-02` — the `#print axioms` output is extracted only from between per-run begin/end sentinels and parsed with an anchored exact fully-qualified-name match, so theorem-type text can no longer forge the axiom list.
- `C3T-07` — Stage 1 rejects `debug.skipKernelTC`, `unsafeCast` and `lcProof`.

The Lean precheck and Lean integration tests pass (18 passed in 7.09 s), and a replay of the two Cycle-3 payloads returns `verified=False`.

Wave 13 (Mathlib enablement, agent packaging, Medium/Low repair, GitHub publication) resolved `C5T-01`–`C5T-13`, `C4T-01`, `C4T-02`, `C3T-03`–`C3T-06`, `C2T-07`, `C2T-09` and `C2T-10` (details in `docs/ISSUE_LEDGER.md` §4, Wave 13). Representative repairs: inconclusive analogy claims are no longer labelled `REFUTED`; `canonical_form` is derived on verified items; `pow()` exponents are bounded; terminal job statuses cannot be overwritten by `cancel_job`; the experiment route raises 404 instead of returning an unrelated record; telemetry failures no longer fail successful operator runs; the synchronous verify path receives a request-scoped cancellation token; request fields are bounded; loopback `Host`/`Origin` validation is installed; and live-owner jobs are no longer failed on heartbeat age alone. Mathlib is now installed, with `Mathlib.Data`/`Algebra`/`NumberTheory`/`Logic` imports accepted while `Mathlib.Tactic`/`Meta` remain blocked. The repository is published at `https://github.com/rajveersinh-is-dev/MathMind`.

Wave 15 (Cycle-6 plugin & documentation sync, 2026-12-20) resolved the three in-scope Cycle-6 findings:

- `C6-R-M-01` — the Claude Code plugin did not discover its bundled skill because the manifest declared no skill path. `.claude-plugin/plugin.json` now declares `"skills": ["./.claude-plugin/skills"]`; `claude plugin validate .` (Claude Code 2.1.348) lists `skills: mathmind:mathmind` under `Provides` alongside `mcpServers: mathmind` and still returns `✔ Validation passed` (the pre-existing missing-icon warning is unchanged).
- `C6-R-M-02` — current-state full-suite figures updated to **165** across this report, `LIMITATIONS.md`, `docs/ISSUE_LEDGER.md` and `docs/DEVELOPMENT_LOG.md`, citing the Cycle-6 technical review (382.58 s), release audit (387.44 s) and independent test run (`1 failed, 164 passed`, 376.42 s). The `140` and `152` figures are kept only as marked history.
- `C6T-01` — `SECURITY.md` and `LIMITATIONS.md` now state that rejecting `Mathlib.Tactic`/`Meta` is a lexical import filter, not a tactic-closure boundary: permitted Mathlib modules can transitively provide tactics, and the Stage-1 deny-list plus the axiom audit are the actual enforcement boundary.

`C6-R-H-01` (release artifacts uncommitted/unpublished) and `C6-R-H-02` (non-deterministic cancellation regression) remain open and are tracked in `docs/ISSUE_LEDGER.md`.

---

## 15. Remaining Limitations

From `LIMITATIONS.md` and the open ledger items:

1. **Mathlib partly usable**: Mathlib is installed, but only `Mathlib.Data`/`Algebra`/`NumberTheory`/`Logic` imports are accepted directly and `Mathlib.Tactic`/`Meta` remain rejected (a lexical import filter; permitted modules can still transitively provide tactics, with the Stage-1 deny-list and axiom audit as the enforcement boundary). Toolchain drift exists between the host Lean, `lean_workspace/lean-toolchain` (`v4.38.0-rc2`), and the benchmark's recorded Lean 4.37.1.
2. **No LLM API keys** on the host; the benchmark characterises deterministic local agents only.
3. **Authentication is optional**: REST and MCP HTTP/SSE accept a shared bearer token and non-loopback binds fail closed without one, but loopback traffic is unauthenticated by design and MCP stdio is local-trust (`W1-09` residual).
4. **Sandboxes are defence-in-depth**, not OS boundaries; Win32 containment is Windows-only; `in_process` mode is not a boundary.
5. **Lean limits:** statement matching is normalized text (hardened with a notation deny-list and a clean-context core-syntax check), filtering is a deny-list, and `Mathlib.Tactic`/`Meta` are rejected as direct imports (a lexical filter, not a tactic closure; the Stage-1 deny-list and axiom audit are the enforcement boundary), so many tactic-heavy proofs remain uncheckable. The synchronous REST and MCP verify paths now pass a request-scoped cancellation token (`C3T-03`).
6. **API limits:** 2 MiB body cap; integrity-only bundle checksums.
7. **Partial resource enforcement:** `max_cpu_time_s` unenforced; `max_iterations` honoured by only some operators; no retention policy for jobs/executions.
8. **Parser scope:** bounded expression grammar; Unicode calculus/logic notation rejected; symbolic exponent bombs mitigated only by worker budget.
9. **Finite search bounds:** Module C degree 1–4, modulus 2–10007; Module F `search_bound` 1–500, `trials` 1–50000; cannot prove universal statements without Lean.
10. **Lean synthesis scope:** skeletons require tactic completion for non-trivial goals.
11. **Import downgrades** to `CANDIDATE_KNOWLEDGE` when local Lean verification is unavailable.
12. **Full-suite evidence**: the suite collects 165 tests; Cycle 6 (2026-12-20) recorded `165 passed` in the technical review (382.58 s) and release audit (387.44 s), and `1 failed, 164 passed` in the independent test run (376.42 s, the timing-sensitive `test_c2t04_...` regression, `C6-R-H-02`).
13. **Release gate and Git provenance**: the two-cycle requirement is met (Cycle 4 + Cycle 5, both 0 Critical/0 new High); Cycle 6's technical review also returned PASS (0 Critical, 0 High), while its release audit's 2 new High (`C6-R-H-01`, `C6-R-H-02`) remain open. Git provenance (`H-05`) is established by the atomic milestone commits M1–M9 published to GitHub (`https://github.com/rajveersinh-is-dev/MathMind`). There is no changelog/version tag (`L-03`), `SPEC.md` is absent (`L-02`), and other Medium/Low findings remain in `docs/ISSUE_LEDGER.md`.

---

## 16. Installation Instructions

Summarised from `INSTALLATION.md`:

**Prerequisites:** Python `>=3.12,<3.16` (verified 3.15.2, `.python-version` pins 3.15), `uv`, Node `>=20`/npm `>=10` (verified Node v26.14.0, npm 11.21.3), and optionally Lean 4/Lake via elan (workspace toolchain in `lean_workspace/lean-toolchain`; host has Lean at `C:\Users\davea\.elan\bin`).

```powershell
# 1. Backend dependencies
uv sync --dev

# 2. Lean workspace (optional; required for VERIFIED proofs)
$env:PATH = "C:\Users\davea\.elan\bin;" + $env:PATH
Push-Location lean_workspace; lake build; Pop-Location

# 3. Frontend
Push-Location frontend; npm ci; Pop-Location

# 4. Run backend (http://127.0.0.1:8000)
powershell -ExecutionPolicy Bypass -File scripts/dev_backend.ps1

# 5. Run frontend (http://127.0.0.1:5173)
powershell -ExecutionPolicy Bypass -File scripts/dev_frontend.ps1
```

Configuration is via `.env.example` (`MATHMIND_DB_PATH`, `MATHMIND_HOST`, `MATHMIND_PORT`, `MATHMIND_MCP_HOST/PORT`, `MATHMIND_EXECUTION_MODE`, `MATHMIND_LEAN_WORKSPACE`, `MATHMIND_ELAN_BIN`, `MATHMIND_LEAN_TIMEOUT_S`, `MATHMIND_LOG_LEVEL`, optional `OPENAI_API_KEY`). Console entrypoints: `mathmind-api`, `mathmind-mcp`.

---

## 17. Agent Integration Instructions

From `MCP_INTEGRATION.md`:

- **Transports:** `uv run mathmind-mcp --transport stdio` (default; logs to stderr), `--transport streamable-http --host 127.0.0.1 --port 8001` (endpoint `/mcp`), or `--transport sse`. Optional `--db-path` and `--execution-mode`.
- **MCP surface:** 18 tools, 4 guided prompts and 2 resources.
  - Resources: `mathmind://operators/catalog`, `mathmind://knowledge/tiers`.
  - Guided prompts: `investigate_problem`, `discover_and_verify_invariant`, `refute_or_repair_conjecture`, `formalize_and_verify_lean4`.
  - Operator tools: `analyze_structure`, `search_representations`, `discover_invariants`, `transfer_analogy`, `find_recursive_structure`, `attack_conjecture`, `abstract_problem`, `refine_abstraction`, `experiment`, `generate_intermediate_lemmas`, `rank_reasoning_paths`.
  - Service tools: `orchestrate_reasoning`, `knowledge_search`, `knowledge_store`, `knowledge_dependencies`, `verify_lean`, `get_job_status`, `cancel_job`.
- **Packaged integrations (zero API keys):** Claude Code plugin (`.claude-plugin/plugin.json` + `.mcp.json`, companion skill `.claude-plugin/skills/mathmind/SKILL.md` declared through the manifest's `skills` path) and OpenCode skill (`.opencode/skills/mathmind/SKILL.md`).
- **Verified examples:** `examples/opencode/` (`opencode.json`, `verify_opencode.py`), `examples/antigravity/` (`mcp_config.json`, `verify_antigravity.py`), `examples/claude_code/.mcp.json`, `examples/python_agent/agent_workflow.py`, `examples/generic_mcp_client/mcp_client_demo.py`.
- **Minimal stdio client:** spawn `python -m mathmind.mcp.server --transport stdio` with `mcp.client.stdio.stdio_client`, initialise `ClientSession`, then call a tool, e.g. `attack_conjecture` with `{"conjecture": "n^2 - n + 41 is prime", "domain": "naturals", "search_bound": 45}` (the documented example returns `REFUTED`). With `mcp==2.3.0`, client responses use snake_case attributes (`res.is_error`, `init_res.server_info`).
- REST clients can use the FastAPI server at `http://127.0.0.1:8000` (see `API_REFERENCE.md`).

---

## 18. Repository Structure

Observed top level of `C:\Users\davea\OneDrive\Desktop\MathMind`:

```text
.github/            CI workflow
.claude-plugin/     Claude Code plugin manifest (declares the mathmind skill path)
.opencode/          OpenCode skill (skills/mathmind/SKILL.md)
.mcp.json           MCP server config used by the Claude Code plugin
backend/            Python package (mathmind/{core,engines,operators,orchestrator,
                    knowledge,verification,api,mcp})
benchmarks/         datasets, agents, runner, results/latest_report.json
data/               SQLite data directory
demos/              demo_01..demo_05 + run_all_demos.py + registry
docs/               ISSUE_LEDGER.md, DEVELOPMENT_LOG.md, REFERENCES.md,
                    reviews/ (wave1_*.md, cycle2_*.md)
examples/           opencode/, antigravity/, python_agent/, generic_mcp_client/
frontend/           React 19 + TypeScript + Vite + Vitest, 10 views
lean_workspace/     Lean 4 Lake package MathMindLean (Mathlib in .lake/packages/)
scripts/            dev/clean-room/commit PowerShell scripts
tests/              unit/, mathematical/, integration/, api/, mcp/, e2e/, regression/
.venv/              local virtual environment
.pytest_cache/      local pytest cache
.ruff_cache/        local Ruff cache
API_REFERENCE.md ARCHITECTURE.md BENCHMARKS.md CONTRIBUTING.md DEVELOPMENT.md
INSTALLATION.md LICENSE LIMITATIONS.md MATHEMATICAL_METHODS.md MCP_INTEGRATION.md
README.md SECURITY.md pyproject.toml uv.lock .env.example .python-version .gitignore
```

Notably absent: `SPEC.md` (`L-02`) and a changelog/version tag (`L-03`). Git provenance is provided by the atomic milestone commits M1–M9, published at `https://github.com/rajveersinh-is-dev/MathMind` (`H-05` closed).

---

## 19. Release Instructions

**Gate definition** (`docs/ISSUE_LEDGER.md`): at least two consecutive independent review-and-regression cycles covering Architect, Mathematical Researcher, Implementation Engineer, Adversarial Reviewer, Independent Tester and Release Auditor must complete with **0 unresolved Critical or High-severity issues**. The two-cycle gate is **MET** for Cycle 4 + Cycle 5: Cycles 1–3 produced blocking findings (all repaired or dispositioned), while Cycle 4 and Cycle 5 (2026-12-19) both reported 0 Critical and 0 new High across the technical review, release audit and independent test run. Cycle 6 (2026-12-20) re-reviewed the Wave 13 tree: the technical review returned **PASS on the Critical/High gate** (0 Critical, 0 Technical High), while the release audit raised 2 new High release items (`C6-R-H-01` publication provenance, `C6-R-H-02` test determinism) that remain open, plus 2 Medium (`C6-R-M-01`, `C6-R-M-02`) and the Low `C6T-01` that Wave 15 resolved. Git provenance (`H-05`) is established by the atomic milestone commits M1–M9 published to GitHub (`https://github.com/rajveersinh-is-dev/MathMind`).

Steps to reach a release candidate:

1. **Record fresh verification evidence** after any code change and update the ledger dispositions:
   ```powershell
   uv run pytest tests/ -v --tb=short
   uv run ruff check backend tests benchmarks demos examples
   Push-Location frontend; npm run typecheck; npm test -- --run; npm run build; Pop-Location
   Push-Location lean_workspace; lake build; Pop-Location
   uv run python demos/run_all_demos.py
   uv run python -m benchmarks.runner --include-ablations --output benchmarks/results/latest_report.json
   powershell -ExecutionPolicy Bypass -File scripts/clean_room_verify.ps1
   ```
2. **Cycle 3 findings**: `C3T-01`, `C3T-02` and `C3T-07` (Lean audit) were repaired in Wave 10, and `C3T-03`–`C3T-06` in Wave 13; the carried Cycle-3 release Mediums/Lows remain open with dispositions in `docs/ISSUE_LEDGER.md` §3.7.
3. **Cycle 5 (complete):** the second complete independent review on the same tree returned 0 Critical and 0 new High, matching Cycle 4 (`docs/reviews/cycle5_tech_review.md`, `cycle5_release_review.md`, `cycle5_test_run.md`). Wave 13 repaired the Cycle-5 Medium/Low register; because those repairs post-date the last full-suite run, re-run step 1 before tagging.
4. **Git provenance:** the repository is published at `https://github.com/rajveersinh-is-dev/MathMind` with atomic milestone commits M1–M9 pushed individually (`H-05` closed). A release tag remains to be created.
5. **Release engineering:** add release notes/version tag and refresh `BENCHMARKS.md`/`README.md` against the final report snapshot.

No release tag exists in this tree, and this report does not constitute a release approval.

---

## 20. Honest Assessment of Research Significance

**What MathMind is:** a carefully engineered, deterministic reasoning-augmentation service with an unusually strict epistemic-integrity design. The strongest elements are the tiered knowledge model (a verified claim cannot exist without a kernel artifact bound to it, and imports are re-verified rather than trusted), the 4-stage Lean audit with provenance and sentinel separation, and the breadth of the A–H engine surface behind a coherent operator/orchestrator API.

**What the evidence supports:**
- The full stack solved all 40 benchmark tasks with zero false promotions, while the baselines produced false promotions at rates 0.125 (A) and 0.075 (B).
- Six Lean theorems were genuinely kernel-verified with only standard axioms.
- The anti-conflation invariant is enforced in code and pinned by regression tests.

**What the evidence does not support:**
- Any comparison with LLM-backed agents or published reasoning systems: no LLM was evaluated (`OPENAI_API_KEY present=False`), and the baselines are project-defined.
- Generalisation beyond the 40-task, single-seed benchmark: C is saturated at 1.0, `synthetic_heldout` is a template replicate (`M-03`), statistics are absent (`M-01`), and the A/B setup is not a clean ablation (`M-15`).
- Novel mathematical algorithms: none is claimed, and no peer review exists.
- Formal guarantees about the system: only six specific Lean declarations were kernel-checked; the sandboxes and Lean filter are defence-in-depth.

**Bottom line:** MathMind is a significant piece of research infrastructure and engineering — plausibly useful as a callable, auditable reasoning tool for agents — but its scientific significance is not yet established. The honest next step is external evaluation against LLM agents on unsaturated benchmarks, with statistics across seeds; the two clean review cycles (Cycle 4 and Cycle 5) and Git provenance required by its own release gate are complete, and the repository is published on GitHub.
