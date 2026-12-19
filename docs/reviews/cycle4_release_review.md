# Cycle 4 Independent Release & Benchmark Audit

**Auditor role:** Independent Release & Benchmark Auditor (Cycle 4)
**Date:** 2026-12-19
**Repository:** `C:\Users\davea\OneDrive\Desktop\MathMind` (no `.git` directory; `H-05` open and deferred by the audit brief)
**Audit type:** Read-only artifact audit. No repository source file was modified by this audit; the only file written is this review.

---

## 0. Verdict

**Cycle 4 artifact audit: PASS** on artifact integrity, benchmark reproducibility, and document-to-artifact consistency.

**Overall release: NOT RELEASE-READY.** The project's own release gate requires two consecutive independent cycles with zero unresolved Critical/High issues plus Git provenance. Cycle 4 records **0 Critical and 0 new High** findings, but `H-05` (no Git repository/commit history) remains formally open and is, per the brief, executed immediately after Cycle 5. The gate is therefore **NOT MET** until Cycle 5 completes cleanly and `H-05` is committed/pushed.

### 0.1 Severity summary (findings raised by this audit)

| Severity | Count | IDs |
| :--- | ---: | :--- |
| Critical | 0 | — |
| High (new) | 0 | — |
| High (known, open, deferred by brief) | 1 | `H-05` |
| Medium | 1 | `C4-R-M-01` |
| Low | 4 | `C4-R-L-01` … `C4-R-L-04` |

No Critical finding, no new High finding, no fabricated metric, and no anti-conflation breach was observed. All Medium/Low findings below are documentation-accounting items; none of them invalidates a measured benchmark figure or a security claim.

### 0.2 Audited artifacts and verdicts

| Artifact | Verdict |
| :--- | :--- |
| `FINAL_REPORT.md` | **Accurate** except the stale test count (`C4-R-M-01`), a stale carried-finding count (`C4-R-L-02`) and an incomplete `docs/reviews/` listing (`C4-R-L-04`) |
| `BENCHMARKS.md` | **Accurate** — every metric, row and count verified against `latest_report.json` exactly |
| `SECURITY.md` | **Accurate** with respect to the implemented controls and documented residuals |
| `LIMITATIONS.md` | **Accurate** with respect to the observed host, controls and open items |
| `LICENSE` | **Valid** — standard MIT licence |
| `docs/ISSUE_LEDGER.md` | **Accurate** in gate and cycle accounting; stale test-name citations (`C4-R-L-01`) |
| `docs/DEVELOPMENT_LOG.md` | **Accurate historically**; the Wave-9 `140 passed` figure is stale (`C4-R-M-01`) |
| `.github/workflows/ci.yml` | **Coherent and valid** (lockfile in sync, `lean-action` inputs exist); not executed here (no Git/CI runner) |
| `benchmarks/results/latest_report.json` | **Internally consistent** and byte-identical to `rep_5c8d01e28044.json` (SHA-256 `0f006f3e…`) |

---

## 1. Scope, Method and Environment

### 1.1 Audited artifacts

As required by the Cycle-4 brief: `FINAL_REPORT.md`, `BENCHMARKS.md`, `SECURITY.md`, `LIMITATIONS.md`, `LICENSE`, `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`, `.github/workflows/ci.yml`, and `benchmarks/results/latest_report.json`.

### 1.2 Method

1. Read every audited document end to end.
2. Recomputed every benchmark figure directly from `benchmarks/results/latest_report.json` (`summary_metrics`, `ablation_metrics`, `failure_analysis`, `task_results`, `environment`, `notes`) and compared it with the tables in `FINAL_REPORT.md` §8/§10 and `BENCHMARKS.md` §1/§4.
3. Cross-checked the other five checked-in reports in `benchmarks/results/` against the §8.6 honesty note.
4. Cross-checked the source-code claims behind `SECURITY.md`, `LIMITATIONS.md` and `FINAL_REPORT.md` §2/§6 (sandbox constants, worker/Lean budgets, Lean audit construction, authentication, bind policy, tier matrix, artifact binding, table schema, MCP/REST surfaces, frontend views, demos).
5. Re-ran the independently executable gates: backend test suite, Ruff, `uv lock --check`, frontend typecheck/Vitest/build, and `lake build`.
6. Compared review-cycle severity counts in `FINAL_REPORT.md` §13 and the ledger against the filed review documents in `docs/reviews/`.

### 1.3 Environment observed during this audit

- Python 3.15.2 (`.venv`), pytest 9.2.0; Windows 11; Lean 4.37.x via elan (`C:\Users\davea\.elan\bin`); Node/npm from the host installation; no external LLM keys.
- No `.git` directory; `git status` cannot be run in this tree.

