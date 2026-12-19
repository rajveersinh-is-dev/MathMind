# Cycle 6 Independent Release & Plugin Audit

| Field | Value |
| :--- | :--- |
| **Auditor role** | Independent Release & Plugin Auditor (Cycle 6) |
| **Date** | 2026-12-20 |
| **Repository** | `C:\Users\davea\OneDrive\Desktop\MathMind` (Git repository, `HEAD` = `origin/main` = `ac37ce6`) |
| **Audit type** | Read-only artifact audit. No repository source file was modified by this audit; the only file written is this review. |
| **Audit brief** | Verify zero-API-key agent MCP/plugin usage and check the listed release documents for drift, including the `152` vs `165` full-suite count. |

---

## 0. Verdict

**Zero-API-key requirement: PASS.** No provider credential is required or read by the MCP server, the Claude Code plugin, the OpenCode skill, or the shipped agent examples. The only credential-shaped variable in the system is the optional `MATHMIND_API_TOKEN`, which authenticates HTTP/SSE transports only; the stdio path used by every plugin/agent integration explicitly ignores it.

**MCP surface: PASS.** The server exposes exactly **18 tools, 4 guided prompts and 2 read-only resources**, verified statically in `backend/mathmind/mcp/server.py` and live over a real stdio `ClientSession` via `examples/claude_code/verify_claude_code.py` (exit 0).

**Claude Code plugin packaging: PASS with one defect (`C6-R-M-01`).** `claude plugin validate .` returns `✔ Validation passed` (one icon warning), but the bundled skill at `.claude-plugin/skills/mathmind/SKILL.md` is **not** loaded: the validator reports only `mcpServers: mathmind` under "Provides", and Claude Code scans `skills/` at the plugin root unless the manifest declares a `skills` path.

**Release provenance: FAIL for release readiness (`C6-R-H-01`).** The audited release artifacts are uncommitted and unpublished: at audit start 27 tracked files were modified and `.mcp.json`, `.claude-plugin/`, `.opencode/` and `examples/claude_code/` were untracked, while `HEAD` equals `origin/main` at `ac37ce6`. The published MCP server (at `HEAD`) has 0 guided prompts; the 4 prompts exist only in the working tree.

**Document consistency: FAIL on the full-suite count (`C6-R-M-02`).** Every current-state document records `152 passed`, while the current tree collects **165 tests**. This audit's full run passed 165 (387.44 s, 0 failed, 0 skipped), but the count in the documents is stale; they do disclose that a fresh run is required after the Wave 13 repairs, which mitigates but does not remove the drift.

**Test-suite determinism: FAIL (`C6-R-H-02`).** The 165-test suite is not reliably green. The regression test `test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks` fails in isolation (independently reproduced here: 1 failed in 1.29 s, `snapshots == []`), and the Cycle-6 test-run report filed concurrently records `1 failed, 164 passed` for the full suite. The test races a 0.3 s cancellation timer against Lean startup and reads the shared `lean_workspace/.tmp_checks` directory, so it is both timing- and cross-process-sensitive.

### 0.1 Severity summary (findings raised by this audit)

| Severity | Count | IDs |
| :--- | ---: | :--- |
| Critical | 0 | — |
| High (new) | 2 | `C6-R-H-01`, `C6-R-H-02` |
| Medium (new) | 2 | `C6-R-M-01`, `C6-R-M-02` |
| Low (new) | 3 | `C6-R-L-01` … `C6-R-L-03` |
| Carried and re-confirmed (not re-counted) | 3 Low | `C4-R-L-01`, `C4-R-L-03`, `C4-R-L-04` |

No Critical finding was observed. The zero-API-key claim, the MCP tool/prompt/resource counts and the benchmark evidence identity (at audit start) were independently confirmed; the two-cycle review gate itself is not re-litigated here. Severities follow the definitions in `docs/ISSUE_LEDGER.md`.

### 0.2 Audited artifacts and verdicts

