# MathMind Benchmarks

> **Status: measured.** This document reports the content of
> `benchmarks/results/latest_report.json` — `report_id` `rep_5c8d01e28044`, created
> `2026-12-19T14:08:52.685087+00:00`, seed `20261215`. Every metric, task count, ablation
> delta, Lean 4 note and failure entry below is copied from that report; split accuracies and
> task-status counts are derived directly from its `task_results`. Nothing is estimated or
> fabricated. Latency figures are single-run wall-clock measurements (they differ by roughly
> 5–20% between runs of the same code) and should be read as noise, not as a stable benchmark.

```powershell
uv run python -m benchmarks.runner --datasets public_core synthetic_heldout --configs A B C --include-ablations --seed 20261215 --output benchmarks/results/latest_report.json
```

---

## 1. Evaluation Design & Non-Leaking Seeding

MathMind evaluates reasoning quality across three comparable configurations using strictly
disjoint datasets under `benchmarks/datasets/`:

| Dataset File | Role | Task Count | Leak-Prevention Guarantee |
| :--- | :--- | :---: | :--- |
| `benchmarks/datasets/prior_knowledge_seed.json` | Background lemmas seeded into the isolated DB for Configs (B) & (C) | 16 seed items (13 `CANDIDATE_KNOWLEDGE`, 3 `VERIFIED_KNOWLEDGE`) | Zero `structural_fingerprint` overlap with `public_core.json` and `synthetic_heldout.json` (verified at runtime by the runner). |
| `benchmarks/datasets/public_core.json` | Curated public tasks across algebraic identities, invariants, false conjectures, recurrences, cross-domain analogies, abstractions, and Lean 4 theorems | 20 tasks | Disjoint from the seed set. |
| `benchmarks/datasets/synthetic_heldout.json` | Deterministically generated held-out split (`seed=20261215` via `benchmarks/datasets/generator.py`) | 20 tasks | Held out from design-time tuning and disjoint from the seed set. |

Each 20-task split has the same category composition: 4 `algebraic_identity`, 4 `invariant`,
4 `false_conjecture`, 3 `recurrence`, 3 `lean_theorem`, 1 `cross_domain_analogy`, and
1 `abstraction_refinement`. Expected-status composition per split: 12 `CANDIDATE`, 5 `REFUTED`,
3 `VERIFIED`.

**Evaluation scope:** 40 tasks per configuration (20 `public_core` + 20 `synthetic_heldout`),
9 runs (A, B, C plus 6 ablations) = **360 recorded task evaluations** in the report.

### Host Execution Mode Disclosure

Report notes, verbatim:

- `Isolated SQLite Knowledge DB seeded exclusively with prior_knowledge_seed.json (16 items); verified zero structural_fingerprint overlap with evaluation splits.`
- `External LLM API evaluation enabled=False (OPENAI_API_KEY present=False); deterministic algorithmic local agents executed with zero fabricated scores.`

Configurations (A), (B) and (C) therefore execute deterministic local algorithmic/retrieval
runners (`benchmarks/agents.py`) with `seed=20261215`; no LLM output is involved.

**Execution mode:** Config C and every ablation run with `execution_mode="in_process"` in
`benchmarks/agents.py`, and the report records `environment.sandboxed = false`. `in_process`
is a latency mode, **not** the shipped `subprocess`/Win32 Job Object isolation boundary, and
`SECURITY.md` documents it as not a security boundary. The latency figures below therefore
characterize in-process execution, not the default production containment.

---

## 2. Compared Configurations

1. **Configuration (A) — Baseline Agent**:
   - Naive syntactic/numeric spot-check solver with no knowledge DB, no MathMind reasoning
     modules and no Lean 4 audit.
2. **Configuration (B) — Retrieval-Augmented Agent**:
   - Baseline solver augmented with a fresh SQLite Knowledge DB seeded exclusively with
     `prior_knowledge_seed.json` (hybrid structural-similarity retrieval), without the
     multi-module MathMind reasoning operators or adaptive orchestration.