### 1.4 What this audit did not run, and why

- **Clean-room script (`scripts/clean_room_verify.ps1`).** It rewrites `benchmarks/results/` (`M-08`) and long-running end-to-end steps are not reproducible without mutating the tree; the absence of a checked-in transcript is already the open finding `C3-R-M-03`. The PASS claim in `FINAL_REPORT.md` §12 remains unverified from artifacts in this audit.
- **CI workflow.** It cannot be executed without a Git remote/GitHub runner; it was audited statically (see §3.8).
- **Full benchmark re-run.** Not repeated: it would overwrite `benchmarks/results/latest_report.json` (`M-08`). The checked-in report was instead fully recomputed and cross-checked.

---

## 2. Reproduced Evidence

### 2.1 Commands and results

| # | Gate | Command | Result |
| :--- | :--- | :--- | :--- |
| 1 | Backend suite | `.venv\Scripts\python.exe -B -m pytest tests/ -q -p no:cacheprovider --tb=short` | **PASS** — `152 passed`, 0 failed, 0 skipped, 175.51 s, exit 0 |
| 2 | Ruff | `.venv\Scripts\ruff.exe check backend tests benchmarks demos examples` | **PASS** — `All checks passed!` |
| 3 | Lockfile | `uv lock --check` | **PASS** — lock is current (`Resolved 50 packages`) |
| 4 | Frontend typecheck | `npm run typecheck` (in `frontend/`) | **PASS** — `tsc --noEmit` clean |
| 5 | Frontend tests | `npm test -- --run` (in `frontend/`) | **PASS** — 4 files, `15 passed` |
| 6 | Frontend build | `npm run build` (in `frontend/`) | **PASS** — `46 modules transformed`, built in 724 ms |
| 7 | Lean workspace | `lake build` (in `lean_workspace/`) | **PASS** — `Build completed successfully (7 jobs)` |

Note on (1): the documents uniformly record **140 passed** (Cycle-3 runs and the Wave-9 re-run); this audit observed **152 passed** on the current tree. The suite is green either way, but the recorded evidence no longer matches the tree — `C4-R-M-01`.

### 2.2 Benchmark recomputation (`rep_5c8d01e28044`)

| Claim (FINAL_REPORT / BENCHMARKS) | Recomputed value | Match |
| :--- | :--- | :---: |
| `report_id` `rep_5c8d01e28044`, created `2026-12-19T14:08:52.685087+00:00`, seed `20261215` | Identical | YES |
| 40 tasks per configuration × 9 configurations = 360 task evaluations | `task_results` length 360; 40 per each of A, B, C + 6 ablations | YES |
| A: 0.075 accuracy, 3/40, 0.0 verified, 0.3 refutation, 0.125 false promotion, 0.267 ms | Identical | YES |
| B: 0.375 accuracy, 15/40, 0.0 verified, 0.6 refutation, 0.075 false promotion, 4.474 ms | Identical | YES |
| C: 1.0 accuracy, 40/40, 0.15 verified (6), 1.0 refutation, 0.0 false promotion, 635.682 ms | Identical | YES |
| Per-split A 0.1/0.05, B 0.4/0.35, C 1.0/1.0 | Recomputed from `task_results`: 2/20, 1/20; 8/20, 7/20; 20/20, 20/20 | YES |
| Ablation table (6 rows: accuracy, Δ, verified rate/Δ, refutation, false promotion, latency) | Every cell equals `ablation_metrics` | YES |
| Lean: 6 Config-C tasks verified, durations 1041.67–1125.04 ms | Six `lean_verified` rows: 1041.6673–1125.0364 ms | YES |
| Axioms: `pub_lean_02` = `propext` only; the other five = `propext, Classical.choice, Quot.sound` | Six candidate-expression records state exactly that | YES |
| Non-Lean ablations verify the same six; `C_no_lean` verifies none | Verified counts: 6 for all non-Lean ablations, 0 for `C_no_lean` | YES |
| Failure totals A=37, B=25, C=0, B-abl=0, C=8, D=2, F=2, G=2, no_lean=6 | `failure_analysis` sums and per-task `failure_category` counts agree | YES |
| All 20 failure rows (config, category, count, example task IDs) | Compared row by row against `failure_analysis` | YES |
| `C_no_module_f` execution errors on `pub_false_04`, `syn_false_04` | Two `execution_error` rows, `UnsupportedNotationError` | YES |
| Environment block (Python 3.15.2, Windows-11-10.0.22631-SP0, SymPy 1.14.0, NumPy 2.5.5, SciPy 1.18.1, NetworkX 3.7, Lean 4.37.1, `mathlib_available=false`, `sandboxed=false`) | Identical | YES |
| Notes: seeded 16-item DB with zero fingerprint overlap; no LLM key; Lean 4 backend note; synthesized Lean proofs | Identical (verbatim notes) | YES |