| Artifact | Verdict |
| :--- | :--- |
| `.mcp.json` | **Valid and zero-key**; byte-identical to `examples/claude_code/.mcp.json`; untracked (`C6-R-H-01`); `uv run` relies on the checkout being the working directory (`C6-R-L-03`) |
| `.claude-plugin/` | **Manifest valid** (`claude plugin validate .` → passed); **skill not loaded** (`C6-R-M-01`); untracked (`C6-R-H-01`) |
| `.opencode/skills/mathmind/SKILL.md` | **Valid** — discovered and offered as an available skill in this OpenCode session; frontmatter has `name` and `description`; no credential references |
| `examples/claude_code/` | **Accurate and working**; `.mcp.json` identical to the root file; `verify_claude_code.py` passes end to end; README's implication that the plugin loads the skill is wrong (`C6-R-M-01`); untracked (`C6-R-H-01`) |
| `MCP_INTEGRATION.md` | **Accurate** on zero-key setup, transports and the 18/4/2 surface; §4's skill description overstates what the plugin loads (`C6-R-M-01`) |
| `README.md` | **Accurate** on zero-key agent integration; documentation index still calls `BENCHMARKS.md` a draft (`C6-R-L-01`) |
| `SECURITY.md` | **Accurate** against the code (bind enforcement, optional bearer token, Host/Origin middleware, sandbox constants, Lean containment) |
| `LIMITATIONS.md` | **Accurate** except the stale `152 passed` test state (`C6-R-M-02`), the implicit claim that the suite is green (`C6-R-H-02`), and the publication claim, which omits the uncommitted working tree (`C6-R-H-01`) |
| `FINAL_REPORT.md` | **Benchmark and review figures accurate**; stale `152` test state (`C6-R-M-02`); suite-green claim not deterministic (`C6-R-H-02`); §18 listing incomplete (`C4-R-L-04`); `M1–M9` commit claim not traceable to the 12-commit history (`C6-R-L-02`) |
| `docs/ISSUE_LEDGER.md` | **Gate accounting accurate**; stale `152` (`C6-R-M-02`); `M1–M9` claim (`C6-R-L-02`); publication claim (`C6-R-H-01`) |
| `docs/DEVELOPMENT_LOG.md` | **Historically accurate**; current-state `152` (`C6-R-M-02`); `M1–M9` claim (`C6-R-L-02`) |

---

## 1. Scope, Method and Environment

### 1.1 Audited artifacts

As required by the Cycle-6 brief: `.mcp.json`, `.claude-plugin/`, `.opencode/skills/mathmind/`, `examples/claude_code/`, `MCP_INTEGRATION.md`, `README.md`, `SECURITY.md`, `LIMITATIONS.md`, `FINAL_REPORT.md`, `docs/ISSUE_LEDGER.md` and `docs/DEVELOPMENT_LOG.md`. `examples/opencode/opencode.json` and `examples/opencode/verify_opencode.py` were read in support of the zero-key check.

### 1.2 Method

1. Read every listed document end to end.
2. Enumerated the registered MCP tools, prompts and resources in `backend/mathmind/mcp/server.py` (`@server.tool`/`@server.prompt`/`@server.resource` names) and compared them with the skills and `MCP_INTEGRATION.md`.
3. Searched the backend, plugin, skill and example trees for credential-shaped variables and provider SDKs; inspected `core/config.py` and the stdio branch of `mcp/server.py`.
4. Ran `claude plugin validate .` (Claude Code 2.1.348) and `examples/claude_code/verify_claude_code.py` against the live server.
5. Collected and ran the full backend suite on the current tree; ran Ruff on the current tree.
6. Checked Git provenance (`git status`, `git log`, `git rev-parse HEAD origin/main`, `git ls-remote`, `git ls-files`) and compared the committed MCP server with the working tree.
7. Re-hashed `benchmarks/results/latest_report.json` against the Cycle-5 audit hash (it matched at audit start; a concurrent run later replaced the file, see §4).

### 1.3 Environment observed

- Python 3.15.2 (`.venv`), pytest 9.2.0; Windows 11; Claude Code 2.1.348; `claude` CLI at `C:\Users\davea\.local\bin`.
- Git repository present with 12 commits on `main`; `origin` = `https://github.com/rajveersinh-is-dev/MathMind.git`.
- No external LLM keys were present or needed.

### 1.4 What this audit did not run, and why

- **Frontend typecheck/Vitest/build, `lake build`, demos, benchmarks, clean-room script.** Outside this brief's scope; the Cycle-6 independent test run covers the frontend, and the benchmark report was unchanged at audit start (hash below; a concurrent run later replaced `latest_report.json`). `lake build` would also write build artifacts into the tree.
- **A clean clone of the remote repository.** Not needed: `git ls-remote` shows `origin/main` = local `HEAD` = `ac37ce6`, so the published tree is exactly the committed tree.

