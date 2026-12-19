# Cycle 3 Independent Release & Benchmark Audit

| Field | Value |
| :--- | :--- |
| **Project** | MathMind (`C:\Users\davea\OneDrive\Desktop\MathMind`) |
| **Cycle** | 3 (independent review after the Wave 6 repairs and Wave 7 documentation sync) |
| **Audit date** | 2026-12-19 |
| **Auditor** | Release & Benchmark Auditor (independent, Cycle 3) |
| **Scope** | `FINAL_REPORT.md`, `BENCHMARKS.md`, `SECURITY.md`, `LIMITATIONS.md`, `LICENSE`, `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`, `.github/workflows/ci.yml`, `benchmarks/results/latest_report.json` |
| **Mode** | Review-only. No repository source file was modified. This report is the only file created by this audit. |
| **Repo state** | Not a Git repository (no `.git`; commit hash unavailable) |
| **Platform** | Windows 11 (`Windows-11-10.0.22631-SP0`) |

---

## 0. Verdict

**Cycle 3 artifact audit: PASS** on artifact integrity, benchmark reproducibility, and the
test/lint gates, with **0 Critical and 0 new High findings**.

**Overall release: NOT RELEASE-READY.** The project's own release gate requires two
consecutive clean independent review cycles and Git commit/push provenance. Cycle 3 is not yet
complete across all six review roles, Cycle 4 has not been executed, and `H-05` (no Git
repository/commit history) remains open; the audit brief defers Git commit/push to the final
step after Cycle 4.

### 0.1 Severity summary

| Severity | Count | Detail |
| :--- | :---: | :--- |
| **Critical** | **0** | None observed |
| **High** | **1** | `H-05` only (known, brief-deferred; no new High finding) |
| **Medium** | **7** | `C3-R-M-01` … `C3-R-M-07` |
| **Low** | **6** | `C3-R-L-01` … `C3-R-L-06` |

The single High is the previously registered absence of Git provenance (`docs/ISSUE_LEDGER.md:244`,
`FINAL_REPORT.md:435`). It is counted because it blocks the final release by the project's own
gate, and is explicitly deferred by the audit brief. No new Critical or High defect was found in
the audited artifacts.

---

## 1. Scope, Method and Environment

### 1.1 Audited artifacts

1. `FINAL_REPORT.md`
2. `BENCHMARKS.md`
3. `SECURITY.md`
4. `LIMITATIONS.md`
5. `LICENSE`
6. `docs/ISSUE_LEDGER.md`
7. `docs/DEVELOPMENT_LOG.md`
8. `.github/workflows/ci.yml`
9. `benchmarks/results/latest_report.json`

Supporting artifacts were inspected only where an audited document makes a claim about them
(for example `docs/reviews/cycle2_*.md`, `benchmarks/datasets/*.json`, `backend/mathmind/**`,
`tests/**`, `frontend/**`).

### 1.2 Method

- Read every audited artifact in full.
- Recomputed every benchmark metric, split accuracy, ablation delta, axiom set and failure
  total directly from `benchmarks/results/latest_report.json` `task_results`,
  `summary_metrics`, `ablation_metrics` and `failure_analysis`; no number was taken from prose.
- Compared `latest_report.json` with every other checked-in `rep_*.json`.
- Re-ran the generator for `synthetic_heldout` and compared byte-for-byte; recomputed
  `structural_fingerprint` overlap between seed/public/held-out datasets.
- Ran the full backend suite, targeted Cycle-2 regressions, Ruff, `uv lock --check`, frontend
  typecheck and Vitest.
- Inspected the implementing code for every security, sandbox, Lean, persistence and
  authentication claim that could be checked statically.
- Cross-checked review counts and dispositions against `docs/reviews/cycle2_tech_review.md`
  and `docs/reviews/cycle2_release_review.md`.

### 1.3 Environment observed during this audit