### 2.3 Dataset and cross-report integrity

- `prior_knowledge_seed.json`: 16 items = 13 `CANDIDATE_KNOWLEDGE` + 3 `VERIFIED_KNOWLEDGE` (matches §1 and §7).
- `public_core.json`: 20 tasks; `synthetic_heldout.json`: 20 tasks with `seed=20261215`; each split has the documented category composition (4 algebraic identity, 4 invariant, 4 false conjecture, 3 recurrence, 3 Lean, 1 analogy, 1 abstraction) and expected statuses (12 `CANDIDATE`, 5 `REFUTED`, 3 `VERIFIED`).
- Leak control is enforced at runtime: `benchmarks/runner.py` calls `verify_zero_fingerprint_overlap` and refuses to run on overlap.
- §8.6 honesty note: the five non-outlier reports all show C = 1.0 / 0.15 / 1.0 / 0.0 with latencies 506.105–635.682 ms; `rep_a01bf508fe32.json` is the outlier at 0.85 accuracy, 0.0 verified rate (0/6 Lean tasks, all rejected for imported-declaration provenance), 744.113 ms. The note's figures and its provenance-failure explanation are confirmed by the report itself.

---

## 3. Artifact-by-Artifact Verification

### 3.1 `FINAL_REPORT.md` — ACCURATE with the findings below

- §1/§6/§8/§10 benchmark and Lean claims: all verified against `latest_report.json` (§2.2 above).
- §13 review counts verified against the filed reviews: Wave 1 = 12/33/77/51 (173); Cycle 2 technical = 3 Critical/2 High/12 Medium/8 Low; Cycle 2 release = 5 High (+1 deferred Git)/10 Medium/9 Low; Cycle 3 technical = 2 Critical/5 Medium/1 Low; Cycle 3 release = 0 Critical/0 new High/7 Medium/6 Low.
- §12 frontend and Lean-workspace claims independently reproduced (46-module build, 15 Vitest tests, 7-job `lake build`).
- §12 backend count is stale (`140 passed` documented; `152 passed` observed) — `C4-R-M-01`.
- §18 lists `docs/reviews/` as only `wave1_*.md, cycle2_*.md`, although Cycle-3 reviews are checked in — `C4-R-L-04`.
- Release status is stated honestly as **NOT MET**; no release approval is claimed.

### 3.2 `BENCHMARKS.md` — ACCURATE

Every number in §1, §4.1–§4.6 was recomputed from the report and matched, including all 20 failure rows, all ablation deltas, the six Lean durations (rounded to 1 decimal exactly as stored), and the environment table. The execution-mode disclosure (`in_process`, `sandboxed=false`, not a security boundary) is correct and matches `benchmarks/agents.py`.

### 3.3 `SECURITY.md` — ACCURATE with documented residuals

Spot-checked against code: Level-1 limits (4096/32/256/1000/512/32), Level-2 allowlist and `ActiveProcessLimit=1`/256 MB/5 s/262144-byte caps, worker budgets (1024 MB default, 2048 hard cap, 120 s wall cap, 50 ms polling), Lean containment (`MAX_LEAN_MEMORY_MB=2048`, semaphore default 4, sentinel-delimited axiom segment, `pp.explicit/proofs/universes` on, notation off for the core print, `debug.skipKernelTC`/`unsafeCast`/`lcProof` denied), 2 MiB request cap, bearer middleware, fail-closed non-loopback binds, CORS allowlist, WAL/FK/`busy_timeout` persistence, and `statement_text`-only artifact binding (`canonical_form` is explicitly discarded). Residual risks (textual statement comparison, deny-list filter, no request-scoped cancellation on sync verify routes, loopback trust) are stated, not hidden.

### 3.4 `LIMITATIONS.md` — ACCURATE

Verified: `.python-version` = 3.15 vs `pyproject.toml` `>=3.12,<3.16`; `mcp>=2.0.0` declared while the environment and docs use `mcp==2.3.0`; Mathlib absent; no LLM keys; sandbox and Win32-only containment caveats; partial resource enforcement (`max_cpu_time_s` declared but unenforced); parser and finite-search bounds (`max_degree` 1–4, `modulus` 2–10007, `search_bound` 1–500, `trials` 1–50000); release gate NOT MET with `H-05` pending.

