# Cycle 5 Independent Release & Benchmark Audit

| Field | Value |
| :--- | :--- |
| **Auditor role** | Independent Release & Benchmark Auditor (Cycle 5) |
| **Date** | 2026-12-19 |
| **Repository** | `C:\Users\davea\OneDrive\Desktop\MathMind` (no `.git` directory; `H-05` open and deferred by the audit brief) |
| **Audit type** | Read-only artifact audit. No repository source file was modified by this audit; the only file written is this review. |
| **Cycle context** | Second of the two consecutive clean cycles required by the release gate (Cycle 4: `docs/reviews/cycle4_release_review.md`) |

---

## 0. Verdict

**Cycle 5 artifact audit: PASS** on artifact integrity, benchmark reproducibility, document-to-artifact consistency and independent re-execution of the documented gates.

**Overall release: NOT RELEASE-READY yet.** The project's own release gate requires two consecutive independent cycles with zero unresolved Critical/High issues plus Git provenance. Cycle 5 (this audit) records **0 Critical and 0 new High** findings, and `C4-R-M-01` is verified resolved. The one known open High is `H-05` (no Git repository/commit history), which per the brief is executed immediately after Cycle 5 (Git commit/push). The gate is formally **NOT MET** until `H-05` is closed and the remainder of Cycle 5 (technical review and independent test run, not part of this brief) is also clean.

### 0.1 Severity summary (findings raised by this audit)

| Severity | Count | IDs |
| :--- | ---: | :--- |
| Critical | 0 | — |
| High (new) | 0 | — |
| High (known, open, deferred by brief) | 1 | `H-05` |
| Medium (new) | 0 | — |
| Low (new) | 0 | — |
| Carried from Cycle 4 (not re-counted as new) | 4 Low + 1 Medium | `C4-R-L-01` … `C4-R-L-04`; `C4T-01` |

No Critical finding, no new High finding, no fabricated metric, no anti-conflation breach and no document-to-artifact contradiction that invalidates a measured figure was observed.

### 0.2 Audited artifacts and verdicts

| Artifact | Verdict |
| :--- | :--- |
| `FINAL_REPORT.md` | **Accurate**; `152 passed` figures now match the tree; §18 `docs/reviews/` listing still incomplete (carried `C4-R-L-04`) |
| `BENCHMARKS.md` | **Accurate** — every metric, row, duration and count verified against `latest_report.json` exactly |
| `SECURITY.md` | **Accurate** with respect to the implemented controls and the documented residuals |
| `LIMITATIONS.md` | **Accurate** with respect to the observed host, controls and open items |
| `LICENSE` | **Valid** — standard MIT licence text |
| `docs/ISSUE_LEDGER.md` | **Accurate** in gate/cycle accounting; `C4-R-M-01` marked fixed; stale test-name citations remain (`C4-R-L-01`) |
| `docs/DEVELOPMENT_LOG.md` | **Accurate**; current-state figures are `152 passed`, historical `140 passed` entries are marked superseded |
| `.github/workflows/ci.yml` | **Coherent and valid** statically; not executed (no Git remote/CI runner in this tree) |
| `benchmarks/results/latest_report.json` | **Internally consistent**; byte-identical to `rep_5c8d01e28044.json` (SHA-256 `0f006f3e…`) |

---

## 1. Scope, Method and Environment

### 1.1 Audited artifacts

As required by the Cycle-5 brief: `FINAL_REPORT.md`, `BENCHMARKS.md`, `SECURITY.md`, `LIMITATIONS.md`, `LICENSE`, `docs/ISSUE_LEDGER.md`, `docs/DEVELOPMENT_LOG.md`, `.github/workflows/ci.yml`, and `benchmarks/results/latest_report.json`.

### 1.2 Method

1. Read every audited document end to end.
2. Recomputed every benchmark figure directly from `benchmarks/results/latest_report.json` (`summary_metrics`, `ablation_metrics`, `failure_analysis`, `task_results`, `environment`, `notes`) and compared it with the tables in `FINAL_REPORT.md` §8/§10 and `BENCHMARKS.md` §1/§4.
3. Cross-checked the other five checked-in reports in `benchmarks/results/` against the `FINAL_REPORT.md` §8.6 honesty note.
4. Verified `C4-R-M-01` (stale full-suite evidence) against the documents and by re-running the full backend suite on the current tree.
5. Spot-checked the source-code claims behind `SECURITY.md`, `LIMITATIONS.md` and `FINAL_REPORT.md` §2/§6 (sandbox constants, Lean containment constants and Stage-1 denials, request-body cap, Lean concurrency cap).
6. Compared review-cycle severity counts in `FINAL_REPORT.md` §13 and the ledger against the filed review documents in `docs/reviews/`.

### 1.3 Environment observed during this audit