| Item | Value |
| :--- | :--- |
| Python | 3.15.2 (`.venv`) |
| pytest | 9.2.0 |
| ruff | 0.17.7 |
| Node / npm | v26.14.0 / 11.21.3 |
| Vitest | 3.2.7 |
| Lean (host default) | 4.37.1 |
| `lean_workspace/lean-toolchain` | `leanprover/lean4:v4.37.0` |
| `mcp` | 2.3.0 |
| Mathlib | absent (`lean_workspace/.lake/packages/mathlib` does not exist) |
| `OPENAI_API_KEY` | absent |

### 1.4 What this audit did not run, and why

| Check | Status | Reason |
| :--- | :--- | :--- |
| `lake build` (standalone) | Not re-run | Build artifacts exist (`lean_workspace/.lake/build/lib/lean`); the Lean-backed tests ran and passed inside the full suite. Cycle-2 evidence records `lake build` PASS (7 jobs). |
| `scripts/clean_room_verify.ps1` | Not run | It rewrites `benchmarks/results/` through the benchmark step (`M-08`), which would mutate checked-in release evidence. |
| Benchmark CLI | Not run | Same persistence issue (`benchmarks/runner.py:280-302`); reproducibility was assessed by independent recomputation from the JSON instead. |
| GitHub Actions workflow | Not executed | No Git repository, remote, or CI run history exists (`H-05`). |
| LLM-backed evaluation | Not available | No LLM API key on the host; the benchmark evaluates deterministic local agents only. |

---

## 2. Reproduced Evidence

### 2.1 Commands and results

| # | Check | Command | Result |
| :---: | :--- | :--- | :--- |
| 1 | Backend suite | `.venv\Scripts\python.exe -m pytest tests\ -q -p no:cacheprovider --tb=short` with `MATHMIND_EXECUTION_MODE=subprocess` | **PASS** — `140 passed in 162.05s`, exit 0, no skips |
| 2 | Targeted Cycle-2 regressions | `pytest tests\regression\test_wave2_repairs.py tests\unit\test_schemas_and_enums.py -q` | **PASS** — `78 passed in 13.31s` |
| 3 | Ruff | `python -m ruff check backend tests benchmarks demos examples` | **PASS** — `All checks passed!`, exit 0 |
| 4 | Lockfile | `uv lock --check` | **PASS** — `Resolved 50 packages`, exit 0 |
| 5 | Frontend typecheck | `npm run typecheck` (`frontend/`) | **PASS** — exit 0 |
| 6 | Frontend tests | `npm test -- --run` (`frontend/`) | **PASS** — 4 files, 15 tests, exit 0 |
| 7 | Tree unchanged by run 1 | Pre/post snapshot of `benchmarks/results/**` and `data/**` | **No files changed** |

Corroboration: `docs/reviews/cycle3_test_run.md` independently records `140 passed`, Ruff PASS,
frontend typecheck PASS, 15 Vitest tests PASS, and a 46-module production build PASS; the
existing `frontend/dist/` matches its reported output (`index-Cw032sDl.js`, 308,921 bytes).

### 2.2 Benchmark recomputation

`benchmarks/results/latest_report.json` is byte-identical to
`benchmarks/results/rep_5c8d01e28044.json` (400,074 bytes; SHA-256
`0F006F3EE93B7DB2DE5EBA253334CBBD20BBAA324B2613FDDA80DE4CD87BA466`). Recomputed from its
`task_results` (360 rows = 9 configurations x 40 tasks):

| Config | Solved / 40 | Accuracy | Verified | Verified rate | False promotions | FP rate | Mean ms |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| A | 3 | 0.075 | 0 | 0.0 | 5 | 0.125 | 0.267 |
| B | 15 | 0.375 | 0 | 0.0 | 3 | 0.075 | 4.474 |
| C | 40 | 1.0 | 6 | 0.15 | 0 | 0.0 | 635.682 |

Per-split: A `public_core` 0.1 (2), `synthetic_heldout` 0.05 (1); B 0.4 (8) / 0.35 (7); C 1.0
(20) / 1.0 (20).