### 3.5 `LICENSE` — VALID

Standard MIT licence text, "Copyright (c) 2026 MathMind contributors". Consistent with the ledger's `M-11` resolution. (`pyproject.toml` still has no `license` field; that is explicitly recorded as out of scope under `M-11`.)

### 3.6 `docs/ISSUE_LEDGER.md` — ACCURATE in accounting; stale test citations

- Gate definition and current status (**NOT MET**) are consistent with `FINAL_REPORT.md` §19 and `LIMITATIONS.md` item 14.
- Cycle registers (§3.4–§3.7) match the filed reviews' counts.
- 20 cited regression test function names no longer exist in the tree (e.g. `test_level2_escape_hatches_raise_sandbox_violation`, `test_import_discards_forged_bundle_artifacts`, `test_audit_tail_ignores_spoofed_pre_marker_output`); the corresponding coverage exists under different names in `tests/regression/test_wave2_repairs.py` — `C4-R-L-01`.

### 3.7 `docs/DEVELOPMENT_LOG.md` — ACCURATE historically; one figure stale

The log's historical entries are consistent with the ledger. The Wave-9 entry records `140 passed in 134.50 s`; the current tree yields `152 passed` (`C4-R-M-01`).

### 3.8 `.github/workflows/ci.yml` — COHERENT AND VALID; not executed

- Three jobs: backend lint+pytest on ubuntu/windows with `MATHMIND_EXECUTION_MODE: subprocess`; Lean workspace build plus Lean-backed pytest modules; frontend typecheck/Vitest/build.
- `.python-version` (3.15) matches the CI interpreter; `uv lock --check` passes, so `uv sync --frozen --dev` is resolvable; `frontend/package-lock.json` exists for `npm ci`.
- `leanprover/lean-action@v1` accepts the used inputs (`lake-package-directory`, `test`, `lint`).
- The workflow's own comments are honest that Lean-dependent tests skip in the backend job ("a skip is not a pass").
- Not executed: no Git remote/runner exists in this tree. Carried `M-09` (CI does not run the full release surface) remains open.

### 3.9 `benchmarks/results/latest_report.json` — INTERNALLY CONSISTENT

Schema complete (`report_id`, `created_at`, `seed`, `datasets`, `configurations`, `summary_metrics`, `ablation_metrics`, `failure_analysis`, `task_results`, `environment`, `notes`); 360 task rows; no contradictory totals; `latest_report.json` is byte-identical to `rep_5c8d01e28044.json`.

---

## 4. Findings

### 4.1 Critical

**None (0).** No sandbox escape, anti-conflation breach, fabricated metric, or kernel-audit bypass was observed in the audited artifacts.

### 4.2 High

**None new (0).** The one known open High is recorded below and is deferred by the brief.

#### `H-05` (known, open, deferred by brief) — No Git repository or commit provenance

- **Evidence:** the tree has no `.git` directory; `FINAL_REPORT.md` §18 and `docs/ISSUE_LEDGER.md` §3.5 record it as open.
- **Disposition:** per the Cycle-4 brief, Git commit/push is executed immediately after Cycle 5. It remains the only open High item and the release gate is formally unmet until it is closed.

### 4.3 Medium

#### `C4-R-M-01` — Full-suite evidence is stale; the documented test count no longer matches the tree (recurrence of `C3-R-M-04`)

- **Evidence:**
  - `FINAL_REPORT.md` §1/§12, the ledger (§4, Wave 9) and the development log (Wave 9) state **140 passed**. This audit independently measured **152 passed** in 175.51 s (exit 0, 0 failed, 0 skipped).
  - The last documented full-suite run (Wave 9) predates the Wave-10 source change to `backend/mathmind/verification/lean_backend.py`; Wave 10 recorded only the 18 Lean-backed tests, and the documents themselves require a fresh full run after any code change.
  - The checked-in `.pytest_cache` records an earlier collection of 206 tests (140 in `test_wave2_repairs.py`) versus 152 today (86 in that file). `tests/regression/test_wave2_repairs.py` is the only test file with a 2026-12-19 mtime (21:34:05); the tree is under OneDrive, so mtimes are weak evidence, but the cached collection content is not. The current suite is green and the Critical-repair subjects are still covered under renamed tests, yet the recorded evidence and the tree are out of sync.
- **Impact:** the release authority (the full suite) has no recorded run matching the current tree, so a reviewer cannot confirm the green state from the documents alone.
- **Required action:** run and record the full suite on the final tree, update the count/time in `FINAL_REPORT.md`, the ledger and the development log, and reconcile the test-name citations.

### 4.4 Low

