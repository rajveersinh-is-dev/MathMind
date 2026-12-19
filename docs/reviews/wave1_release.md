# Wave 1 Release & Benchmark Audit

**Project**: MathMind (`C:\Users\davea\OneDrive\Desktop\MathMind`)
**Audit date**: 2026-12-19
**Auditor**: Release & Benchmark Auditor (OpenCode)
**Scope**: `benchmarks/`, `demos/`, `tests/`, `examples/`, `scripts/`, `.github/workflows/ci.yml`, `README.md`, `BENCHMARKS.md`, `LIMITATIONS.md`, `docs/ISSUE_LEDGER.md`, plus adjacent release artifacts.
**Mode**: Review-only. No source files were modified. This document is the only file created by the audit.

---

## 0. Verdict

**NOT RELEASE-READY.**

The implementation is substantial and the local suite passes, but the release gate cannot be accepted:

1. CI is red: `ruff` reports 3 import-order errors in `examples/`.
2. There is no Git repository, no commit history, and no `FINAL_REPORT.md`, although the milestone plan and `CONTRIBUTING.md` require them.
3. The benchmark's headline claim (Config C = 100% accuracy, 15% Lean verification yield) is not yet scientifically supportable as stated: Lean tasks hand the complete proof to the agent, and ablation deltas are partly produced by the grading rule rather than by measured capability loss.
4. A real orchestrator crash (`UnsupportedNotationError`) is hidden inside the `C_no_module_f` ablation as 8 "execution errors".

No Critical defect (anti-conflation breach, sandbox escape, fabricated metric) was observed. The blocking issues are High severity.

| Severity | Open findings | Release impact |
| :--- | :---: | :--- |
| **Critical** | 0 | None observed |
| **High** | 7 | Blocks release |
| **Medium** | 16 | Should be fixed or explicitly waived before release |
| **Low** | 8 | Cleanup / documentation |

---

## 1. Reproduced Evidence

All checks below were executed in this audit against the current working tree.

| Check | Command | Result |
| :--- | :--- | :--- |
| Ruff lint | `uv run ruff check backend tests benchmarks demos examples` | **FAIL (exit 1)**: 3 × `I001` in `examples/` |
| Backend tests | `uv run pytest tests/ -q --tb=short` | **PASS**: `66 passed in 257.40s`, 1 warning (`pytest-asyncio` loop-scope deprecation) |
| Frontend typecheck | `npm run typecheck` (`frontend/`) | **PASS** |
| Frontend tests | `npm test -- --run` (`frontend/`) | **PASS**: 15 tests in 4 files |
| Lean workspace | `lake build` (`lean_workspace/`) | **PASS**: `Build completed successfully (7 jobs)` |
| Dataset integrity | generator rerun + fingerprint comparison | 20 public + 20 held-out tasks; checked-in `synthetic_heldout.json` equals generator output; 0 stored/computed fingerprint mismatches; seed-vs-eval overlap 0 |
| Benchmark reports | `benchmarks/results/latest_report.json`, `rep_9fae71cc4c38.json`, `rep_99331c92bc10.json` | Two runs present; `latest_report.json` is byte-identical to `rep_9fae71cc4c38.json` (SHA-256 `F24D749C…60EB`) |

Environment observed during the audit: Python 3.15.2, `mcp 2.3.0`, `sympy 1.14.0`, `numpy 2.5.5`, `scipy 1.18.1`, `networkx 3.7`, `fastapi 0.168.1`, `pydantic 2.14.4`, `sqlalchemy 2.1.10`, `pytest 9.2.0`, `ruff 0.17.7`, Node/Vitest from `frontend/package.json`. Host default Lean is now **4.37.1**, while `lean_workspace/lean-toolchain` pins **v4.37.0**.

---

## 2. Benchmark Results Snapshot (from `benchmarks/results/latest_report.json`)

40 tasks = `public_core` (20) + `synthetic_heldout` (20); seed 20261215.

| Config | Accuracy | Solved | Lean verified | Refutation acc. | False promotion | Mean latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| A — Baseline | 0.075 | 3/40 | 0.00 | 0.30 | 0.125 | 0.272 ms |
| B — Retrieval | 0.375 | 15/40 | 0.00 | 0.60 | 0.075 | 4.640 ms |
| C — MathMind | **1.000** | 40/40 | 0.15 (6) | 1.00 | 0.000 | 553.040 ms |