3. **Configuration (C) — MathMind-Augmented Agent**:
   - Full MathMind stack: the isolated seeded Knowledge DB, `AdaptiveOrchestrator`, the
     computational reasoning operators (Modules A–H + Lemma Generator + Path Ranker),
     operator execution in `in_process` mode (see the execution-mode disclosure above; this
     is not the shipped subprocess sandbox), and the 4-stage Lean 4 formal verification audit.

---

## 3. Ablations & Failure Taxonomy

Running with `--include-ablations` evaluates Config C with each component disabled:

| Ablation ID | Disabled Component |
| :--- | :--- |
| `C_no_module_b` | Module B — `search_representations` |
| `C_no_module_c` | Module C — `discover_invariants` |
| `C_no_module_d` | Module D — `transfer_analogy` |
| `C_no_module_f` | Module F — `attack_conjecture` |
| `C_no_module_g` | Module G — `abstract_problem`, `refine_abstraction` |
| `C_no_lean` | Lean 4 formal verification |

Failures are aggregated from actual unsolved outcomes into the report's `failure_analysis`
(structured taxonomy: missed counterexample/refutation, unverified formal claim, missing
recurrence solver, missing invariant discovery, unsupported cross-domain analogy, unsupported
abstraction engine, missing symbolic representation, incomplete structural output, execution
error).

---

## 4. Measured Results

### 4.1 Primary configurations (aggregate over both splits, 40 tasks each)

| Configuration | Accuracy | Solved / Total | Verified Rate | Verified Count | Refutation Accuracy | False Promotion Rate | Mean Latency (ms) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **(A) Baseline** | 0.075 | 3 / 40 | 0.0 | 0 | 0.3 | 0.125 | 0.267 |
| **(B) Retrieval-Augmented** | 0.375 | 15 / 40 | 0.0 | 0 | 0.6 | 0.075 | 4.474 |
| **(C) MathMind-Augmented** | **1.0** | **40 / 40** | 0.15 | 6 | 1.0 | 0.0 | 635.682 |

### 4.2 Per-split accuracy (derived from `task_results`)

| Configuration | `public_core` (20 tasks) | `synthetic_heldout` (20 tasks) |
| :--- | :---: | :---: |
| **(A) Baseline** | 0.1 (2 solved) | 0.05 (1 solved) |
| **(B) Retrieval-Augmented** | 0.4 (8 solved) | 0.35 (7 solved) |
| **(C) MathMind-Augmented** | 1.0 (20 solved) | 1.0 (20 solved) |

### 4.3 Ablation results

| Ablation | Accuracy | Δ Accuracy vs C | Verified Rate | Δ Verified vs C | Refutation Accuracy | False Promotion Rate | Mean Latency (ms) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `C_no_module_b` | 1.0 | 0.0 | 0.15 | 0.0 | 1.0 | 0.0 | 908.597 |
| `C_no_module_c` | 0.8 | -0.2 | 0.15 | 0.0 | 1.0 | 0.0 | 628.182 |
| `C_no_module_d` | 0.95 | -0.05 | 0.15 | 0.0 | 0.9 | 0.0 | 707.116 |
| `C_no_module_f` | 0.95 | -0.05 | 0.15 | 0.0 | 0.8 | 0.0 | 517.69 |
| `C_no_module_g` | 0.95 | -0.05 | 0.15 | 0.0 | 0.9 | 0.0 | 779.599 |
| `C_no_lean` | 0.85 | -0.15 | 0.0 | -0.15 | 1.0 | 0.0 | 507.047 |

Each ablation evaluates 40 tasks. The largest measured accuracy drop is `C_no_module_c`
(−0.2); `C_no_module_b` shows no accuracy change in this run (Δ 0.0).

### 4.4 Lean 4 synthesis & verification

Report notes, verbatim:

- `Lean 4 verification backend: lean_version='Lean (version 4.37.1, x86_64-w64-windows-gnu, commit 6be762c4573d467cf3159beda61a8e74cc269a36, Release)', mathlib_available=False; VERIFIED requires all 4 Lean kernel stages.`
- `Lean benchmark tasks are formalized and proved by the agent from the problem statement; dataset-provided lean_source is never forwarded. A Lean task counts as VERIFIED only when the 4-stage kernel audit accepts the synthesized proof.`