#### `C4-R-L-01` — Ledger test-name citations are stale

- **Evidence:** 20 `test_*` function names cited in `docs/ISSUE_LEDGER.md` (e.g. `test_level2_escape_hatches_raise_sandbox_violation`, `test_import_discards_forged_bundle_artifacts`, `test_audit_tail_ignores_spoofed_pre_marker_output`, `test_newline_split_import_is_flagged`) are absent from the tree; equivalent tests exist under different names.
- **Impact:** auditability of the "pinned by regression test" dispositions.
- **Action:** update the citations to the current names.

#### `C4-R-L-02` — Carried Cycle-2 finding counts disagree across documents

- **Evidence:** `FINAL_REPORT.md` §1 says "Twelve Medium and eight Low Cycle-2 technical findings … remain open"; the ledger §3.6 records `C2T-22` resolved (12 Medium/7 Low open); the Cycle-3 technical review states 11 Cycle-2 Medium and 6 Cycle-2 Low remain open.
- **Action:** one reconciliation pass over carried counts.

#### `C4-R-L-03` — `.env.example` drift

- **Evidence:** its comment says a non-loopback bind without a token "logs a security warning at startup", while `enforce_bind_security` refuses the bind (fail-closed) unless `MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1`. It also omits `MATHMIND_LEAN_TIMEOUT_S`, which `Settings` supports and `FINAL_REPORT.md` §16 lists as configuration.
- **Action:** refresh the comment and add the setting.

#### `C4-R-L-04` — `FINAL_REPORT.md` §18 repository listing is incomplete

- **Evidence:** `docs/reviews/` is described as `(wave1_*.md, cycle2_*.md)`; the Cycle-3 review files are present.
- **Action:** update the listing.

---

## 5. Carried-Over Items (not re-counted as new findings)

| Item | Status | Note |
| :--- | :--- | :--- |
| `H-05` Git provenance | Open High, deferred | Executed immediately after Cycle 5 per brief |
| `ARCH-07` / `W1-07` residual | Open residual scope | No request-scoped token on synchronous REST/MCP verify routes; recorded as `C3-R-M-07` |
| `W1-09` residual | Open residual scope | Loopback unauthenticated by design; bearer token for remote binds |
| `C3-R-M-03` | Open Medium | Clean-room PASS has no checked-in transcript; not re-runnable without mutating the tree |
| `C3-R-M-05` | Open Medium | Benchmark `in_process` mode and mutable result evidence |
| `C3-R-M-06` | Open Medium | Lean verification rate is run-sensitive (outlier report 0/6) |
| `C3-R-M-07` | Open Medium | Two High dispositions rest on residual scope |
| `C3T-03`–`C3T-06`, `C3-R-L-01`–`06`, Cycle-2 Medium/Low, Wave-1 Medium/Low | Open | Carried in the review documents and the ledger; none is Critical/High |

All open High/Medium/Low items are honestly labelled in `docs/ISSUE_LEDGER.md`; nothing was found to be relabelled as progress without repair.

---

## 6. Release Gate Assessment

**Gate definition (ledger §0.5 / `FINAL_REPORT.md` §19):** at least two consecutive independent review-and-regression cycles covering Architect, Mathematical Researcher, Implementation Engineer, Adversarial Reviewer, Independent Tester and Release Auditor, with **0 unresolved Critical or High-severity issues**.

| Cycle | Result | Critical | High |
| :--- | :--- | ---: | ---: |
| Cycle 1 (Wave 1) | Failed | 12 | 33 |
| Cycle 2 | Failed | 3 (technical) | 2 technical + 5 release (+ Git deferred) |
| Cycle 3 | Failed (technical) / PASS on artifact integrity (release) | 2 | 0 new |
| **Cycle 4 (this audit)** | **PASS on artifact integrity; 0 Critical, 0 new High** | **0** | **0 new** (`H-05` known, deferred) |

**Gate status: NOT MET.**

- Cycle 4 is the first of the two required consecutive clean cycles; **Cycle 5** must still be run and must also report zero unresolved Critical/High.
- `H-05` (Git commit/push/tag) is the final step, executed immediately after Cycle 5.
- `C4-R-M-01` should be closed before tagging (record a fresh full-suite run and reconcile the count).
- The remaining Medium/Low items do not block by the project's own gate definition but should be triaged at Cycle 5.

**Recommendation:** proceed to Cycle 5 on the unchanged tree, refresh the full-suite record and stale citations, then execute `H-05` and tag the release.

---

*End of Cycle 4 release audit. Severity totals: Critical 0, High 0 new (1 known open: `H-05`), Medium 1, Low 4.*