| Ablation | Accuracy | Δ accuracy vs C | Δ verified vs C |
| :--- | :---: | :---: | :---: |
| `C_no_module_b` (`search_representations`) | 0.80 | −0.20 | 0.00 |
| `C_no_module_c` (`discover_invariants`) | 0.80 | −0.20 | 0.00 |
| `C_no_module_d` (`transfer_analogy`) | 0.95 | −0.05 | 0.00 |
| `C_no_module_f` (`attack_conjecture`) | 0.80 | −0.20 | 0.00 |
| `C_no_module_g` (`abstract_problem`, `refine_abstraction`) | 0.95 | −0.05 | 0.00 |
| `C_no_lean` | 0.85 | −0.15 | −0.15 |

C is saturated at 100%; every ablation delta is exactly the fraction of tasks whose `requires_operator` field names a disabled operator. The second report (`rep_99331c92bc10.json`) has identical summary metrics and only different latencies, so the harness is deterministic at metric level but the latency column is noise (~10% run-to-run).

No fabricated numbers were found: every metric is computed from recorded `AgentTaskOutcome` rows in `benchmarks/runner.py::_compute_metrics`.

---

## 3. Findings

### 3.1 Critical

**None observed.** The anti-conflation path is exercised by tests and by `scripts/clean_room_verify.ps1`, and Config C shows zero false promotions in the checked-in report. No evidence of a sandbox escape, unverified tier promotion, or invented benchmark number was found in this audit.

---

### 3.2 High

#### H-01 — CI is red on Ruff import ordering in `examples/`

- **Evidence**: `uv run ruff check backend tests benchmarks demos examples` exits 1 with three `I001` errors:
  - `examples/antigravity/verify_antigravity.py:3`
  - `examples/generic_mcp_client/mcp_client_demo.py:3`
  - `examples/opencode/verify_opencode.py:3`
- `.github/workflows/ci.yml:35` runs exactly this command, so the backend-tests job fails on every push/PR.
- **Cause**: `from mcp import ClientSession` is placed before `from mcp.client.stdio import ...`; isort wants the `mcp.client.stdio` import first (both in `examples/` and in `tests/mcp/test_mcp_server.py` style).
- **Action**: run `uv run ruff check --fix examples` (or reorder manually), re-run the full CI lint command, and add the examples directory to a pre-commit/local gate.

#### H-02 — Lean benchmark tasks hand the complete proof to the agent

- **Evidence**: `benchmarks/datasets/public_core.json` (`pub_lean_01`–`pub_lean_03`) and `benchmarks/datasets/synthetic_heldout.json` (`syn_lean_01`–`syn_lean_03`) each contain a finished `lean_spec.lean_source`. `benchmarks/agents.py:830-839` reads `lean_spec["lean_source"]` and submits it verbatim to `verify_lean_code`.
- **Impact**: the 15% "Lean verification yield" (`verified_rate = 6/40`) measures that the verifier works, not that the agent can reason or synthesize a proof. Configs A and B cannot pass these tasks at all because they never call Lean, so part of the A/B/C gap is structural rather than reasoning-based. The metric name in `BENCHMARKS.md:48` ("Lean Verification Yield") overstates what is measured.
- **Action**: (a) provide the statement/goal only, or a skeleton whose `sorry` is rejected, and require the agent to produce the proof; (b) until then, report Lean tasks in a separate "verifier pipeline" table and exclude them from agent accuracy; (c) add a test that fails if a benchmark task ships a complete proof in `lean_source`.

#### H-03 — Ablation deltas are partly produced by the grading rule

- **Evidence**: `benchmarks/agents.py:418-419`:
  ```python
  if disabled_operators and req_op and req_op in disabled_operators:
      return False, false_promotion, f"ablation_disabled_{req_op}"
  ```
  This marks a task failed solely because the dataset's `requires_operator` names a disabled operator, before any real outcome is considered.
- **Impact**: observed deltas match task counts exactly: `C_no_module_b` loses all 8 tasks requiring `search_representations`; `C_no_module_c` 8/8 `discover_invariants`; `C_no_module_d` 2/2 `transfer_analogy`; `C_no_module_g` 2/2 `abstract_problem` (disabling `refine_abstraction` is not attributed to any task). The ablation table therefore demonstrates the dataset's metadata, not the marginal value of the module.
- **Action**: remove the short-circuit and grade ablations on actual agent output; keep capability attribution as a separate diagnostic column. If an operator is required, the task should fail because the agent truly cannot solve it, not because the harness declares it failed.