- Python 3.15.2 (`.venv`), pytest 9.2.0; Windows 11; Lean 4.37.x on `PATH` via elan (`C:\Users\davea\.elan\bin`); Node/npm from the host installation; no external LLM keys.
- No `.git` directory; `git status` cannot be run in this tree (`H-05`).

### 1.4 What this audit did not run, and why

- **Clean-room script (`scripts/clean_room_verify.ps1`).** It rewrites `benchmarks/results/` (`M-08`), and its PASS claim has no checked-in transcript (open `C3-R-M-03`). The claim in `FINAL_REPORT.md` §12 remains unverified from artifacts in this audit.
- **CI workflow.** It cannot be executed without a Git remote/GitHub runner (`H-05`); it was audited statically.
- **Full benchmark re-run.** It would overwrite `benchmarks/results/latest_report.json` (`M-08`); the checked-in report was instead fully recomputed and cross-checked.
- **Frontend production build and `lake build`.** They would write build artifacts into the tree. Cycle 4 reproduced both on this same tree (46-module build; `lake build` 7 jobs), and the tree is documented as unchanged since (Wave 11 was documentation-only; the newest source-file mtime, `tests/regression/test_wave2_repairs.py` 21:34:05, predates the Cycle-4 review files at 21:53:47). Mtimes are weak evidence under OneDrive, but no contrary evidence exists.

---

## 2. Reproduced Evidence

### 2.1 Commands and results

| # | Gate | Command | Result |
| :--- | :--- | :--- | :--- |
| 1 | Backend suite | `.venv\Scripts\python.exe -B -m pytest tests/ -q -p no:cacheprovider --tb=short` | **PASS** — `152 passed in 169.76s (0:02:49)`, 0 failed, 0 skipped |
| 2 | Ruff | `.venv\Scripts\ruff.exe check backend tests benchmarks demos examples` | **PASS** — `All checks passed!` |
| 3 | Lockfile | `uv lock --check` | **PASS** — lock is current (`Resolved 50 packages`) |
| 4 | Frontend typecheck | `npm run typecheck` (in `frontend/`) | **PASS** — `tsc --noEmit` clean |
| 5 | Frontend tests | `npm test -- --run` (in `frontend/`) | **PASS** — 4 files, 15 tests passed |

The backend suite was also run in Cycle 4 at 171.26 s, 164.82 s and 175.51 s; this audit's independent run (169.76 s) is the fourth consecutive green measurement of the same 152-test suite.

### 2.2 Benchmark recomputation (`rep_5c8d01e28044`)

| Claim (FINAL_REPORT / BENCHMARKS) | Recomputed value | Match |
| :--- | :--- | :---: |
| `report_id` `rep_5c8d01e28044`, created `2026-12-19T14:08:52.685087+00:00`, seed `20261215` | Identical (`latest_report.json` byte-identical to `rep_5c8d01e28044.json`, SHA-256 `0f006f3ee93b7db2de5eba253334cbbd20bbaa324b2613fdda80de4cd87ba466`) | YES |
| 40 tasks per configuration × 9 configurations = 360 task evaluations | `task_results` length 360; 40 per each of A, B, C + 6 ablations | YES |
| A: 0.075 accuracy, 3/40, 0.0 verified, 0.3 refutation, 0.125 false promotion, 0.267 ms | Identical | YES |
| B: 0.375 accuracy, 15/40, 0.0 verified, 0.6 refutation, 0.075 false promotion, 4.474 ms | Identical | YES |
| C: 1.0 accuracy, 40/40, 0.15 verified (6), 1.0 refutation, 0.0 false promotion, 635.682 ms | Identical | YES |
| Per-split A 0.1/0.05, B 0.4/0.35, C 1.0/1.0 | Recomputed from `task_results`: 2/20, 1/20; 8/20, 7/20; 20/20, 20/20 | YES |
| Ablation table (6 rows: accuracy, Δ, verified rate/Δ, refutation, false promotion, latency) | Every cell equals `ablation_metrics` | YES |
| Lean: 6 Config-C tasks verified, durations 1041.67–1125.04 ms | Six `lean_verified` rows: 1041.6673–1125.0364 ms | YES |
| Axioms: `pub_lean_02` = `propext` only; the other five = `propext, Classical.choice, Quot.sound` | Six candidate-expression records state exactly that | YES |
| Non-Lean ablations verify the same six; `C_no_lean` verifies none | 36 `lean_verified` rows = 6 configurations × 6 tasks; `C_no_lean` 0 | YES |
| Failure totals A=37, B=25, C=0, B-abl=0, C=8, D=2, F=2, G=2, no_lean=6 | `failure_analysis` sums agree | YES |
| False promotions: A=5 (0.125), B=3 (0.075), C=0 | Recomputed from `task_results.false_promotion` | YES |
| `C_no_module_f` execution errors on `pub_false_04`, `syn_false_04` | Two `execution_error` rows, `UnsupportedNotationError` | YES |
| Environment block (Python 3.15.2, Windows-11-10.0.22631-SP0, SymPy 1.14.0, NumPy 2.5.5, SciPy 1.18.1, NetworkX 3.7, Lean 4.37.1, `mathlib_available=false`, `sandboxed=false`) | Identical | YES |
| §8.6 honesty note: five reports share C = 1.0/0.15/1.0/0.0 with latencies 506.105–635.682 ms; `rep_a01bf508fe32.json` is the outlier (C 0.85, verified 0.0, refutation 1.0, false promotion 0.0, 744.113 ms) | Confirmed for all six reports | YES |