---

## 2. Zero-API-Key Verification (PASS)

| Check | Evidence | Result |
| :--- | :--- | :---: |
| Root `.mcp.json` environment | Only `MATHMIND_LOG_LEVEL=WARNING` (line 8); no key/token/secret | PASS |
| `examples/claude_code/.mcp.json` | Byte-for-byte identical to the root file (text comparison) | PASS |
| Plugin manifest | `.claude-plugin/plugin.json` declares no `userConfig`, no credential, no provider dependency | PASS |
| Skills | Both `SKILL.md` files state the zero-key policy; no credential reference in `.claude-plugin/` or `.opencode/` beyond that statement | PASS |
| Agent examples | `grep` for `API_KEY`/`OPENAI`/`ANTHROPIC`/`GEMINI`/`api_key` in `examples/` → no matches | PASS |
| Backend configuration | `core/config.py` reads only `MATHMIND_*` settings; the sole credential is optional `MATHMIND_API_TOKEN` (line 115), used for HTTP/SSE auth | PASS |
| stdio transport | `mcp/server.py` lines 1228–1237: "Local trust … no bind check or bearer token applies" | PASS |
| Provider SDKs | No `openai`/`anthropic`/`google`/`litellm`/`langchain` dependency in `pyproject.toml` | PASS |
| Benchmark-only key | `benchmarks/runner.py`/`agents.py` read `OPENAI_API_KEY` only for an optional external-LLM comparison; the checked-in reports record `present=False` | PASS (not required) |
| Live handshake | `verify_claude_code.py` asserts `.mcp.json` has no credential-shaped env keys, then completes a real stdio session with only `MATHMIND_LOG_LEVEL` set | PASS |

Live run (exit 0):

```text
[claude-code] Verified 18 MCP tools, 2 resources, 4 guided prompts;
structure=CANDIDATE; stored=ki_296f97e94e2a4d4b (CANDIDATE_KNOWLEDGE).
```

The preceding `knowledge_store` rejection line is the script's intentional anti-conflation negative test (`TIER_PROMOTION_ERROR`, HTTP 422) and is expected.

---

## 3. Plugin and MCP Surface Verification

### 3.1 Surface counts (static and live)

| Surface | `server.py` registrations | Live stdio session | Documents | Match |
| :--- | :---: | :---: | :---: | :---: |
| Tools | 18 (`name=` lines 407–978) | 18 | 18 | YES |
| Prompts | 4 (`investigate_problem`, `discover_and_verify_invariant`, `refute_or_repair_conjecture`, `formalize_and_verify_lean4`) | 4 | 4 | YES |
| Resources | 2 (`mathmind://operators/catalog`, `mathmind://knowledge/tiers`) | 2 | 2 | YES |

The tool-name set in `examples/claude_code/verify_claude_code.py` (`EXPECTED_TOOLS`) equals the server's registered set exactly, and every prompt template was invoked by the live session.

### 3.2 `claude plugin validate .`

```text
Validating plugin manifest: ...\.claude-plugin\plugin.json
Provides:
  ❯ mcpServers: mathmind stdio uv ["run","mathmind-mcp","--transport","stdio"]
Runs:
  ❯ mcpServerEnv: mathmind ["MATHMIND_LOG_LEVEL"]
...
✔ Validation passed
```

- One warning: no plugin icon (`ICON_MISSING`) — a directory-listing nicety, not a defect.
- **The skill is absent from "Provides".** This is the reproducible evidence for `C6-R-M-01`.

### 3.3 OpenCode skill

`.opencode/skills/mathmind/SKILL.md` is discovered by OpenCode in this session (it is listed among the available skills with its frontmatter description), so the OpenCode integration is empirically valid. `examples/opencode/opencode.json` declares the same stdio server with only `MATHMIND_LOG_LEVEL` and no credential.

---

## 4. Reproduced Evidence