#### H-04 — Real orchestrator crash masked as `C_no_module_f` execution errors

- **Evidence**: reproduced directly on `pub_false_01` with `disabled_operators={'attack_conjecture'}`:
  ```
  predicted: ERROR
  failure: execution_error
  error: UnsupportedNotationError: Unsupported domain 'integers'; expected one of
         ('expression', 'equation', 'sequence', 'recurrence', 'matrix', 'graph',
          'set_relation', 'combinatorics')
  ```
  Root cause: `backend/mathmind/orchestrator/engine.py:183` passes `ctx.domain_hint` straight into `search_representations` input:
  ```python
  out = {"domain": ctx.domain_hint or "auto", "payload": payload, "max_depth": 2}
  ```
  whereas `analyze_structure` has an allow-list at `engine.py:159-170`. With Module F disabled, the orchestrator selects `search_representations` on a task whose domain is `integers`, and Module A rejects the domain.
- **Impact**: 8 of 40 `C_no_module_f` outcomes are `execution_error` in the report, not attributable capability loss; the same latent crash can occur in Config C whenever `attack_conjecture` is not selected (budget, ordering, or classifier variation).
- **Action**: normalize/validate the domain for every operator input builder (shared allow-list or per-operator domain mapping), surface a clean `INCONCLUSIVE` instead of an exception, and add a regression test that orchestrates a false-conjecture task with `attack_conjecture` disabled.

#### H-05 — No Git repository or commit history

- **Evidence**: no `.git` in the project tree; the environment reports "Is directory a git repo: no". `scripts/atomic_commits.ps1` defines an M1–M9 atomic commit plan and `CONTRIBUTING.md:42-46` mandates milestone commits, but none exist.
- **Impact**: no release provenance, no way to reproduce the exact tree that produced `benchmarks/results/*.json`, no rollback or review history. The claimed milestone process is not verifiable.
- **Action**: `git init`, commit the M1–M9 milestones using the existing plan (`.gitignore` already excludes `.venv/`, `frontend/node_modules/`, `data/`, caches), tag the release, and record the commit hash in `FINAL_REPORT.md`.

#### H-06 — `FINAL_REPORT.md` is missing

- **Evidence**: not present at the repository root. It is explicitly required by `CONTRIBUTING.md:13` ("`FINAL_REPORT.md` must reflect real measured executions only") and by the M9 entry of `scripts/atomic_commits.ps1:109-113`.
- **Impact**: the release has no consolidated, auditable statement of measured results, environment, verification counts, and known limitations.
- **Action**: create `FINAL_REPORT.md` from the checked-in benchmark report, the test/lint/build evidence in this review, the Lean workspace build, frontend results, and the open findings list. Never copy unmeasured numbers into it.

#### H-07 — Lean verification is not exercised by CI

- **Evidence**: the `backend-tests` job (`.github/workflows/ci.yml:11-40`) does not install Lean. `tests/integration/test_lean_verification.py:14-17` skips when `resolve_lean_executable()` is `None`; the Lean branches in `tests/mcp/test_mcp_server.py:118-134` and `tests/api/test_rest_api.py:235,278` are conditional. The separate `lean-verification` job only runs `lake build`; it never invokes `lean_backend.py`.
- **Impact**: a regression in the 4-stage verifier (statement matching, axiom audit, forbidden constructs) would leave CI green. This is the trust-critical component.
- **Action**: run the Lean integration tests in a CI job that has elan/Lean installed (or merge the Lean build job with a pytest step), and fail CI if the Lean tests skip when Lean is expected.

---

### 3.3 Medium

#### M-01 — Benchmark saturation and missing statistics

- **Evidence**: C = 40/40 (1.0); one seed; n = 40; no confidence intervals, no repeated runs, no per-category summary metrics. A one-task difference is 2.5 percentage points, larger than several reported ablation deltas.
- **Impact**: the suite cannot discriminate further improvement in C, and the A/B/C differences are not tested for significance.
- **Action**: add harder tasks, report Wilson/bootstrap intervals, run multiple seeds, and add a per-category breakdown.

#### M-02 — "Non-leaking" is only exact-fingerprint non-duplication