| Ablation | Accuracy | Δ vs C | Verified rate | Δ verified | Refutation | FP rate | Mean ms |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `C_no_module_b` | 1.0 | 0.0 | 0.15 | 0.0 | 1.0 | 0.0 | 908.597 |
| `C_no_module_c` | 0.8 | −0.2 | 0.15 | 0.0 | 1.0 | 0.0 | 628.182 |
| `C_no_module_d` | 0.95 | −0.05 | 0.15 | 0.0 | 0.9 | 0.0 | 707.116 |
| `C_no_module_f` | 0.95 | −0.05 | 0.15 | 0.0 | 0.8 | 0.0 | 517.69 |
| `C_no_module_g` | 0.95 | −0.05 | 0.15 | 0.0 | 0.9 | 0.0 | 779.599 |
| `C_no_lean` | 0.85 | −0.15 | 0.0 | −0.15 | 1.0 | 0.0 | 507.047 |

Failure totals from `failure_analysis` equal the unsolved counts: A 37, B 25, C 0,
`C_no_module_b` 0, `C_no_module_c` 8, `C_no_module_d` 2, `C_no_module_f` 2, `C_no_module_g` 2,
`C_no_lean` 6. The only `execution_error` rows are `C_no_module_f` on `pub_false_04` and
`syn_false_04` (`UnsupportedNotationError`).

Lean tasks verified by Config C (6), with the axiom sets recorded in the report's
`candidate_expressions`:

| Task | Theorem | Axioms | Duration ms |
| :--- | :--- | :--- | :---: |
| `pub_lean_01` | `mm_pub_lean_01` | `propext`, `Classical.choice`, `Quot.sound` | 1082.43 |
| `pub_lean_02` | `mm_pub_lean_02` | `propext` | 1069.53 |
| `pub_lean_03` | `mm_pub_lean_03` | `propext`, `Classical.choice`, `Quot.sound` | 1113.17 |
| `syn_lean_01` | `mm_syn_lean_01` | `propext`, `Classical.choice`, `Quot.sound` | 1125.04 |
| `syn_lean_02` | `mm_syn_lean_02` | `propext`, `Classical.choice`, `Quot.sound` | 1041.67 |
| `syn_lean_03` | `mm_syn_lean_03` | `propext`, `Classical.choice`, `Quot.sound` | 1082.00 |

### 2.3 Dataset integrity

| Check | Result |
| :--- | :--- |
| `prior_knowledge_seed.json` | 16 items: 13 `CANDIDATE_KNOWLEDGE`, 3 `VERIFIED_KNOWLEDGE` — matches docs |
| `public_core.json` / `synthetic_heldout.json` | 20 / 20 tasks; each 7-category composition and 12 `CANDIDATE` / 5 `REFUTED` / 3 `VERIFIED` expected statuses — matches docs |
| Fingerprint overlap | seed↔public 0, seed↔held-out 0, public↔held-out 0; no duplicates inside the seed |
| Generator determinism | `generate_synthetic_heldout(20261215)` is byte-equal to the checked-in `synthetic_heldout.json` |

---

## 3. Artifact-by-Artifact Verification

### 3.1 `FINAL_REPORT.md` — ACCURATE with the findings below

Verified against code and JSON:

- Report identity (`rep_5c8d01e28044`, `2026-12-19T14:08:52.685087+00:00`, seed `20261215`) matches
  `latest_report.json` (`FINAL_REPORT.md:6`).
- All §8 benchmark numbers, per-split accuracies, Lean counts/axioms/durations, ablation deltas,
  failure totals and the environment block match the recomputation in §2.2.
- §8.6 latencies for the three named older reports match their files (Config C 634.087 /
  605.372 / 635.682 ms).
- Wave-1 review counts (12 Critical / 33 High / 77 Medium / 51 Low = 173) are arithmetically
  consistent and match `docs/ISSUE_LEDGER.md:61-68`; Cycle-2 counts (3/2/12/8 technical;
  0/5/10/9 release plus deferred Git) match both Cycle-2 review documents.
- Architecture facts: 8 REST routers, 18 MCP tools, 2 resources, 3 transports, 10 frontend
  views, 8 engines, 11 operators, 5 demos, 7 SQLite tables, 50 ms cancellation polling, WAL +
  `busy_timeout=5000`, 2 MiB body cap, 1024 MB default / 2048 MB hard memory cap, 120 s wall
  cap, `python -m mathmind.core.worker_runner <in> <out>`.