| # | Check | Command | Result |
| :--- | :--- | :--- | :--- |
| 1 | Test collection | `.venv\Scripts\python.exe -B -m pytest tests/ --collect-only -q -p no:cacheprovider` | **165 tests collected** in 0.92 s |
| 2 | Full backend suite | `.venv\Scripts\python.exe -B -m pytest tests/ -q -p no:cacheprovider --tb=short` | **PASS in this run** — `165 passed in 387.44s (0:06:27)`, 0 failed, 0 skipped; not deterministic (row 2b) |
| 2b | Isolated re-run of the cancellation regression test | `.venv\Scripts\python.exe -B -m pytest "tests/regression/test_wave2_repairs.py::test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks" -q -p no:cacheprovider` | **FAIL** — `1 failed in 1.29s`; `AssertionError: expected a temporary Lean file to exist while the check was running` (`snapshots == []`) |
| 3 | Ruff | `.venv\Scripts\ruff.exe check backend tests benchmarks demos examples` | **PASS** — `All checks passed!` |
| 4 | Plugin validation | `claude plugin validate .` | **PASS** — `✔ Validation passed`; 1 icon warning; provides `mcpServers` only |
| 5 | Live zero-key MCP session | `.venv\Scripts\python.exe examples\claude_code\verify_claude_code.py` | **PASS** — exit 0; 18 tools, 2 resources, 4 prompts |
| 6 | Benchmark evidence identity | `Get-FileHash benchmarks/results/latest_report.json -Algorithm SHA256` | At audit start: `0f006f3e…ba466`, identical to the Cycle-5 audited hash. Mid-audit, a concurrent session replaced `latest_report.json` with a 2.7 KB report `rep_9d4e02d9bca8` (mtime 2026-12-20 00:08:02); the original `rep_5c8d01e28044.json` is unchanged |

Notes on the timings: the wall time of run (2) is not comparable to the earlier ~170 s measurements because a second pytest suite was executing concurrently on the same host during this audit. Run (2) used `-B` and `-p no:cacheprovider`, so it wrote no bytecode or pytest cache into the repository.

The concurrently filed Cycle-6 test-run report (`docs/reviews/cycle6_test_run.md`) records `1 failed, 164 passed` for the same suite; the failure is the same cancellation test as row 2b, on a different assertion. Its full run failed on post-cancellation cleanup (a leftover `.lean` file), while both isolated re-runs failed earlier, on the "temp file observed while running" precondition. The test uses a 0.3 s timer and reads the shared `lean_workspace/.tmp_checks` directory, so it is sensitive both to Lean startup latency and to concurrent Lean activity from another process.

The mid-audit replacement of `latest_report.json` by a concurrent benchmark run is a live instance of the open `M-08` finding ("benchmark run pollutes repository"). The `FINAL_REPORT.md` benchmark figures remain checkable against the unchanged full report `benchmarks/results/rep_5c8d01e28044.json`.

The increase from 152 to 165 tests is explained by the working tree's test changes: `git diff -- tests/` adds 12 `def test_` functions (all in `tests/regression/test_wave2_repairs.py`) plus one `@pytest.mark.parametrize` marker (which accounts for the 13th collected case), and removes none. No test was deleted.

---

## 5. Findings

### 5.1 Critical

**None (0).**

### 5.2 High

#### `C6-R-H-01` — Release artifacts are uncommitted and unpublished

- **Severity:** High (release provenance; same class as the former `H-05`).
- **Evidence:**
  - At the start of this audit, `git status --short` showed **27 modified tracked files** and **4 untracked paths**: `.mcp.json`, `.claude-plugin/`, `.opencode/`, `examples/claude_code/`. `git diff --stat` reported +1709/−336 lines. (Concurrent sessions later rewrote `benchmarks/results/latest_report.json` and added Cycle 6 review files; neither was written by this audit.)
  - `git rev-parse HEAD origin/main` returns the same commit `ac37ce654687f146758edd0bf24edab1008b9f30`, and `git ls-remote --heads origin` confirms `refs/heads/main` is that commit. The working-tree changes are therefore **not** on GitHub.
  - `git show HEAD:backend/mathmind/mcp/server.py` registers **18 tools, 2 resources and 0 prompts**; the working tree registers **18 tools, 2 resources and 4 prompts**. The four guided prompts that every document presents as delivered exist only in uncommitted files.