- **Evidence**: `benchmarks/datasets/__init__.py:72-105` checks only SHA-256 structural fingerprints. All 40 Config-B tasks retrieved at least one seed item in `latest_report.json`. Concrete semantic overlap: `benchmarks/datasets/prior_knowledge_seed.json:221-235` states "Z/mZ is a field iff m is prime; composite m admits zero-divisors", while `pub_abs_01` (Z/6Z) and `syn_abs_01` (Z/5Z) ask exactly that classification; `prior_knowledge_seed.json:177-201` encodes boundary probes `[0,-1,1,-2,2]` that directly target the false-conjecture tasks.
- **Impact**: the leakage guarantee is weaker than the word "non-leaking" suggests. Different wording of the same mathematical content passes the check.
- **Action**: rename the guarantee to "zero exact canonical-form overlap"; add semantic/answer-overlap checks; design the seed independently of the evaluation tasks or document the intended prior-knowledge overlap explicitly.

#### M-03 — `synthetic_heldout` is a template replicate, not a held-out distribution

- **Evidence**: `benchmarks/datasets/generator.py:51-430` produces exactly the same 7-category composition as `public_core` (4 algebraic, 3 recurrence, 4 invariant, 4 false, 1 analogy, 1 abstraction, 3 Lean) and encodes `expected_status`, `expected_keywords`, `requires_operator`, and even `expected_counterexample`. The generator and seed are in the repo and documented in `BENCHMARKS.md:16`.
- **Impact**: "held out from design-time tuning" (`BENCHMARKS.md:16`) is not supported; it is an in-distribution second draw from the same templates, so it measures template robustness, not generalization.
- **Action**: describe it as an in-distribution replicate; add a genuinely out-of-distribution split (new domains/operators/templates) if generalization is claimed.

#### M-04 — Grading accepts status-only and keyword-only evidence

- **Evidence**: `benchmarks/agents.py:393-450` (`_evaluate_outcome`) grades on `expected_status`, category, `requires_operator`, and substring keywords. `expected_counterexample` is present in the datasets but never consumed anywhere outside `benchmarks/datasets/generator.py`. For expected `CANDIDATE`, a predicted `VERIFIED` is counted solved even when `lean_verified` is false (it only sets `false_promotion`); for expected `REFUTED`, any predicted `REFUTED` is accepted without validating the witness.
- **Impact**: accuracy can be 100% while false promotions are nonzero; a wrong counterexample still counts as a correct refutation; keyword lists contain generic tokens such as `"0"`, so a summary can match accidentally.
- **Action**: exclude false promotions from `solved`; validate the returned counterexample against the expected witness (or independently check it); require operator-specific structural evidence instead of substring matching.

#### M-05 — Benchmark report provenance is not auditable

- **Evidence**: `retrieved_seed_ids` in `benchmarks/results/latest_report.json` are random SQLite row IDs (`ki_44fb3c56e294466b`, …), while the seed file uses stable IDs (`seed_alg_square_sum`, …) and the isolated DB is deleted after the run. Reports also embed a random `report_id` UUID and `created_at`, so no two runs are byte-identical. There is no recorded command line or environment manifest beyond the `environment` block.
- **Impact**: a reader cannot tell which prior knowledge influenced which task or reproduce a report exactly.
- **Action**: store the stable seed ID in the knowledge payload/result, keep the run command and seed-DB manifest in the report, and separate volatile fields if byte-reproducibility is desired.

#### M-06 — UCB1 learning is reset before every Config-C task

- **Evidence**: `benchmarks/runner.py:186-187` and `204-205` execute `DELETE FROM operator_executions` before each C/ablation task.
- **Impact**: the adaptive/persistent learning claim is not measured across tasks; each task starts with empty telemetry (learning can only happen within one task).
- **Action**: either keep telemetry across tasks (and report its effect), or document explicitly that the benchmark measures a per-task cold-start orchestrator.

#### M-07 — Benchmark documentation is stale relative to the checked-in reports

- **Evidence**: `BENCHMARKS.md:1-4` and `46-55` say "Draft", "Pending M9", and every result cell is a placeholder, while `benchmarks/results/latest_report.json` contains complete A/B/C and ablation metrics. `README.md:88` repeats "Draft — final numbers in M9". `docs/ISSUE_LEDGER.md:31-45` and `docs/DEVELOPMENT_LOG.md:82-84` say M8/M9 are pending, while 66 backend tests pass and two benchmark reports exist.
- **Impact**: readers get the impression no measurements exist; the documents cannot be used as release evidence.
- **Action**: populate `BENCHMARKS.md` from the measured report (with the H-02/H-03 caveats), update the ledger/log statuses, and remove "Pending M9" once the review cycles are closed.