---

## 3. `C4-R-M-01` Verification (Resolved)

`C4-R-M-01` (Medium, Cycle 4) recorded that the documented full-suite evidence was stale (`140 passed`, Wave 9) relative to the tree (`152 passed`).

**Verification:**

1. **Documents updated.** `FINAL_REPORT.md` §1/§12/§15, `docs/ISSUE_LEDGER.md` §4 (Wave 11 and Cycle-4 entry) and `docs/DEVELOPMENT_LOG.md` (Wave 11) all cite `152 passed` with the three Cycle-4 timings. Historical Wave-9 entries keep the `140 passed` figure but are explicitly marked *superseded* in both the ledger and the development log. The ledger records `C4-R-M-01` as fixed in Wave 11.
2. **Independent re-run.** This audit measured `152 passed in 169.76s`, 0 failed, 0 skipped, on the current tree.
3. **Explanation is consistent.** The increase from 140 to 152 is the Wave-10 Lean-audit repair plus its regression tests; no test was removed (Cycle-4 review reconciled the renamed tests under `C4-R-L-01`).

**Disposition: RESOLVED.** The recorded evidence now matches the tree.

---

## 4. Artifact-by-Artifact Verification

### 4.1 Required artifacts

- **`FINAL_REPORT.md`** — Benchmark, Lean, frontend (15 Vitest tests in 4 files) and test-count claims verified. Release status is honestly stated as **NOT MET**; no release approval is claimed. §18's `docs/reviews/` listing (`wave1_*.md, cycle2_*.md`) is still incomplete relative to the checked-in Cycle-3/4 reviews (`C4-R-L-04`, carried Low). §1's carried Cycle-2 count ("Twelve Medium and eight Low") still disagrees with the ledger's resolved `C2T-22` and the Cycle-3 review's 11/6 (carried `C4-R-L-02`).
- **`BENCHMARKS.md`** — Every number in §1 and §4.1–§4.6 recomputed and matched, including all failure rows, ablation deltas, Lean durations (rounded to one decimal exactly as stored) and the environment table. The `in_process`/`sandboxed=false` execution-mode disclosure is correct and matches `benchmarks/agents.py`.
- **`SECURITY.md`** — Spot-checked against code: Level-1 limits (`4096/32/256/1000/512/32` in `core/sandbox.py`), 2 MiB request cap (`api/app.py`), Lean `MAX_LEAN_MEMORY_MB=2048`, semaphore default 4, `pp.universes`/`pp.explicit` on, and `unsafeCast`/`lcProof`/`debug.skipKernelTC` in the Stage-1 deny-list. Residual risks (textual statement comparison, deny-list filter, no request-scoped cancellation on the sync verify routes, loopback trust, no `Host`/`Origin` validation) are stated, not hidden.
- **`LIMITATIONS.md`** — Confirmed: Python pin vs `requires-python`, `mcp>=2.0.0` declared vs `mcp==2.3.0` documented, Mathlib absent, no LLM keys, Win32-only containment, partial resource enforcement, parser/finite-search bounds, and the NOT MET release gate with `H-05` pending.
- **`LICENSE`** — Standard MIT licence, "Copyright (c) 2026 MathMind contributors"; consistent with the ledger's `M-11` resolution (`pyproject.toml` license metadata remains out of scope).
- **`docs/ISSUE_LEDGER.md`** — Gate definition and status consistent with `FINAL_REPORT.md` §19 and `LIMITATIONS.md` item 14; cycle registers match the filed reviews; `C4-R-M-01` recorded as fixed. Carried Low: stale `test_*` citations (`C4-R-L-01`; spot-checked four cited names, none exist in the tree, equivalent coverage exists under other names).
- **`docs/DEVELOPMENT_LOG.md`** — Historical entries consistent with the ledger; current-state evidence is `152 passed` with historical figures marked superseded.
- **`.github/workflows/ci.yml`** — Three jobs: backend lint+pytest (ubuntu/windows, `MATHMIND_EXECUTION_MODE: subprocess`); Lean workspace build plus Lean-backed pytest modules (`tests/integration/test_lean_verification.py`, `tests/regression/test_wave2_repairs.py` — both exist in the tree); frontend typecheck/Vitest/build. `.python-version` (3.15) matches the CI interpreter, `uv lock --check` passes so `uv sync --frozen --dev` is resolvable, and `frontend/package-lock.json` exists for `npm ci`. Not executed (no Git remote/CI runner); carried `M-09` (CI does not run the full release surface) remains open.
- **`benchmarks/results/latest_report.json`** — Schema complete; 360 task rows; per-config and per-split aggregates recomputed without contradiction; byte-identical to `rep_5c8d01e28044.json`.