- `SPEC.md` and `.git` are correctly reported absent; the Lean workspace pin is 4.37.0 while the
  host/report is 4.37.1 and the drift is documented.

Not verified / inaccurate:

- `FINAL_REPORT.md:218` (§8.6) says the checked-in reports' accuracy, verified-rate, refutation
  and false-promotion figures are identical. This is true for the three named reports but false
  for `rep_a01bf508fe32.json` (Config C accuracy 0.85, verified rate 0.0). See `C3-R-M-02`.
- `FINAL_REPORT.md:284` claims a 10-step clean-room PASS from a "Wave 6 verification record"
  that is not present in the repository. See `C3-R-M-03`.
- The §12 test-state figures (111 passed, Wave 5) are now stale: this audit measured 140 passed.
  See `C3-R-M-04`.

### 3.2 `BENCHMARKS.md` — ACCURATE

- Header identity (`rep_5c8d01e28044`, created timestamp, seed) matches the JSON.
- Every table was recomputed: primary metrics, per-split accuracy, ablations and deltas, Lean
  durations and axiom sets, the complete failure table, and the environment block. All match.
- Dataset composition and the 360-evaluation scope match the dataset JSON and the report.
- The `in_process` / `sandboxed=false` disclosure matches `benchmarks/agents.py:719,995,1078`
  and the report environment. The statement that `in_process` is not a security boundary
  matches `SECURITY.md` §3.
- The claim that Lean tasks are synthesized from the problem statement and never forward the
  dataset proof matches `benchmarks/agents.py:916-944,1014-1026`.
- The run-sensitivity caveat is corroborated by `rep_a01bf508fe32.json` (0/6 Lean tasks
  verified) versus the current report (6/6). See `C3-R-M-06`.
- No number in this document was found to be estimated or fabricated.

### 3.3 `SECURITY.md` — ACCURATE with documented residuals

| Claim group | Check |
| :--- | :--- |
| Level-1 limits 4096 / AST 32 / 256 nodes / exponent 1000 / SymPy 512 ops / depth 32 | Constants match `core/sandbox.py:36-42` |
| Level-2: no module objects, attributes rejected, bare whitelisted calls, format-field guard, `-I -S`, scrubbed env, stripped builtins, 256 MB / 5 s / 262144 B, `ActiveProcessLimit=1` | Matches `core/sandbox.py:695-872` |
| Worker: subprocess default, 1024 MB default (2048 hard cap), 120 s wall cap, 50 ms poll, tree kill, concurrent draining | Matches `core/schemas.py:56-60`, `core/worker_runner.py:31,358-551` |
| REST/MCP fail-closed remote bind, optional bearer token, stdio local trust, CORS allowlist | Matches `core/config.py:30-57`, `api/app.py:342-347`, `mcp/server.py:92-114,280-304` |
| Lean: notation/attribute deny-list, 512-char name regex, provenance `#check_failure`, sentinel tail, clean-context `pp.notation false`, exact axiom names, semaphore default 4, 50 ms cancellation | Matches `verification/lean_backend.py:75-114,501-557,624-676,942-1211` |
| API 2 MiB body cap and 413 | `api/app.py:48,342` |
| Residuals: textual statement comparison, deny-list filter, no request-scoped token on synchronous verify routes, no `Host`/`Origin` validation | All are stated honestly and match the code |

No overstated control was found. The document explicitly says the sandboxes are
defence-in-depth, not OS boundaries, and that loopback is unauthenticated by design.

### 3.4 `LIMITATIONS.md` — ACCURATE except the gate-status wording

- Mathlib is absent (verified), no LLM keys are present, toolchain drift is real versus
  `.python-version`/`pyproject.toml`/`lean-toolchain`/`mcp`, authentication and bind behavior
  match the code, sandbox and Lean residuals match, `max_cpu_time_s` occurs only in the schema
  (unenforced), finite bounds match (`max_degree` 1-4, `modulus` 2-10007, `search_bound` 1-500,
  `trials` 1-50000), and the test-release section matches.