- **Document claims affected:** `FINAL_REPORT.md` line 7 and §19 ("Git provenance … established … published to GitHub"), `docs/ISSUE_LEDGER.md` lines 7, 419 ("commits pushed individually"), `LIMITATIONS.md` item 14 ("repository is published … closing `H-05`").
- **Impact:** a user who clones the published repository does not receive the Claude Code plugin, the OpenCode skill, the root `.mcp.json`, the Claude Code example, the four MCP prompts, or the Wave 13 source repairs that the documents describe as released.
- **Disposition:** commit and push the working tree (or the intended subset), then re-run the full suite; do not tag a release from a dirty tree.

#### `C6-R-H-02` — The cancellation regression test is not deterministic

- **Severity:** High (test failure; a test-harness race, not evidence that cancellation itself is broken). The test already exists at `HEAD`; it is not introduced by the Wave 13 working-tree changes.
- **Evidence:**
  - `tests/regression/test_wave2_repairs.py:1103-1150` starts `verify_lean_code` on a `slowFib 36` `by decide` proof, cancels after **0.3 s**, then requires (line 1146) that a temporary `.lean` file was observed while running and (line 1150) that `.tmp_checks` is unchanged afterwards.
  - This audit's isolated run: **FAIL at line 1146** (`snapshots == []`) in 1.29 s.
  - `docs/reviews/cycle6_test_run.md` (filed concurrently): full run `1 failed, 164 passed`, failing at line 1150 with a leftover `.lean` file; its isolated re-run also failed at line 1146.
- **Root cause / impact:** the 0.3 s timer can fire before Lean has created its temp file, and the test reads the shared `lean_workspace/.tmp_checks` directory, so a concurrent Lean check from another process can also corrupt its before/after set comparison. The leftover-file failure may be a real cleanup race or the same cross-process interference; either way the test is not a reliable signal. The release suite is therefore intermittently red, and the property the test claims to establish (cancelled checks clean up) is not actually demonstrated by it.
- **Disposition:** make the test deterministic (wait until the temp file appears before cancelling, use an isolated workspace/temp directory, and assert cleanup with a bounded wait), or replace it with a direct unit test of the cleanup path.

### 5.3 Medium

#### `C6-R-M-01` — The Claude Code plugin does not load its bundled skill

- **Severity:** Medium (functional packaging gap; the MCP server itself loads).
- **Evidence:**
  - The skill lives at `.claude-plugin/skills/mathmind/SKILL.md`. Per the Claude Code plugin reference, every component except the manifest belongs at the plugin root; the default skill location is `skills/`, and a manifest `skills` key can add directories.
  - `.claude-plugin/plugin.json` declares no `skills` key (only `mcpServers`).
  - `claude plugin validate .` lists `mcpServers: mathmind` under "Provides" and no skill.
- **Document claims affected:** `README.md` line 83, `MCP_INTEGRATION.md` lines 107–108, `examples/claude_code/README.md` lines 39–41, `FINAL_REPORT.md` line 434, `docs/DEVELOPMENT_LOG.md` Wave 13 ("companion skill").
- **Fix:** move the skill to `skills/mathmind/SKILL.md` at the repository root (preferred), or add `"skills": ["./.claude-plugin/skills"]` to `plugin.json`; update `examples/claude_code/verify_claude_code.py` line 100 accordingly.

#### `C6-R-M-02` — Current-state full-suite evidence is stale (`152` recorded vs `165` observed)