#### M-08 — A benchmark run pollutes the repository even in "clean-room" mode

- **Evidence**: `benchmarks/runner.py:275` always calls `self._persist_report(report)`, and `284-290` write `benchmarks/results/<report_id>.json` and `benchmarks/results/latest_report.json` regardless of the CLI `--output` path. `scripts/clean_room_verify.ps1:5` claims to validate "without polluting the repository", but its benchmark step at `280-285` still overwrites the checked-in latest report.
- **Impact**: clean-room verification changes tracked files and makes the report stale/ambiguous; the two checked-in report files are evidence of this behavior.
- **Action**: add a `--no-persist`/results-dir option and use it in clean-room runs; assert the working tree is unchanged after the script.

#### M-09 — CI does not run the full release surface

- **Evidence**: `.github/workflows/ci.yml` runs lint + pytest + frontend + Lean build. It never executes `examples/**`, `demos/run_all_demos.py` as a CLI, the benchmark CLI with ablations, `scripts/clean_room_verify.ps1`, or any coverage measurement. The examples are advertised as "ready-to-run" in `examples/README.md:14-23` but are only linted (and currently fail lint).
- **Impact**: integration examples, demos as programs, benchmark persistence, and clean-room behavior can regress silently.
- **Action**: add a job (Windows + Ubuntu) for demos/benchmark CLI/examples and a manual or scheduled clean-room job; add `pytest-cov` with a floor.

#### M-10 — Host-specific absolute path is hard-coded in shipped code and docs

- **Evidence**: `backend/mathmind/core/config.py:26` and `:61` default to `C:\Users\davea\.elan\bin`; also `scripts/dev_backend.ps1:9`, `scripts/clean_room_verify.ps1:21`, `README.md:45`, `CONTRIBUTING.md:29`, `INSTALLATION.md:12,14,45,84`, `LIMITATIONS.md:10`.
- **Impact**: non-Windows/other-user installations depend on `shutil.which("lean")` fallbacks, and the docs are not portable.
- **Action**: default to `None`/PATH discovery, keep the env override (`MATHMIND_ELAN_BIN`), and use platform-neutral instructions in docs.

#### M-11 — No `LICENSE` file

- **Evidence**: repository root contains no `LICENSE`. `pyproject.toml` also declares no `license` field.
- **Impact**: the project cannot be safely redistributed or contributed to under a clear legal basis.
- **Action**: add the chosen license and reference it in `README.md` and `pyproject.toml`.

#### M-12 — References documentation does not track the benchmark citations

- **Evidence**: `BENCHMARKS.md:15` claims public-core citations are "tracked in `docs/REFERENCES.md`", but citations used in `benchmarks/datasets/public_core.json` (Euler, Sophie Germain, Brahmagupta/Fibonacci, Nicomachus, Manna & Pnueli, Diestel, Dummit & Foote, Horn & Johnson, Gelbaum & Olmsted, Polya) are absent. `docs/REFERENCES.md:62` also contains an editing artifact: "composite at n = 41 = 41^2 and n = 40 implies 1601 wait: n=41 implies 41^2".
- **Impact**: the bibliography is incomplete and visibly unpolished.
- **Action**: add the missing citations, correct the Euler-polynomial sentence (prime for 0 ≤ n ≤ 40; 1681 = 41² at n = 41), and remove the "wait:" artifact.

#### M-13 — Test depth is not enforced and the benchmark E2E assertions are weak

- **Evidence**: 66 backend tests, no coverage measurement or threshold. `tests/e2e/test_demos_and_benchmarks_e2e.py:46-72` only asserts that C accuracy ≥ B, that C false-promotion is 0, and that ablation metrics exist; it does not pin ablation deltas, failure-analysis content, or rerun determinism.
- **Impact**: the suite can pass while benchmark semantics regress (as H-03/H-04 show).
- **Action**: add coverage with a floor; assert exact summary metrics for a fixed small run; add regression tests for the grading rules and the domain crash.

#### M-14 — Toolchain and dependency drift