- Item 13 ("full suite is the release authority") is now satisfied: 140 passed in this audit.
- Item 14 ("No Critical or High review finding remains unresolved except H-05") conflicts with
  the two-cycle gate and is discussed in `C3-R-M-01`.

### 3.5 `LICENSE` — VALID

Standard MIT text, "Copyright (c) 2026 MathMind contributors". Permissive and compatible with
the dependency licenses recorded in `docs/DEVELOPMENT_LOG.md`. The only gap is that
`pyproject.toml` has no `license` field and `README.md` does not link the file (carried
`C2-L-02`), see `C3-R-L-01`.

### 3.6 `docs/ISSUE_LEDGER.md` — ACCURATE with the gate-accounting caveat

- The five Wave-1 per-review counts sum to 173 exactly (26 + 58 + 36 + 22 + 31; 12 Critical /
  33 High / 77 Medium / 51 Low).
- The Cycle-2 counts match the two review documents.
- `ISS-019` is resolved: `tests/unit/test_schemas_and_enums.py` passes.
- `INV-01` is resolved in code: `engines/invariant.py:187-193` rejects multi-branch solutions
  before `solutions[0]` is used.
- `C2T-01`–`C2T-05` repairs are present in code and pinned by the Cycle-2 regression section,
  which passed (78-test targeted run).
- `H-05` is correctly open.
- Lines 5-7 and the §4 headings ("Review Cycle 3 (Wave 3)" … "Review Cycle 7 (Wave 7)") create
  a gate-accounting inconsistency. See `C3-R-M-01`.

### 3.7 `docs/DEVELOPMENT_LOG.md` — ACCURATE historically; test count stale

- Wave-by-wave history is consistent with the ledger and the Cycle-2 documents.
- Wave 5 `111 passed` matches `FINAL_REPORT.md` and `LIMITATIONS.md`, but not the current tree
  (140 passed). See `C3-R-M-04`.
- Wave 7's "documentation-only" claim cannot be independently verified without version
  control; the benchmark report was indeed not regenerated (its hash still equals
  `rep_5c8d01e28044`). This is a limitation of the no-Git state (`H-05`), not evidence of a
  problem.
- Stage 1 says `SPEC.md` was authored/frozen, but the file is absent from the tree
  (`FINAL_REPORT.md` records this as `L-02`). See `C3-R-L-06`.

### 3.8 `.github/workflows/ci.yml` — COHERENT BUT UNEXECUTED AND INCOMPLETE

- Three jobs with a two-OS matrix: backend lint + full pytest, Lean workspace build + Lean-backed
  pytest modules, frontend typecheck + Vitest + build. `uv sync --frozen --dev` matches a lock
  file that passes `uv lock --check`.
- The comment block is honest: the backend job skips Lean-guarded tests, and the Lean job runs
  the verifier with a real toolchain.
- Gaps: no benchmark, demos, examples-as-programs, clean-room or coverage job (`M-09`,
  `C2-M-09`); actions are pinned by tag with no top-level `permissions`, timeout or concurrency
  (`C2-L-07`); and the workflow has never been executed because there is no Git repository or
  remote (`H-05`). The Ubuntu half of the matrix is therefore unproven on this host.

### 3.9 `benchmarks/results/latest_report.json` — INTERNALLY CONSISTENT

- Valid JSON with the expected top-level keys; `report_id`, `created_at` and `seed` match all
  documents that cite it.
- `summary_metrics`, `ablation_metrics`, `failure_analysis` and `task_results` agree with each
  other exactly (verified by recomputation, not by sampling).
- 360 task rows, 9 configurations, 6 ablations, 2 datasets, and the documented category/status
  composition.
- Environment block is honest (`mathlib_available=false`, `sandboxed=false`).
- The only weakness is provenance mutability: the runner rewrites this file regardless of
  `--output` (`benchmarks/runner.py:280-302`), so the artifact is not pinned (`M-05`/`M-08`,
  `C2-M-07`), see `C3-R-M-05`.

---

## 4. Findings

### 4.1 Critical

**None (0).** No sandbox escape, anti-conflation breach, fabricated metric, or kernel-audit
bypass was observed. The repaired paths are covered by the regression suite that passed.