- **Severity:** Medium (recurrence of the `C4-R-M-01` / `C3-R-M-04` class).
- **Evidence:** the current tree collects 165 tests (this audit's full run: 165 passed in 387.44 s; Cycle 5 documents recorded 152). No checked-in document states 165.
- **Document claims affected:** `FINAL_REPORT.md` lines 7 (`152/152 pytest`), 31, 280, 287, 378; `LIMITATIONS.md` item 13; `docs/ISSUE_LEDGER.md` lines 3, 7, 400–402, 420; `docs/DEVELOPMENT_LOG.md` line 310.
- **Mitigation:** every one of those documents explicitly says the Wave 13 repairs post-date the recorded run and that a fresh run is required.
- **Disposition:** update the current-state figures to `165 passed` (citing this review and the Cycle-6 test run) and keep the 152/140 figures only as marked history.

### 5.4 Low

#### `C6-R-L-01` — README still labels `BENCHMARKS.md` a draft

`README.md` line 103: "Benchmark methodology … (Draft — final numbers in M9)", while `BENCHMARKS.md` opens with "Status: measured" and reports the final `rep_5c8d01e28044` numbers.

#### `C6-R-L-02` — The `M1–M9` commit claim is not traceable to the Git history

`FINAL_REPORT.md` line 7, `docs/ISSUE_LEDGER.md` lines 3 and 407, and `docs/DEVELOPMENT_LOG.md` line 274 refer to "atomic milestone commits M1–M9". The repository has **12** commits (`705c656` … `ac37ce6`) with descriptive messages and no tags or labels mapping them to M1–M9. The provenance statement is directionally true (history exists and is pushed), but the M-label claim is unverifiable from the tree.

#### `C6-R-L-03` — Plugin MCP command relies on the working directory instead of `${CLAUDE_PLUGIN_ROOT}`

`.mcp.json` launches `uv run mathmind-mcp` with no `--project`. This works for the documented `claude --plugin-dir .` flow from the repository root, but a plugin installed outside the checkout may not resolve the project environment. Claude Code exports `${CLAUDE_PLUGIN_ROOT}` to stdio MCP servers, so `uv run --project "${CLAUDE_PLUGIN_ROOT}" mathmind-mcp --transport stdio` would be portable (the pattern is already documented in `examples/claude_code/README.md` Option C).

### 5.5 Carried items re-confirmed (not re-counted as new)

- `C4-R-L-01` — stale test-name citations in the ledger: all 18 test names sampled from the ledger's disposition tables are absent from the current `tests/` tree.
- `C4-R-L-02` — not re-confirmed: the previously cited "Twelve Medium and eight Low" text no longer appears in `FINAL_REPORT.md`, so this carried item may have been fixed in the working-tree edits without a ledger disposition.
- `C4-R-L-03` — `.env.example` lines 8–9 still say a non-loopback bind without a token "logs a security warning at startup", while `core/config.py::enforce_bind_security` refuses the bind (as `SECURITY.md` §0 states).
- `C4-R-L-04` — `FINAL_REPORT.md` §18 still lists `docs/reviews/` as `(wave1_*.md, cycle2_*.md)` and omits `examples/claude_code/`.
- `M-08` (Medium, benchmark run pollutes repository) was observed live: while this audit was running, a concurrent benchmark process overwrote `benchmarks/results/latest_report.json` with the 2.7 KB `rep_9d4e02d9bca8` report, while the checked-in evidence is the 400 KB `rep_5c8d01e28044` report (still intact).
- The earlier carried Medium/Low items in `docs/ISSUE_LEDGER.md` (e.g. `C3-R-M-03`, `C3-R-M-05`–`07`, `C2T-17`, `C4T-03`, `ARCH-09`, `ARCH-10`) remain open as recorded; none is re-classified here.

---

## 6. Release Gate Assessment

**Gate definition** (`docs/ISSUE_LEDGER.md`): at least two consecutive independent review-and-regression cycles with **0 unresolved Critical or High-severity issues**.

| Item | Status |
| :--- | :--- |
| Two-cycle review requirement (Cycle 4 + Cycle 5) | Recorded as MET; not re-litigated by this audit |
| Zero-API-key agent MCP/plugin requirement | **MET** (verified live) |
| MCP surface 18 tools / 4 prompts / 2 resources | **MET** in the working tree |
| Full backend suite deterministically green | **NOT MET** (`C6-R-H-02`) |
| Plugin delivers its bundled skill | **NOT MET** (`C6-R-M-01`) |
| Published release equals audited tree | **NOT MET** (`C6-R-H-01`) |
| Current-state documentation matches the tree | **NOT MET** (`C6-R-M-02`, `C6-R-L-01`–`02`) |

**Cycle 6 verdict: NOT RELEASE-READY.** Two new Highs block release: `C6-R-H-01` (the audited artifacts are not committed or published) and `C6-R-H-02` (the 165-test suite is not deterministically green). Two Mediums should also be fixed before tagging (`C6-R-M-01` skill delivery, `C6-R-M-02` test-count drift). The zero-API-key claim and the MCP surface counts are confirmed correct.

---

*End of Cycle 6 release audit. Severity totals: Critical 0, High 2, Medium 2, Low 3 (new); 3 carried Lows re-confirmed. Independent full-suite run: `165 passed in 387.44s`, 0 failed, 0 skipped, with one timing-sensitive test failing in isolation (`1 failed in 1.29s`).*