- **Evidence**:
  - `.python-version` says `3.15`, while `.github/workflows/ci.yml:28-32` installs Python 3.12 and then runs `uv sync --dev` (which follows `.python-version`); `uv sync` is not `--frozen`.
  - Docs and the report say Lean 4.37.0 (`LIMITATIONS.md:10`, `docs/ISSUE_LEDGER.md:23`, `docs/DEVELOPMENT_LOG.md:11`, report `environment.lean_version`), but the host default is now Lean 4.37.1; only `lean_workspace/lean-toolchain` pins v4.37.0.
  - `pyproject.toml:19` declares `mcp>=2.0.0` while the code and docs target the 2.3.0 API.
- **Impact**: CI may silently resolve a different Python/MCP/Lean version than the documented one; results are less reproducible.
- **Action**: align `.python-version` with CI (or remove it), use `uv sync --frozen`, tighten `mcp` to `>=2.3,<3`, and record the resolved Lean toolchain in report metadata instead of hard-coding 4.37.0 in prose.

#### M-15 — Configs A/B are not a clean retrieval ablation

- **Evidence**: `benchmarks/agents.py:458-502` (A) probes only `{1,2,3}`; `510-621` (B) additionally uses seed-derived boundary probes, domain-specific primality logic, and a SymPy expansion path. B therefore differs from A by more than retrieval.
- **Impact**: the A→B delta cannot be attributed to retrieval alone, and the A/B/C ladder conflates several design changes.
- **Action**: define B as A + retrieval only (same probe set), and move the extra heuristics to separate ablations.

#### M-16 — Regression tests reference `ISS-007`, which is absent from the issue ledger

- **Evidence**: `tests/regression/test_regressions.py:106,128` (`test_regression_iss007_*`) while `docs/ISSUE_LEDGER.md` ends at `ISS-006`.
- **Impact**: the persistent defect record is incomplete, which undermines the release-gate requirement of zero unresolved High/Critical issues.
- **Action**: add `ISS-007` (pipe-drain deadlock over 4 KB) with severity, reproduction, and resolution, or renumber the tests.

---

### 3.4 Low

#### L-01 — `pytest-asyncio` deprecation warning on every run

- **Evidence**: `pytest` warning: configuration option `asyncio_default_fixture_loop_scope` is unset. `pyproject.toml:37-40` does not set it.
- **Action**: set `asyncio_default_fixture_loop_scope = "function"` (or the intended scope) in `[tool.pytest.ini_options]`.

#### L-02 — `SPEC.md` is referenced but absent

- **Evidence**: `docs/DEVELOPMENT_LOG.md:7,13` says `SPEC.md` was authored and frozen; no `SPEC.md` exists in the tree.
- **Action**: add it or remove the references.

#### L-03 — No changelog, release notes, or version tag

- **Evidence**: `pyproject.toml` version is `0.1.0`; there is no `CHANGELOG.md` and no Git tag (no Git at all).
- **Action**: add release notes and tag once H-05 is resolved.

#### L-04 — Frontend test depth is thin relative to the 10 views

- **Evidence**: 15 Vitest tests in `frontend/src/__tests__/` for 10 views; typecheck and tests pass.
- **Action**: add per-view rendering/interaction tests for the remaining views and API error states.

#### L-05 — Local/generated artifacts are present in the tree

- **Evidence**: `data/mathmind.db`, `.pytest_cache/`, `.ruff_cache/`, `frontend/dist/`, `frontend/node_modules/`, `.venv/`, and `__pycache__/` directories. `.gitignore` covers most of them, but no Git repository exists to enforce it.
- **Action**: initialize Git (H-05) and verify `git status` is clean apart from intended sources.

#### L-06 — `--seed` does not regenerate benchmark datasets

- **Evidence**: `benchmarks/runner.py` loads static JSON from `benchmarks/datasets/`; the CLI seed only flows into operator/orchestrator randomness. `BENCHMARKS.md:16` and `:19` imply the seed governs the held-out split and the runs.
- **Action**: document that datasets are fixed files generated by `benchmarks/datasets/generator.py --seed`, or regenerate them from the run seed.

#### L-07 — Lean-path orchestration exceptions are swallowed

- **Evidence**: `benchmarks/agents.py:822-824` catches any exception during Lean task orchestration and sets `predicted = CANDIDATE` with "Prepared Lean 4 candidate."
- **Impact**: real orchestrator failures on Lean tasks look like benign candidates in the report.
- **Action**: record the exception in `error`/`failure_category` or at least in the summary, and add a test.