### 4.2 High

#### `H-05` (known, deferred by the audit brief) — No Git repository or commit provenance

- **Evidence**: `Test-Path .git` is false; `git status` returns "fatal: not a git repository";
  `FINAL_REPORT.md:435`; `docs/ISSUE_LEDGER.md:244`.
- **Impact**: there is no commit hash, tag, CI run history or push provenance for the audited
  tree. The release gate and the CI workflow cannot be evidenced, and "documentation-only"
  change claims cannot be independently checked.
- **Status**: the brief defers Git commit/push to the final step after Cycle 4. No new High
  finding is raised here; this is the carried item.

### 4.3 Medium

#### `C3-R-M-01` — Gate accounting and cycle nomenclature are inconsistent

- **Evidence**: `docs/ISSUE_LEDGER.md:7` says "all Critical and High findings are resolved
  except `H-05` … which is the final release step"; `:339` says "Gate: only `H-05` remains";
  `LIMITATIONS.md:78` says the same. But `docs/ISSUE_LEDGER.md:316-344` labels the
  documentation/repair waves "Review Cycle 3" … "Review Cycle 7", and `FINAL_REPORT.md:7,441`
  correctly states that the gate requires two consecutive clean independent cycles and that
  Cycle 3 and Cycle 4 have not been executed.
- **Impact**: a reader of the ledger could conclude that only Git remains, when a complete
  Cycle 3 (all six roles) and a clean Cycle 4 are still required. This is the most significant
  documentation risk to the gate.
- **Action**: rename the ledger §4 headings to "Wave N"; restate lines 7 and `LIMITATIONS.md`
  item 14 as "gate NOT MET: complete Cycle 3 across all roles, Cycle 4 clean, then `H-05`".

#### `C3-R-M-02` — `FINAL_REPORT.md` §8.6 overstates cross-report metric identity

- **Evidence**: `FINAL_REPORT.md:218` says the checked-in reports have identical accuracy,
  verified-rate, refutation and false-promotion figures. `rep_a01bf508fe32.json` has Config C
  accuracy 0.85 and verified rate 0.0 (the six Lean tasks were rejected), versus 1.0 / 0.15 in
  the other reports. The three named reports do match.
- **Impact**: the provenance statement is inaccurate and hides the run that motivates the
  "Lean verification is run-sensitive" caveat.
- **Action**: name the outlier and restrict the identity claim to the reports that match.

#### `C3-R-M-03` — The clean-room PASS claim has no checked-in evidence and is not reproducible without mutating the tree

- **Evidence**: `FINAL_REPORT.md:284` claims PASS on all 10 steps in a "Wave 6 verification
  record". No transcript exists in the repository, and the Wave 6 entry in
  `docs/DEVELOPMENT_LOG.md` does not record a clean-room run. The script's benchmark step
  (`scripts/clean_room_verify.ps1:283`) still persists into `benchmarks/results/` via
  `benchmarks/runner.py:280-302`, so re-running it would change checked-in release evidence
  (`M-08`); the Cycle-2 release audit declined to run it for exactly this reason
  (`docs/reviews/cycle2_release_review.md:42`).
- **Impact**: a release-verification claim is unverifiable and cannot be independently repeated.
- **Action**: check in the transcript with a tree hash, add `--no-persist` (or run against a
  copy), or remove the claim.

#### `C3-R-M-04` — Full-suite evidence in the documents is stale (carried `C2-M-03`)

- **Evidence**: `FINAL_REPORT.md:30,286`, `docs/DEVELOPMENT_LOG.md:161` and
  `LIMITATIONS.md:77` record the last full run as `111 passed` (Wave 5). This audit measured
  **140 passed in 162.05 s**, and `docs/reviews/cycle3_test_run.md:26` records **140 passed in
  237.75 s**. The difference is the Wave 7 Cycle-2 regression tests.
- **Impact**: the documents do not describe the current tree, and no full-suite record existed
  for the post-Wave-6 code until this audit.
- **Action**: record the fresh command, count and date; keep the count current.