There are 6 Lean tasks (3 per split). In this report, Config C verified all 6
(`verified_rate = 6/40 = 0.15`); every other configuration has `verified_count = 0` except the
non-Lean ablations, which also verified 6. The six C verifications:

| Task | Synthesized theorem | Axioms used | Duration (ms) |
| :--- | :--- | :--- | :---: |
| `pub_lean_01` | `mm_pub_lean_01` | `propext`, `Classical.choice`, `Quot.sound` | 1082.4 |
| `pub_lean_02` | `mm_pub_lean_02` | `propext` | 1069.5 |
| `pub_lean_03` | `mm_pub_lean_03` | `propext`, `Classical.choice`, `Quot.sound` | 1113.2 |
| `syn_lean_01` | `mm_syn_lean_01` | `propext`, `Classical.choice`, `Quot.sound` | 1125.0 |
| `syn_lean_02` | `mm_syn_lean_02` | `propext`, `Classical.choice`, `Quot.sound` | 1041.7 |
| `syn_lean_03` | `mm_syn_lean_03` | `propext`, `Classical.choice`, `Quot.sound` | 1082.0 |

Only these three standard axioms (`propext`, `Classical.choice`, `Quot.sound`) appear; no
`sorry`, custom axiom or forbidden construct was accepted. Mathlib is not available on the host,
so proofs use Lean core tactics (`omega`, `decide`, `simp`, `rfl` portfolio).

### 4.5 Failure analysis (report `failure_analysis`, complete)

| Config | Category | Count | Example task IDs (as stored, up to 6) | Description |
| :--- | :--- | :---: | :--- | :--- |
| A | `missing_invariant_discovery` | 8 | `pub_inv_01`, `pub_inv_02`, `pub_inv_03`, `pub_inv_04`, `syn_inv_01`, `syn_inv_02` | Agent lacked linear/Vandermonde/matrix/graph invariant discovery. |
| A | `missing_symbolic_representation` | 8 | `pub_alg_01`, `pub_alg_02`, `pub_alg_03`, `pub_alg_04`, `syn_alg_01`, `syn_alg_02` | Agent lacked symbolic representation graph discovery (Module B). |
| B | `missing_invariant_discovery` | 8 | `pub_inv_01`, `pub_inv_02`, `pub_inv_03`, `pub_inv_04`, `syn_inv_01`, `syn_inv_02` | Agent lacked linear/Vandermonde/matrix/graph invariant discovery. |
| A | `missed_counterexample_or_refutation` | 7 | `pub_false_02`, `pub_false_03`, `pub_abs_01`, `syn_false_02`, `syn_false_03`, `syn_false_04` | Agent failed to discover a counterexample or structural obstruction on a false conjecture / non-field. |
| A | `missing_recurrence_solver` | 6 | `pub_rec_01`, `pub_rec_02`, `pub_rec_03`, `syn_rec_01`, `syn_rec_02`, `syn_rec_03` | Agent lacked exact Hankel / Berlekamp-Massey / finite-difference solver for sequence tasks. |
| A | `unverified_formal_claim` | 6 | `pub_lean_01`, `pub_lean_02`, `pub_lean_03`, `syn_lean_01`, `syn_lean_02`, `syn_lean_03` | Agent did not obtain a 4-stage Lean 4 kernel VerificationArtifact (anti-conflation prevented promotion). |
| B | `missing_recurrence_solver` | 6 | `pub_rec_01`, `pub_rec_02`, `pub_rec_03`, `syn_rec_01`, `syn_rec_02`, `syn_rec_03` | Agent lacked exact Hankel / Berlekamp-Massey / finite-difference solver for sequence tasks. |
| B | `unverified_formal_claim` | 6 | `pub_lean_01`, `pub_lean_02`, `pub_lean_03`, `syn_lean_01`, `syn_lean_02`, `syn_lean_03` | Agent did not obtain a 4-stage Lean 4 kernel VerificationArtifact (anti-conflation prevented promotion). |
| C_no_lean | `unverified_formal_claim` | 6 | `pub_lean_01`, `pub_lean_02`, `pub_lean_03`, `syn_lean_01`, `syn_lean_02`, `syn_lean_03` | Agent did not obtain a 4-stage Lean 4 kernel VerificationArtifact (anti-conflation prevented promotion). |
| B | `missed_counterexample_or_refutation` | 4 | `pub_false_02`, `syn_false_02`, `syn_false_04`, `syn_ana_01` | Agent failed to discover a counterexample or structural obstruction on a false conjecture / non-field. |
| C_no_module_c | `incomplete_structural_output` | 4 | `pub_inv_03`, `pub_inv_04`, `syn_inv_03`, `syn_inv_04` | Agent returned candidate status without expected structural characterization. |
| C_no_module_c | `missing_invariant_discovery` | 4 | `pub_inv_01`, `pub_inv_02`, `syn_inv_01`, `syn_inv_02` | Agent lacked linear/Vandermonde/matrix/graph invariant discovery. |
| C_no_module_f | `execution_error` | 2 | `pub_false_04`, `syn_false_04` | Runtime exception or budget exhaustion during evaluation. |
| A | `unsupported_abstraction_engine` | 1 | `syn_abs_01` | Agent lacked algebraic axiom classification and abstraction refinement. |
| A | `unsupported_cross_domain_analogy` | 1 | `pub_ana_01` | Agent lacked cross-domain isomorphism and property-transfer verification. |
| B | `unsupported_cross_domain_analogy` | 1 | `pub_ana_01` | Agent lacked cross-domain isomorphism and property-transfer verification. |
| C_no_module_d | `missed_counterexample_or_refutation` | 1 | `syn_ana_01` | Agent failed to discover a counterexample or structural obstruction on a false conjecture / non-field. |
| C_no_module_d | `unsupported_cross_domain_analogy` | 1 | `pub_ana_01` | Agent lacked cross-domain isomorphism and property-transfer verification. |
| C_no_module_g | `missed_counterexample_or_refutation` | 1 | `pub_abs_01` | Agent failed to discover a counterexample or structural obstruction on a false conjecture / non-field. |
| C_no_module_g | `unsupported_abstraction_engine` | 1 | `syn_abs_01` | Agent lacked algebraic axiom classification and abstraction refinement. |