#### L-08 — Timing metadata is noisy and `sandboxed` is under-reported

- **Evidence**: the two identical reports differ by ~10% in `avg_duration_ms`; `benchmarks/runner.py:244` calls `build_execution_environment()` with the default `sandboxed=False` (`backend/mathmind/core/reproducibility.py:106`), although operator executions are sandboxed.
- **Action**: report medians over repeated runs, warm up before timing, and set `sandboxed` from the actual execution mode.

---

## 4. Benchmark Rigor Assessment

### 4.1 Non-leaking datasets

**What is actually verified**: exact SHA-256 `structural_fingerprint` disjointness between `prior_knowledge_seed.json` and each evaluation split (`benchmarks/datasets/__init__.py:72-105`), plus a runtime refusal in `benchmarks/runner.py:156-161` and `benchmarks/agents.py:122-126`. This passes (0 overlaps over 16 seed + 40 evaluation items).

**What is not verified**:
- Semantic/answer overlap (M-02) — the seed states the modular-ring criterion and falsification probe strategy that the evaluation tasks use.
- `public_core` vs `synthetic_heldout` disjointness, although `benchmarks/datasets/__init__.py:24-29` claims it; the audit measured 0 overlapping fingerprints, but no test enforces it.
- Independence from design-time tuning (M-03) — the generator encodes expected statuses, keywords, and required operators.

**Verdict**: the dataset plumbing is sound and reproducible (the generator rerun matches the checked-in file exactly), but the "non-leaking/held-out" language is stronger than the evidence.

### 4.2 Ablations

The ablation harness is real (it re-runs orchestration with operators removed, using `_run_ablation_orchestration` in `benchmarks/agents.py:629-759`), but:
- Deltas are partly definitional (H-03).
- `C_no_module_f` measures a crash, not a capability loss (H-04).
- `C_no_module_g` disables two operators but only `abstract_problem` is attributable; `refine_abstraction` has no required task.
- The ablation path duplicates the orchestrator loop and imports private helpers (`_build_operator_input`, `_init_context`, `_update_context_from_output`), so it can silently drift from `orchestrate_reasoning`.

**Verdict**: ablations are a useful diagnostic skeleton, not yet valid causal evidence.

### 4.3 Failure analysis

`benchmarks/runner.py:102-130` aggregates real unsolved outcomes by `(config, failure_category)`, which is a good design. Weaknesses:
- Categories are assigned by the same grading rule that H-03 criticizes, so they can restate the metadata rather than explain a failure.
- `execution_error` hides the concrete `UnsupportedNotationError` (H-04); the report has the error string in `task_results` but the aggregate analysis does not surface it.
- No root-cause grouping, severity, or near-miss analysis; Config C has no failures at all because the suite is saturated (M-01).

### 4.4 Statistical validity

- n = 40, single seed, no repeats, no intervals (M-01).
- Latency is not warmed up and varies ~10% between identical runs.
- Determinism at metric level is good (two reports agree exactly), but that also means no variance information.

---

## 5. Missing Deliverables Checklist

| Deliverable | Status | Evidence | Severity |
| :--- | :--- | :--- | :--- |
| `FINAL_REPORT.md` | **Missing** | Required by `CONTRIBUTING.md:13`, `scripts/atomic_commits.ps1:109-113` | High |
| Git repository + M1–M9 commits | **Missing** | No `.git`; plan exists in `scripts/atomic_commits.ps1` | High |
| `LICENSE` | **Missing** | Not in root; no license field in `pyproject.toml` | Medium |
| `BENCHMARKS.md` measured results | **Missing/Stale** | Placeholders at `BENCHMARKS.md:46-55`; report exists | Medium |
| `docs/ISSUE_LEDGER.md` review cycles 1 & 2 | **Pending** | Placeholders at lines 31-45 | Medium |
| `docs/DEVELOPMENT_LOG.md` M8/M9 completion | **Pending** | `DEVELOPMENT_LOG.md:82-84` | Medium |
| `SPEC.md` | **Missing** | Referenced in `DEVELOPMENT_LOG.md:7,13` | Low |
| `CHANGELOG.md` / release tag | **Missing** | No file, no tag | Low |
| `docs/reviews/wave1_release.md` | **Created by this audit** | This file | — |