### 4.2 Cross-document consistency

- Cycle-2 technical review counts (`3 Critical / 2 High / 12 Medium / 8 Low`) and the Cycle-2 release review counts (`0 Critical / 5 High blocking + 1 deferred Git / 10 Medium / 9 Low`) match their filed reports and the tables in `FINAL_REPORT.md` §13.
- Cycle-4 reviews report 0 Critical / 0 new High; this matches the ledger and the development log.
- `H-05` is consistently presented across `FINAL_REPORT.md`, `LIMITATIONS.md` and the ledger as the single known open High, deferred to the commit/push immediately after Cycle 5. No document claims it resolved.

---

## 5. Findings

### 5.1 Critical

**None (0).**

### 5.2 High

**None new (0).**

#### `H-05` (known, open, deferred by brief) — No Git repository or commit provenance

- **Evidence:** no `.git` directory exists in the tree; `FINAL_REPORT.md` §18 and `docs/ISSUE_LEDGER.md` §3.5 record it open.
- **Disposition:** Git commit/push is executed immediately after Cycle 5 per the brief. It remains the only open High and the gate is formally unmet until it is closed.

### 5.3 Medium

**None new.** Carried open Mediums (not fixed by Wave 11, not re-counted): `C4T-01` (Lean statement fallback can accept source-defined names, so a claim may be ambiguous outside its source), `C3-R-M-03` (clean-room PASS has no checked-in transcript), `C3-R-M-05` (benchmark `in_process` mode and mutable result evidence), `C3-R-M-06` (Lean verified rate is run-sensitive), `C3-R-M-07` (residual scope of `ARCH-07`/`W1-09` dispositions).

### 5.4 Low

**None new.** Carried open Lows re-confirmed: `C4-R-L-01` (stale test-name citations in the ledger), `C4-R-L-02` (carried Cycle-2 counts disagree across documents), `C4-R-L-03` (`.env.example` comment says a non-loopback bind without a token "logs a security warning", but the bind is refused; `MATHMIND_LEAN_TIMEOUT_S` omitted), `C4-R-L-04` (`FINAL_REPORT.md` §18 review listing incomplete), plus the earlier carried Cycle-1–3 Low items recorded in the ledger and review documents.

---

## 6. Release Gate Assessment

**Gate definition** (`docs/ISSUE_LEDGER.md`): at least two consecutive independent review-and-regression cycles covering Architect, Mathematical Researcher, Implementation Engineer, Adversarial Reviewer, Independent Tester and Release Auditor, with **0 unresolved Critical or High-severity issues**.

| Cycle | Result | Critical | High |
| :--- | :--- | ---: | :--- |
| Cycle 1 (Wave 1) | Failed | 12 | 33 |
| Cycle 2 | Failed | 3 (technical) | 2 technical + 5 release (+1 Git deferred) |
| Cycle 3 | Failed (technical) / PASS on artifact integrity (release) | 2 | 0 new |
| Cycle 4 | PASS (first clean cycle) | 0 | 0 new (`H-05` known) |
| **Cycle 5 (this release audit)** | **PASS on artifact integrity; 0 Critical, 0 new High** | **0** | **0 new** (`H-05` known) |

**Gate status: NOT MET (formally).**

- This audit is the Release Auditor portion of Cycle 5 and is clean. The Cycle-5 technical review and independent test run are not yet filed in `docs/reviews/`; the two-cycle gate is satisfied only if those are also clean.
- `H-05` (Git commit/push/tag) is the final step, executed immediately after Cycle 5 per the brief.
- `C4-R-M-01` is verified resolved; no Medium/Low item blocks by the project's own gate definition, but the carried Low documentation items (`C4-R-L-01`–`04`) remain worth a final reconciliation pass.

**Recommendation:** if the Cycle-5 technical review and test run are clean, execute `H-05` (Git init/commit/push, tag) and proceed to release.

---

*End of Cycle 5 release audit. Severity totals: Critical 0, High 0 new (1 known open: `H-05`), Medium 0 new, Low 0 new. `C4-R-M-01` resolved (152 passed, independently reproduced).*