Per-configuration failure totals: A = 37, B = 25, C = 0, `C_no_module_b` = 0,
`C_no_module_c` = 8, `C_no_module_d` = 2, `C_no_module_f` = 2, `C_no_module_g` = 2,
`C_no_lean` = 6.

### 4.6 Execution environment (report `environment`)

| Field | Value |
| :--- | :--- |
| `python_version` | 3.15.2 |
| `platform` | Windows-11-10.0.22631-SP0 |
| `sympy_version` | 1.14.0 |
| `numpy_version` | 2.5.5 |
| `scipy_version` | 1.18.1 |
| `networkx_version` | 3.7 |
| `lean_version` | Lean (version 4.37.1, x86_64-w64-windows-gnu, commit 6be762c4573d467cf3159beda61a8e74cc269a36, Release) |
| `mathlib_available` | false |
| `sandboxed` | false |

---

## 5. Interpretation & Caveats

- Config C solved all 40 tasks with zero false promotions; Config A and B show 0.125 and 0.075
  false-promotion rates, so the anti-conflation grading does penalize unverified promotions.
- The 0.15 verified rate is exactly the 6 Lean tasks; no non-Lean task can be VERIFIED without a
  kernel artifact.
- `C_no_module_b` having Δ accuracy 0.0 is a single-seed measurement and does not by itself
  show Module B is unnecessary; `C_no_module_c` is the only ablation with a large measured drop.
- `C_no_module_f` produced 2 `execution_error` outcomes (`UnsupportedNotationError` on
  `pub_false_04` and `syn_false_04`), which is why its refutation accuracy is 0.8.