---

## 6. Docs vs Implementation Drift

| Document | Claim | Actual state | Severity |
| :--- | :--- | :--- | :--- |
| `BENCHMARKS.md:1-4,46-55` | Draft; results pending M9 | Full A/B/C + ablation report exists | Medium |
| `README.md:88` | Benchmarks draft, numbers in M9 | Same | Medium |
| `docs/ISSUE_LEDGER.md:31-45` | M8/M9 pending; review cycles TBD | 66 backend tests pass; two benchmark reports | Medium |
| `docs/DEVELOPMENT_LOG.md:82-84` | M8/M9 pending | Same | Medium |
| `docs/ISSUE_LEDGER.md:18-27` | Ledger complete through ISS-006 | Regression tests reference ISS-007 | Medium |
| `BENCHMARKS.md:15` | Public-core citations tracked in `docs/REFERENCES.md` | Most citations absent | Medium |
| `LIMITATIONS.md:10`, `ISSUE_LEDGER.md:23`, `DEVELOPMENT_LOG.md:11` | Lean 4.37.0 | Host default now 4.37.1; workspace pins 4.37.0 | Medium |
| `README.md:45`, `INSTALLATION.md`, `CONTRIBUTING.md:29` | `C:\Users\davea\.elan\bin` | Host-specific absolute path | Medium |
| `README.md:86` | MCP 18 tools, 2 resources | Verified: 18 tools, 2 resources | No drift |
| `README.md:30-32` | 11 operators, 10 frontend views | Verified by registry/tests | No drift |
| `scripts/clean_room_verify.ps1:5` | No repository pollution | Benchmark run writes into `benchmarks/results/` | Medium |
| `docs/REFERENCES.md:62` | Euler polynomial citation | Contains an editing artifact ("wait:") | Low |

---

## 7. Release Gate Action Plan (ordered)

1. **Fix CI (H-01)**: `uv run ruff check --fix examples`; confirm the exact CI command exits 0.
2. **Create provenance (H-05)**: `git init`, commit M1–M9 atomically, tag the release.
3. **Fix benchmark validity (H-02, H-03)**: stop shipping complete Lean proofs; grade ablations on real outcomes. Then rerun the benchmark and regenerate both reports.
4. **Fix the orchestrator crash (H-04)**: domain normalization in `_build_operator_input`; regression test.
5. **Make Lean verification CI-enforced (H-07)**.
6. **Write `FINAL_REPORT.md` (H-06)** from measured evidence, including this review's open findings.
7. **Sync docs (M-07, M-12, M-14, M-16)**: `BENCHMARKS.md`, `README.md`, `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`, `docs/REFERENCES.md`, version paths.
8. **Add `LICENSE` (M-11)** and decide the dependency/toolchain pins (M-14).
9. **Close or explicitly waive every remaining Medium** before the second review cycle; the ledger gate requires two consecutive cycles with zero unresolved Critical/High.

Re-run this audit after steps 1–5; the benchmark section should be re-reviewed against a fresh report, not the checked-in one.

---

## Appendix A — Exact failure snippets

Ruff (exit 1):

```
I001 [*] Import block is un-sorted or un-formatted
  --> examples\antigravity\verify_antigravity.py:3:1
I001 [*] Import block is un-sorted or un-formatted
  --> examples\generic_mcp_client\mcp_client_demo.py:3:1
I001 [*] Import block is un-sorted or un-formatted
  --> examples\opencode\verify_opencode.py:3:1
Found 3 errors.
```

Reproduction of H-04 (`pub_false_01`, `C_no_module_f`):

```
predicted: ERROR
failure: execution_error
error: UnsupportedNotationError: Unsupported domain 'integers'; expected one of
       ('expression', 'equation', 'sequence', 'recurrence', 'matrix', 'graph',
        'set_relation', 'combinatorics')
```

Pytest warning:

```
PytestDeprecationWarning: The configuration option
"asyncio_default_fixture_loop_scope" is unset.
```

## Appendix B — Audit commands

```powershell
uv run ruff check backend tests benchmarks demos examples
uv run pytest tests/ -q --tb=short
npm run typecheck          # frontend/
npm test -- --run          # frontend/
lake build                 # lean_workspace/
uv run python -m benchmarks.datasets.generator   # determinism check (compared to checked-in JSON)
```

No source file was edited during this audit.