#### `C3-R-M-05` — Benchmark execution mode and mutable result evidence remain open (carried `C2-M-04`, `C2-M-07`, `M-05`, `M-08`)

- **Evidence**: `latest_report.json` records `environment.sandboxed=false`;
  `benchmarks/agents.py:719,995,1078` use `execution_mode="in_process"`;
  `benchmarks/runner.py:280,294,297-302` always writes `<report_id>.json` and
  `latest_report.json` into `benchmarks/results/`; seven report files are checked in. The
  documents disclose all of this (`BENCHMARKS.md` §1, `FINAL_REPORT.md:97,172,178`).
- **Impact**: latency and containment measurements characterize in-process execution, not the
  shipped subprocess/Win32 boundary; the evidence directory can silently change between audits.
- **Action**: add a `--no-persist`/results-dir option, pin report hashes, and either benchmark
  the default subprocess mode or keep the explicit label.

#### `C3-R-M-06` — Lean-verification rate is run-sensitive and unquantified

- **Evidence**: `rep_a01bf508fe32.json` verified 0/6 Lean tasks (rate 0.0) while the other
  checked-in reports verified 6/6 (0.15); `BENCHMARKS.md:203-205` acknowledges this. The current
  report's six tasks are verified with the expected axiom sets, and the Lean-backed tests pass
  in the full suite.
- **Impact**: the 0.15 verified rate is not a stable capability measure, and a 0/6 run could be
  mistaken for a lack of capability rather than a host/provenance-probe failure.
- **Action**: repeat the six Lean tasks N times and report the pass rate; investigate the
  provenance-probe failures before quoting a verified rate.

#### `C3-R-M-07` — Two High dispositions rest on residual scope rather than full closure

- **Evidence**: `docs/ISSUE_LEDGER.md:80` marks `ARCH-07` resolved while noting the synchronous
  verify routes still lack a request-scoped cancellation token; `:219` marks `W1-09` resolved
  while loopback stays unauthenticated by design. `SECURITY.md:81` and `LIMITATIONS.md:42` repeat
  the cancellation residual.
- **Impact**: the "zero unresolved High" gate depends on accepting residual scope that is not
  recorded as an explicit waiver.
- **Action**: record explicit waivers with rationale, or reclassify the residuals as Medium with
  owners.

### 4.4 Low

| ID | Finding | Evidence | Action |
| :--- | :--- | :--- | :--- |
| `C3-R-L-01` | `LICENSE` not referenced by project metadata or README | `pyproject.toml` has no `license` field; no LICENSE mention in `README.md` (carried `C2-L-02`) | Add a license field/section |
| `C3-R-L-02` | `.env.example` describes the old non-loopback behavior | `.env.example:9` says a non-loopback bind "logs a security warning"; `core/config.py:30-57` refuses the bind. `MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE` is not listed, and `FINAL_REPORT.md:390` omits the token/override variables | Update the example and the env list |
| `C3-R-L-03` | Toolchain/dependency metadata drift | `FINAL_REPORT.md:28` says "kernel-checked by Lean 4.37.1" while `:141` and `lean_workspace/lean-toolchain` say 4.37.0; `pyproject.toml:19` has `mcp>=2.0.0` while docs target 2.3.0 (carried `C2-L-04`/`C2-L-05`) | Tighten the pin and record the actual verifier toolchain |
| `C3-R-L-04` | CI supply-chain hygiene | Actions pinned by tag; no top-level `permissions`, timeout or concurrency (carried `C2-L-07`) | Pin by SHA; add least-privilege permissions and timeouts |
| `C3-R-L-05` | Frontend test depth | 15 Vitest tests across 4 files for 10 views (carried `C2-L-06`) | Add per-view tests |
| `C3-R-L-06` | `SPEC.md` contradiction | `docs/DEVELOPMENT_LOG.md:7,13` says `SPEC.md` was authored and frozen; the file is absent from the root (`L-02`) | Restore the file or correct the log |

---

## 5. Carried-Over High Dispositions