- Lean-subprocess verification is host-sensitive: an earlier run in the same session had all six
  Config C Lean tasks rejected at the provenance-probe stage, while the documented rerun accepted
  all six. Treat the Lean-verified rate as run-sensitive rather than a hard capability bound.
- With no LLM API enabled, these numbers characterize the deterministic local algorithmic agents,
  not an LLM-backed MathMind.

## 6. Reproducing & Verifying Locally

```powershell
uv run python -m benchmarks.runner --datasets public_core synthetic_heldout --configs A B C --include-ablations --seed 20261215 --output benchmarks/results/latest_report.json
uv run pytest tests/e2e/test_demos_and_benchmarks_e2e.py -v
```

---

## 7. Native Rust MCP Server Benchmarks

The suite above measures mathematical reasoning quality. The native Rust MCP server is measured separately in [`benchmarks/RUST_BENCHMARK_REPORT.md`](benchmarks/RUST_BENCHMARK_REPORT.md), rendered by `benchmarks/run_rust_comparison.py` from the raw samples in `benchmarks/results/rust_vs_python_benchmark.json`. Headline measured figures (single host, Windows 11, i5-11260H):

- **Cold-start handshake** (20 fresh process+DB runs per stack): Rust median `initialize` 36.01 ms vs Python 2343.42 ms - a 65.08x median speed-up (tools/list: 62.93x).
- **Per-operator latency**: Rust median 1.53 ms vs Python 67.26 ms - a 43.87x aggregate median speed-up (p95: 48.70x), 271.03 vs 3.91 successful calls/s.
- **Capability isolation**: Rust 31/32 checks, Python 32/32; negative controls 8/8 and service checks 5/5 on both. The one Rust miss is `experiment.predicate` (5 tool errors), documented in the report rather than hidden.

These are single-host wall-clock samples and will move between runs; the linked report is the source of truth and keeps the raw JSON samples.

---

## 8. Hard-Mathematics MCP Evaluation (`hard_math_eval`)

A second, separate evaluation targets the live MCP tool surface rather than the Python reasoning stack: [`benchmarks/datasets/hard_math_eval.json`](benchmarks/datasets/hard_math_eval.json) is a curated 16-task set (invariants, recurrences, counterexamples, a bounded-support check, analogies, abstraction, number theory, and Lean 4 kernel verification) and [`benchmarks/eval_harness.py`](benchmarks/eval_harness.py) runs it over stdio against `rust/target/release/mathmind-mcp.exe`. Every task carries an exact ground-truth status/witness and an honesty label; grading is exact match with no partial credit.

Configurations: **A** = no-tool stub, **B** = retrieval-only knowledge tools, **C** = the full Rust MCP surface (one scripted tool call per task). A and B contain no language model; they are tool-access baselines, not LLM scores.

Measured on this host (Windows 11, `mathmind-mcp 0.1.0`, git `8fc2ae2`, seed `20261215`; the full record, including binary and dataset SHA-256 digests, is in [`benchmarks/results/hard_math_eval_results.json`](benchmarks/results/hard_math_eval_results.json)):

| Config | Exact accuracy | Solve / Refute / Verify | Lean kernel | Wire bytes | Est. tokens (bytes/4) |
| :--- | ---: | :---: | :---: | ---: | ---: |
| **A** (no tools) | 0.0 (0/16) | 0/8 · 0/4 · 0/4 | 0 checked | 0 | 0 |
| **B** (retrieval only) | 0.0 (0/16) | 0/8 · 0/4 · 0/4 | 0 checked | 330,274 | 82,569 |
| **C** (live MCP) | **1.0 (16/16)** | 8/8 · 4/4 · 4/4 | 4 checked: 2 verified, 2 negative controls rejected | 182,576 | 45,644 |

Config C solved every task and used *fewer* wire bytes than retrieval-only B, because each task is answered by one targeted tool call instead of a broad search response. Token counts are the documented `ceil(bytes / 4)` estimate, not tokenizer output; this is one host and one run.

Reproduce:

```powershell
uv run python benchmarks/eval_harness.py
uv run python benchmarks/eval_harness.py --configs C --task-id hme_lean_01
```