| ID | Ledger status | Cycle-3 observation |
| :--- | :--- | :--- |
| `H-05` | Open | Confirmed: no `.git`, no commit hash, no tag, no CI history. Deferred by the brief to after Cycle 4. **Counted as the one High.** |
| `ARCH-03` | Resolved (W4, accepted trade-off) | Per-call worker subprocess is still the default (`execution_mode="subprocess"`); `in_process` is available. Accepted performance trade-off, not a correctness blocker. |
| `ARCH-07` / `W1-07` | Resolved (W6, residual) | Semaphore (`MATHMIND_MAX_CONCURRENT_LEAN=4`) and 50 ms cancellation polling are implemented (`lean_backend.py:624-676,1033`); REST/MCP do not build a request-scoped token. Residual, see `C3-R-M-07`. |
| `W1-09` | Resolved (W6, residual) | Fail-closed remote bind and bearer auth are implemented for REST and MCP HTTP/SSE (`config.py:30-57`, `api/app.py:342-347`, `mcp/server.py:280-304`); loopback is unauthenticated by design. Residual, see `C3-R-M-07`. |
| `INV-01` | Resolved (W6) | `invariant.py:187-193` raises before `solutions[0]`; confirmed by inspection. |
| `H-06` | Resolved (W6) | `FINAL_REPORT.md` exists (479 lines). |
| `ISS-019` | Resolved (W5) | `tests/unit/test_schemas_and_enums.py` passes in the 78-test targeted run. |

The Cycle-2 Highs `C2-H-01`–`C2-H-05` are dispositioned with the evidence above: full suite
green, final report present, `ARCH-03` accepted, and the two residuals recorded. The Cycle-2 Medium/Low
items remain open in the review documents (for example `M-01` saturation, `M-03` template
replicate, `M-04` status-only grading, `M-06` UCB reset, `M-15` non-clean A/B ablation,
`C2-M-05` ablation harness, `C2-M-09` CI surface, `C2-M-10` host path).

---

## 6. Release Gate Assessment

**Gate definition** (`docs/ISSUE_LEDGER.md:5`): at least two consecutive independent
review-and-regression cycles covering Architect, Mathematical Researcher, Implementation
Engineer, Adversarial Reviewer, Independent Tester and Release Auditor, with **0 unresolved
Critical or High-severity issues**.

| Cycle | State |
| :--- | :--- |
| Cycle 1 (Wave 1) | Complete, **failed**: 12 Critical, 33 High |
| Cycle 2 | Complete, **failed**: 3 Critical + 2 High technical; 5 High release (+ Git deferred) |
| Cycle 3 | **Incomplete**: this Release & Benchmark audit and `docs/reviews/cycle3_test_run.md` exist; the other four roles have not filed Cycle-3 reports in `docs/reviews/` |
| Cycle 4 | **Not executed** |
| Git provenance (`H-05`) | **Absent** |

The gate is therefore **NOT MET**. This audit cannot and does not declare a release. A Cycle 3
clean result across all roles must be followed by a clean Cycle 4, and then the Git
commit/push/tag step (with a real CI run) as required by the brief.

---

## 7. Severity Summary and Final Statement

| Severity | Count | IDs |
| :--- | :---: | :--- |
| Critical | 0 | — |
| High | 1 | `H-05` (known, deferred) |
| Medium | 7 | `C3-R-M-01` … `C3-R-M-07` |
| Low | 6 | `C3-R-L-01` … `C3-R-L-06` |

**Final statement.** The audited artifacts are honest and internally consistent about the
system's capabilities and limits. Every benchmark metric, ablation delta, axiom set, failure
total and environment field checked reproduces exactly from `latest_report.json`; the dataset
generator is deterministic and the splits are fingerprint-disjoint; the full backend suite
(140 passed), Ruff, the lockfile, frontend typecheck and 15 Vitest tests all pass. The remaining
Medium/Low findings are documentation-accounting and carried benchmark/CI evidence gaps, not
new correctness or security defects.

**Cycle 3 release verdict: PASS on artifact integrity with 0 Critical and 0 new High findings;
NOT RELEASE-READY until Cycle 3 is complete across all roles, Cycle 4 is clean, and `H-05`
(Git commit/push/tag + CI provenance) is closed.**
