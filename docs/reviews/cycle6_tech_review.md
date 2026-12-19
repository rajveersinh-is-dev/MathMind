# Cycle 6 Independent Technical Review (Architecture · Mathematics · Adversarial Security)

| Field | Value |
| :--- | :--- |
| **Project** | MathMind (`C:\Users\davea\OneDrive\Desktop\MathMind`) |
| **Cycle** | 6 (independent re-review of the Wave 13 repair set) |
| **Date** | 2026-12-20 (review started 2026-12-19; the date rolled over during probing) |
| **Reviewer role** | Architect + Mathematical Researcher + Adversarial Security Reviewer (combined) |
| **Scope** | Wave 13 working-tree repairs: `core/sandbox.py`, `core/schemas.py`, `core/worker_runner.py`, `knowledge/`, `verification/lean_backend.py`, `engines/`, `operators/`, `api/`, `mcp/server.py` |
| **Mode** | Review-only. No repository source file was modified. Probe scripts live outside the repository (`C:\Users\davea\AppData\Local\Temp\opencode\cycle6\`); this report is the only repository file created. |
| **Environment** | Windows (win32), Python 3.15.2 (`.venv`), host Lean 4.37.1, workspace toolchain `leanprover/lean4:v4.38.0-rc2`, MCP 2.3.0, FastAPI 0.168.1, Starlette 1.10.0, uvicorn 0.57.0, SQLAlchemy 2.1.10, SymPy 1.14.0, Pydantic 2.14.4 |
| **Reference inputs** | `docs/ISSUE_LEDGER.md` (§4 Wave 13), `docs/DEVELOPMENT_LOG.md`, `docs/reviews/cycle5_tech_review.md`, `cycle5_release_review.md`, `cycle5_test_run.md`, `SECURITY.md`, `LIMITATIONS.md`, the Wave 13 tests in `tests/regression/test_wave2_repairs.py` |

---

## 0. Verdict

**PASS on the Critical/High gate for Cycle 6: 0 Critical, 0 High.**

All 20 named probe groups requested for this cycle were re-run against the current tree: `C4T-01`, `C4T-02`, `C5T-01`–`C5T-13`, `C3T-03`–`C3T-06`, and the `Mathlib.Data` vs `Mathlib.Tactic` import policy. Eighteen are confirmed resolved by live reproduction, `C5T-13` is resolved at the reported site with a residual, and `C3T-06` is only partially resolved (Medium carried: the bind check is still not socket-level).

No Wave 13 repair introduced a new Critical or High defect, and no previously closed Critical/High finding regressed. The three named Lean-audit Critical/Medium items (`C3T-01`, `C3T-02`, `C3T-07`) were replayed and remain fixed.

**Severity counts for this review:**

| Severity | New in Cycle 6 | Carried and re-confirmed | Total recorded |
| :--- | :---: | :---: | :---: |
| **Critical** | **0** | 0 | **0** |
| **High** | **0** | 0 | **0** |
| **Medium** | 0 | 1 (`C3T-06`, partially resolved) | **1** |
| **Low** | 9 (`C6T-01` … `C6T-09`) | 1 (`C5T-13`, partially resolved) | **10** |

Resolved and re-confirmed in this cycle: `C4T-01`, `C4T-02`, `C5T-01`–`C5T-12`, `C3T-03`, `C3T-04`, `C3T-05`, `C2T-07`, `C2T-09`, `C2T-10`, and the Mathlib import policy. The two-cycle release gate recorded in `docs/ISSUE_LEDGER.md:7` (Cycle 4 + Cycle 5) is not disturbed: Cycle 6 records zero new Critical/High after the Wave 13 changes.

Other ledger Medium/Low items (`C2T-17`, `C4T-03`, `ARCH-09`, `ARCH-10`, `C3-R-M-*`, release Lows, `STR-*`, `REP-*`, `INV-*`, `ANA-*`, …) were **not re-tested** this cycle and remain carried per the ledger, exactly as in prior reviews.

---

## 1. Method and Evidence Standard

Every statement below is backed by at least one of:

- **Diff-based code audit** — the Wave 13 repairs are the uncommitted working-tree changes against commit `ac37ce6`; every hunk in the scoped files was read (`git diff -- <file>`).
- **Live reproduction** on this host with my own probe scripts (not the repair author's tests), written under `C:\Users\davea\AppData\Local\Temp\opencode\cycle6\`.
- **Project tooling** — the full pytest suite and `ruff check`.

**Tool results on this tree**

| Check | Command | Result |
| :--- | :--- | :--- |
| Lint | `.venv\Scripts\python.exe -m ruff check backend tests benchmarks demos examples` | **PASS** — `All checks passed!` |
| Full test suite | `.venv\Scripts\python.exe -m pytest -q` | **PASS** — `165 passed in 382.58s (0:06:22)` (Wave 13 added 13 tests to the Cycle 5 count of 152) |
| Cycle 6 probes (6 scripts) | see Appendix B | All requested probes reproduced; no Critical/High |

The full-suite figure `152 passed` recorded in `FINAL_REPORT.md`, `LIMITATIONS.md` and the Cycle 5 reviews is now superseded by this fresh run of **165 passed**. The documents already flag that Wave 13 post-dates the 152 run and that a fresh run was required; this review supplies it.

---

## 2. Wave 13 Repair Audit

The table records, per repair group, the claim in `docs/ISSUE_LEDGER.md` §4, the code evidence in the working tree, the independent live evidence, and the disposition.

### 2.1 `core/sandbox.py`, `engines/experiment.py`, `core/worker_runner.py`

| ID | Claimed repair | Code evidence | Independent live evidence (Appendix B.1) | Disposition |
| :--- | :--- | :--- | :--- | :--- |
| `C5T-03` | `pow()` exponent bounded in the Level-2 guard | `sandbox.py:778-796` checks `pow`'s second positional/`exp=` keyword with `_extract_constant_number`; `:339-370` now folds `ast.Pow` into a cheap float magnitude estimate (`float(abs(left)) ** right`, `OverflowError → inf`) | `pow(10, 10 ** 9)`, `pow(10, exp=10 ** 9)`, `pow(10, 999999999)`, `pow(10, -(10 ** 9))`, `pow(10, 10 ** 9 + 0)`, `pow(10, 10 ** 9 * 1)` all `SandboxViolationError: Exponent magnitude … exceeds limit (1000)` in 0.00 s; controls `pow(2, 10)`, `pow(2, 3, 5)`, `pow(10, 10 ** 3)` allowed | **RESOLVED** |
| `C5T-04` | f-string conversion specifiers preserved | `sandbox.py:200-231` `_find_postfix_factorial_bang` tracks quote/escape state and skips `!` inside literals | `f"{x!r}" == "3"` → `True`; `f"{x!s}"`, `f"{x!a}"`, nested-key f-string, `"hello!" == "hello!"`, `x != 3`, `5! == 120`, `3!! == 720` all correct | **RESOLVED** (residual `C6T-09`: nested same-quote f-strings) |
| `C2T-09` | Parameter grids capped before materialisation | `experiment.py:96-158` caps `range`/`arange`/`linspace` at `max_points` *before* list construction; `:332` passes `max_points=max(1, max_iterations)` | `0..10^9` int range with cap 50 → 50 values in 0.00 s (`truncated: True`); `0..10^6` step 0.5 → 50 values; `linspace` count `10^9` → bounded | **RESOLVED** (residual `C6T-08`: per-parameter, not aggregate) |
| `C2T-10` | `assign_pid` failure surfaced | `sandbox.py:882`, `worker_runner.py:468`, `lean_backend.py:770` log a warning when `assign_pid` returns false on Windows | Code inspection; the memory cap is still *absent* on assignment failure, but it is no longer silent | **RESOLVED (surfaced)** |

### 2.2 `core/schemas.py`

| ID | Claimed repair | Code evidence | Independent live evidence (B.2) | Disposition |
| :--- | :--- | :--- | :--- | :--- |
| `C3T-04` | Per-field request bounds | Every operator input, `LeanVerifyRequest` (`lean_source` 262 144, `theorem_name` 256, `expected_statement` 16 384), knowledge and benchmark request gained `max_length`/`max_items` (`schemas.py:128-437,501-510`) | `features` 1025 keys → `too_long` (1024 accepted); `lean_source` 262 145 chars → `string_too_long` (262 144 accepted); analogy `source` 257 keys → `too_long` (256 accepted); REST oversized field → `422 VALIDATION_ERROR`; 3 MiB body → `413 PAYLOAD_TOO_LARGE` | **RESOLVED** |

### 2.3 `knowledge/`

| ID | Claimed repair | Code evidence | Independent live evidence (B.3) | Disposition |
| :--- | :--- | :--- | :--- | :--- |
| `C5T-02` | `canonical_form` derived, not client-trusted, on verified items | `repository.py:353-359` (create), `:495-536` (promotion), `:957-967` (import) force `statement_text` for `VERIFIED_KNOWLEDGE` | Verified create with `canonical_form="RH"` stored `'1 = 1'`; promotion of a candidate aliased `RH-alias` stored `'1 = 1'`; candidate aliases are preserved | **RESOLVED** |
| `C5T-10` | Dedup uniqueness | `models.py:43-55` declares the unique index `(structural_fingerprint, canonical_form, tier, version)`; `db.py:115-160` mirrors it at startup; `repository.py:327-343,429-457` handles the `IntegrityError` race | `PRAGMA index_list` shows `uq_knowledge_dedup_version unique=1`; raw duplicate insert → `IntegrityError`; simulated missed SELECT → recovered existing item (`created=False`, same id); `on_duplicate='error'` → `DuplicateKnowledgeError`; `create_version` → version 2 with parent; two real concurrent threads both returned the same id and the table holds exactly 1 row | **RESOLVED** (residual `C6T-03`) |
| `C2T-07` | Live owner never failed on heartbeat age alone | `db.py:231-292` parses the heartbeat and only warns for a live owner | Live child PID + year-2000 heartbeat → left `RUNNING`; dead PID 999999 → `FAILED`; legacy NULL owner → `FAILED` (`reconciled=2`) | **RESOLVED** |

### 2.4 `verification/lean_backend.py`

| ID | Claimed repair | Code evidence | Independent live evidence (B.4) | Disposition |
| :--- | :--- | :--- | :--- | :--- |
| `C4T-01` | Fallback statement comparison no longer accepts a source-defined alias | `lean_backend.py:1287` requires `clean_sig is not None` before the notation fallback | `def RH := True; theorem t : RH := trivial` with expected `RH` → `verified=False matched=False exit=0`; control `1 + 1 = 2` → `verified=True matched=True` | **RESOLVED** |
| `C4T-02` | A genuine `theorem t : True` verifies | `lean_backend.py:1278,1283-1285,1296-1298` accepts `True` only against the literal expected claim `True` | expected `True` → `verified=True matched=True`; same theorem with expected `1 = 1` → `verified=False matched=False` | **RESOLVED** |
| Mathlib policy | `Mathlib.Data`/`Algebra`/`NumberTheory`/`Logic` accepted, `Mathlib.Tactic`/`Meta` blocked | `lean_backend.py:46-58,378-396`: prefix allowlist, only when `probe_mathlib_available()` | Scans: `Mathlib.Data.Nat.Basic`, `Mathlib.Logic.Basic`, `Mathlib.Algebra.Group.Defs` → no forbidden tags; `Mathlib.Tactic`, `Mathlib.Meta`, bare `Mathlib`, `Mathlib.DataX` → `unauthorized_import`. Live verification with `import Mathlib.Data.Nat.Basic` → `verified=True matched=True exit=0`. | **RESOLVED** (claim-accuracy residual `C6T-01`) |

### 2.5 `engines/`

| ID | Claimed repair | Code evidence | Independent live evidence | Disposition |
| :--- | :--- | :--- | :--- | :--- |
| `C5T-01` | Failed `simplify` is not a refutation | `analogy.py:1273-1290`: only an exact non-zero *numeric* residual returns `False`; a symbolic residual returns `None` (→ `INCONCLUSIVE`) | `log(x*y) = log(x) + log(y)` → `INCONCLUSIVE/INCONCLUSIVE`; `sqrt(x**2) = x` → `INCONCLUSIVE` (conservative); `x + 1 = x` → `REFUTED/REFUTED` | **RESOLVED** |

### 2.6 `operators/`

| ID | Claimed repair | Code evidence | Independent live evidence (B.5) | Disposition |
| :--- | :--- | :--- | :--- | :--- |
| `C5T-05` | `cancel_job` cannot overwrite a terminal status | `job_manager.py:434-459` re-checks under `only_if_active` inside one session | `cancel_job` on a `COMPLETED` job returned `COMPLETED` and the persisted row stayed `COMPLETED` | **RESOLVED** |
| `C5T-07` | Telemetry failure cannot fail a successful run | `registry.py:303-321` wraps `LearningLayer.record_execution` in a defensive handler | With `record_execution` forced to raise, `invoke_operator` still returned an `OperatorOutput` (`CANDIDATE`) | **RESOLVED** |
| `C5T-09` | Queue-capacity race | `job_manager.py:110-133,255-275,346-365` reserves a slot under the lock before the task exists and releases it on failure | Cap 2: two submissions reserved, third → `JobQueueFullError (2/2)`; after completion a fourth was accepted | **RESOLVED** |
| `C5T-11` | Pre-start cancellation writes a terminal status | `job_manager.py:152-163` writes `CANCELLED` from the done-callback when the task never ran | Task cancelled before first step → persisted status `CANCELLED` | **RESOLVED** |

### 2.7 `api/`

| ID | Claimed repair | Code evidence | Independent live evidence (B.2) | Disposition |
| :--- | :--- | :--- | :--- | :--- |
| `C5T-06` | Experiment endpoint raises 404 instead of returning an unrelated record | `routes/experiments.py:63-72` raises `KnowledgeNotFoundError` | With the operator returning no record id → `404 NOT_FOUND` | **RESOLVED** |
| `C5T-08` | Root `/health` and API docs no longer leak without auth | `app.py:58-62,224-259`: only `/api/v1/health` and `OPTIONS` are exempt | Token app: `/health`, `/docs`, `/openapi.json`, `/redoc` → 401; with token → 200; `/api/v1/health` → 200 both ways | **RESOLVED** |
| `C5T-12` | Unknown `dataset_id` returns 4xx | `routes/benchmarks_demos.py:50-56,70-80` maps `KeyError` → `KnowledgeNotFoundError` | Unknown dataset → `404 NOT_FOUND`; `public_core` → 200 | **RESOLVED** |
| `C3T-03` | Request-scoped token on synchronous verify paths | `routes/verification.py:37-59` creates a `CancellationToken`, passes it, and cancels it on task cancellation | Injected verifier observed the token cancelled 0.32 s after the request task was cancelled at 0.30 s | **RESOLVED** (documentation caveat `C6T-04`) |
| `C3T-04` | Per-field bounds and MCP body cap | See §2.2; MCP transport cap in `mcp/server.py:1253` | REST bounds live; MCP tool cap live; `run()` passes `max_request_body_size` to both HTTP transports (verified against mcp 2.3.0's signatures) | **RESOLVED** (embedded-app caveat `C6T-05`) |
| `C3T-05` | Loopback `Host`/`Origin` validation | `app.py:262-360,474-480` installs `HostOriginValidationMiddleware` on loopback binds | `Host: evil.example` → 400 `INVALID_HOST`; `Origin: http://evil.example` → 403 `INVALID_ORIGIN`; `Origin: null` → 403; loopback/CORS origins → 200 | **RESOLVED** (edge cases `C6T-06`) |
| `C3T-06` | Bind enforcement at app level, not only entrypoint | `app.py:421` checks `settings.host` when the app is built; `mcp/server.py:1165-1178` builds the module-level MCP server with the configured token | `create_app(host='0.0.0.0', no token)` → refused; token → accepted; `127.0.0.1` → accepted. MCP HTTP app without/wrong token → 401, right token → 400 protocol error. **The actual uvicorn socket host is still not inspected.** | **PARTIALLY RESOLVED** — Medium carried |

### 2.8 `mcp/server.py`

| ID | Claimed repair | Code evidence | Independent live evidence (B.6) | Disposition |
| :--- | :--- | :--- | :--- | :--- |
| `C5T-13` | Validation errors no longer echo input | `server.py:72-85,236-245`: `_safe_validation_errors` keeps only loc/msg/type | In-body `timeout_s=0.1` error → sanitized JSON (no input). **Framework-level** bad `limit` → `ToolError: … input_value='SENTINEL_ECHO_C6' …` (echo remains) | **PARTIALLY RESOLVED** — Low carried |
| `C3T-03` (MCP half) | Token threaded into MCP verify | `server.py:946-961` | Injected verifier observed cancellation 0.31 s after the task was cancelled | **RESOLVED** |
| `C3T-04` (MCP half) | Tool-argument cap | `_enforce_argument_size` at every tool boundary (`server.py:266,752,806,855,907,930,971,983`) | 2 MiB + 10 B query → `PayloadTooLarge / PAYLOAD_TOO_LARGE` with `observed_bytes=2097317` | **RESOLVED** |
| Prompts | Four guided prompts | `server.py:990-1160` | The suite's prompt test passed; 4 prompts listed/fetched | **RESOLVED** |

---

## 3. Named Probe Re-Tests (exact outputs)

### 3.1 `Mathlib.Data` vs `Mathlib.Tactic`

```
scan 'Mathlib.Data.Nat.Basic': forbidden=[]
scan 'Mathlib.Logic.Basic': forbidden=[]
scan 'Mathlib.Algebra.Group.Defs': forbidden=[]
scan 'Mathlib.Tactic': forbidden=['unauthorized_import:Mathlib.Tactic']
scan 'Mathlib.DataX (prefix must not match)': forbidden=['unauthorized_import:Mathlib.DataX']
scan 'Mathlib.Meta': forbidden=['unauthorized_import:Mathlib.Meta']
scan 'bare Mathlib': forbidden=['unauthorized_import:Mathlib']
verify Mathlib.Data.Nat.Basic: verified=True matched=True exit=0 axioms=[] unintended=[] forbidden=[] (13.7s)
```

The prefix test is exact (`Mathlib.DataX` is not `Mathlib.Data`), and a permitted import is usable end-to-end. A permitted import is not a *tactic closure* boundary, however: `import Mathlib.Data.Nat.Basic` transitively makes `native_decide`, `decide +native` and `omega` available (both native tactics are refused by Lean 4.38 itself unless `trustEvalAsAxioms` is set, and `set_option`/`native_decide` are Stage-1 forbidden). See `C6T-01`.

### 3.2 `C4T-01` (source-defined alias)

```
RH := True, expected RH: verified=False matched=False exit=0 axioms=[] unintended=[] forbidden=[] (11.2s)
control: real proposition: verified=True matched=True exit=0 axioms=[] unintended=[] forbidden=[] (11.2s)
```

### 3.3 `C4T-02` (genuine `True` theorem)

```
True theorem, expected True: verified=True matched=True exit=0 axioms=[] unintended=[] forbidden=[] (11.3s)
True theorem, expected 1 = 1: verified=False matched=False exit=0 axioms=[] unintended=[] forbidden=[] (11.3s)
```

### 3.4 `C3T-01` / `C3T-02` / `C3T-07` regression replay

```
C3T-01 SPOOF 0 = 1: verified=False matched=False exit=0 axioms=['propext'] unintended=[] forbidden=[] (11.5s)
C3T-01 CONTROL (0 : Fin 1) = 1: verified=True matched=True exit=0 axioms=['propext'] unintended=[] forbidden=[] (11.4s)
C3T-02/07 skipKernelTC + unsafeCast : False: verified=False matched=False exit=1 axioms=[] unintended=[] forbidden=['unsafeCast', 'set_option', 'debug.skipKernelTC'] (0.0s)
C3T-02 parser: segment="'t' depends on axioms: [lcProof]"; parse(segment)=(True, ['lcProof']); missing end sentinel=None
```

The parser-level property is the sentinel boundary, not rejection of every forged line: a fully forged line *inside* the UUID-delimited segment parses as `(True, ['propext'])`. Submitted source cannot emit between the per-run sentinels (no `macro`/`elab`/`initialize`/`run_cmd`, all Stage-1 forbidden), so this is not a bypass; it is noted for accuracy.

### 3.5 `C5T-01` … `C5T-13`

| ID | Independent result | Status |
| :--- | :--- | :--- |
| `C5T-01` | log identity `INCONCLUSIVE`; `x + 1 = x` `REFUTED` | Resolved |
| `C5T-02` | verified create/promotion store `canonical_form='1 = 1'`, not `'RH'` | Resolved |
| `C5T-03` | six large-`pow` forms blocked at the guard; small/mod forms allowed | Resolved |
| `C5T-04` | `!r`/`!s`/`!a` f-strings, string bangs and `!=` correct; factorial still rewritten | Resolved |
| `C5T-05` | `COMPLETED` job stays `COMPLETED` after `cancel_job` | Resolved |
| `C5T-06` | missing experiment record → 404 | Resolved |
| `C5T-07` | telemetry exception swallowed; operator output returned | Resolved |
| `C5T-08` | `/health`, `/docs`, `/openapi.json`, `/redoc` → 401 without token, 200 with | Resolved |
| `C5T-09` | cap 2 enforced under reservation; slot released on completion | Resolved |
| `C5T-10` | unique index, IntegrityError recovery, 1 row under real concurrency | Resolved |
| `C5T-11` | pre-start cancel persists `CANCELLED` | Resolved |
| `C5T-12` | unknown dataset → 404, known → 200 | Resolved |
| `C5T-13` | in-body errors sanitized; framework-level errors still echo input | **Partial** |

### 3.6 `C3T-03` … `C3T-06`

| ID | Independent result | Status |
| :--- | :--- | :--- |
| `C3T-03` | REST and MCP verify paths cancel their token on task cancellation (0.32 s / 0.31 s after cancel); no production caller lacks a token | Resolved |
| `C3T-04` | REST 422 for oversized fields, 413 for oversized body; MCP tool cap 413; transport cap wired in `main()` | Resolved |
| `C3T-05` | bad `Host` → 400, bad/`null` `Origin` → 403, loopback origins → 200 | Resolved |
| `C3T-06` | app-level check works for the configured host; direct `uvicorn --host 0.0.0.0` still bypasses it, and `Host: localhost` is accepted on that socket | **Partial (Medium)** |

---

## 4. New Findings in Cycle 6

### 4.1 `C6T-01` (Low) — `Mathlib.Data` imports transitively load tactic modules, so the stated containment rationale is lexical, not a closure

**Component:** `verification/lean_backend.py:46-58,378-396`; `LIMITATIONS.md:12`; `SECURITY.md:77`.

**Evidence.** With `import Mathlib.Data.Nat.Basic` (permitted), `#check`-style elaboration accepts `by native_decide` and `by decide +native` (both refused by Lean 4.38's own trust check unless `trustEvalAsAxioms` is set) and `by omega`; `by norm_num` is *not* available. So permitted imports do pull in parts of `Mathlib.Tactic`, and the deny-list (`native_decide`, `set_option`, `Lean.ofReduceBool`, …) and the axiom audit are the actual controls, not the import allowlist.

**Assessment.** Low: no bypass was demonstrated. The dangerous spellings are Stage-1 forbidden, `set_option` is forbidden, and `#print axioms` would report any native axiom as unintended. The documentation's implication that blocking `Mathlib.Tactic` prevents tactic use is inaccurate.

**Recommendation.** State that the allowlist limits *directly importable* modules while permitted Mathlib modules may transitively provide sound tactics, and keep the deny-list + axiom audit as the named controls.

### 4.2 `C6T-02` (Low) — Most Wave 13 repairs are not pinned by regression tests

**Component:** `tests/regression/test_wave2_repairs.py`, `tests/integration/test_lean_verification.py`.

**Evidence.** Wave 13 added exactly 13 tests covering `C5T-01`–`C5T-06`, `C5T-12`, `C4T-01`, the Mathlib import policy and the prompts. `C4T-02` is covered by the modified integration test. There is no dedicated regression test for `C5T-07`, `C5T-09`, `C5T-10`, `C5T-11`, `C5T-13`, `C3T-03`–`C3T-06`, `C2T-07`, `C2T-09` or `C2T-10` (though `C5T-08` is covered by an updated existing test, and the suite passes at 165).

**Assessment.** Low (process): each repair was independently reproduced in this review, but without pins a future refactor can silently regress them.

**Recommendation.** Add one regression test per repaired item, mirroring the probes in Appendix B.

### 4.3 `C6T-03` (Low) — Dedup uniqueness is best-effort on legacy databases and adds an O(n) startup scan

**Component:** `knowledge/db.py:115-160`.

**Evidence.** `ensure_knowledge_dedup_index` returns `False` (log warning only) when pre-existing duplicate groups exist or the `CREATE INDEX` races. On such a database the check-then-insert race remains, with no user-facing signal beyond a log line. The duplicate `GROUP BY` also scans the whole `knowledge_items` table at every `init_db`. The shipped `data/mathmind.db` currently has 0 items and the index present.

**Assessment.** Low: fresh databases are protected, and the failure is fail-open only for a pre-existing inconsistent DB.

**Recommendation.** Surface the failure through `/api/v1/health` or refuse startup with an explicit remediation message; consider running the duplicate scan only when the index is absent.

### 4.4 `C6T-04` (Low) — The documented "client disconnect" cancellation is not established; only asyncio task cancellation is wired

**Component:** `LIMITATIONS.md:43`, `SECURITY.md:83`, `api/routes/verification.py:37-59`, `mcp/server.py:946-961`.

**Evidence.** Live probe confirms the token is cancelled when the request task is cancelled. No disconnect-driven cancellation was found in the installed uvicorn 0.57.0 / Starlette 1.10.0 (ASGI servers deliver `http.disconnect`; the handler task is not cancelled). The queued-semaphore wait also still has no queue timeout.

**Assessment.** Low (documentation accuracy / residual availability).

**Recommendation.** Either wire disconnect detection (`request.is_disconnected()` or a receive watcher) or reword the documentation to "server shutdown / task cancellation".

### 4.5 `C6T-05` (Low) — The 2 MiB MCP transport cap is applied only by `main()`

**Component:** `mcp/server.py:1253`.

**Evidence.** `main()` passes `max_request_body_size=MAX_MCP_ARGUMENT_BYTES` to `server.run(...)`. `mcp_server.streamable_http_app()` / `sse_app()` called directly (embedding, tests, the `mcp` CLI) use mcp 2.3.0's default `4194304` bytes. The per-tool 2 MiB argument cap still applies.

**Assessment.** Low: bounded either way, but the documented 2 MiB transport boundary is not universal.

**Recommendation.** Build the HTTP apps with the cap (e.g., pass it wherever `streamable_http_app()`/`sse_app()` are constructed) or document the 4 MiB default for embedded apps.

### 4.6 `C6T-06` (Low) — Host validation is skipped when no `Host` header is present, and the loopback name set is narrower than `is_loopback_host`

**Component:** `api/app.py:262-360`.

**Evidence.** `raw_host = headers.get(b"host")`; when absent, no check runs (HTTP/1.0 clients can omit `Host`). The middleware accepts only `127.0.0.1`, `localhost`, `::1`, `[::1]`, `testserver`, while an app bound to another `127.0.0.0/8` address (legal loopback, accepted by `is_loopback_host`) installs the middleware and then rejects its own `Host`.

**Assessment.** Low: browsers always send `Host`, so DNS rebinding is still blocked; the no-header path is not browser-reachable.

**Recommendation.** Reject requests with no `Host` on loopback binds, and derive the accepted set from `is_loopback_host`.

### 4.7 `C6T-07` (Low) — The allowlisted `Mathlib.Data.Real.Basic` is deprecated, and a cold first Mathlib import can exceed the default 30 s timeout

**Component:** `verification/lean_backend.py:46-58`; `core/schemas.py` `LeanVerifyRequest.timeout_s` default 30 s.

**Evidence.** Lean warns that `Mathlib.Data.Real.Basic` is deprecated in favour of `Mathlib.Basic.Real.Basic`, which is **not** allowlisted. The first Mathlib import after boot took 44 s wall (cold file cache) versus 4.36 s on the second run; `verify_lean_code` runs three Lean invocations per request, each subject to `timeout_s`.

**Assessment.** Low (operational): timeout is configurable up to 120 s, and warm imports are fast.

**Recommendation.** Track Mathlib's renamed roots in the allowlist, and document a recommended `timeout_s` for Mathlib imports.

### 4.8 `C6T-08` (Low) — Experiment parameter materialisation is capped per parameter, not in aggregate

**Component:** `engines/experiment.py:332`.

**Evidence.** `max_points=max(1, max_iterations)` applies to each parameter independently. `ExperimentInput.parameters` allows 256 keys and `ResourceBudget.max_iterations` allows 100 000, so up to 25.6 M values can still be materialised before execution (in-process mode has no memory cap, `ARCH-10`).

**Assessment.** Low: bounded and opt-in through the declared budget, a large improvement over the unbounded original.

**Recommendation.** Cap the aggregate across parameters (e.g., total points ≤ `max_iterations`).

### 4.9 `C6T-09` (Low) — Nested same-quote f-strings are still mis-scanned by the factorial rewriter

**Component:** `core/sandbox.py:200-231`.

**Evidence.** The scanner does not understand f-string nesting: `f"{f"{x!r}"}"` is parsed as quote-close at the inner quote and the `!r` is treated as outside a literal. Observed: `SandboxViolationError: Invalid predicate syntax` (fails closed, no escape).

**Assessment.** Low (usability): a valid Python 3.12+ predicate is rejected, never mis-evaluated dangerously.

**Recommendation.** Tokenize with `tokenize`/`ast` instead of a hand-rolled quote scanner, or document the limitation.

---

## 5. Carried Findings Re-Confirmed

| ID | Severity | Status in this review | Evidence |
| :--- | :--- | :--- | :--- |
| `C5T-13` | Low | **Partially resolved** | In-body validation errors are sanitized (`{"loc":"timeout_s","msg":"Input should be greater than 0.5",...}`, no input). MCP framework-level argument validation still returns `ToolError: Error executing tool knowledge_search: … input_value='SENTINEL_ECHO_C6', input_type=str …`. Self-echo only; the transport is capped. |
| `C3T-06` | Medium | **Partially resolved** | `create_app` refuses `host='0.0.0.0'` without a token and accepts it with one; the module-level MCP server now carries auth (401 without/wrong token). But `uvicorn mathmind.api.app:app --host 0.0.0.0` still binds a socket the app never inspects: `app` is created with the default loopback settings (`api/app.py:538`), the Host guard then accepts `Host: localhost`, and `main()`'s MCP transport check is bypassed by the `mcp` CLI/embedding. |

---

## 6. Areas Checked and Found Clean

- **Sandbox escape surface (`W1-01`, `C2T-01`).** No change to the attribute/call allowlist; the new `pow` guard only adds a rejection, and the factorial scanner only skips string literals. Benign controls still evaluate.
- **Level-1 exponent guard.** Folding `ast.Pow` into `_extract_constant_number` closes computed-exponent forms such as `x ** (10 ** 9)` that previously returned `None`; no legitimate small exponent is rejected (`pow(10, 10 ** 3)` allowed).
- **Lean audit integrity (`C3T-01`, `C3T-02`, `W1-03`, `W1-04`).** Sentinel-delimited axiom segment, anchored exact-name match, explicit/universes/proofs printing on both statement prints; replayed spoofs still fail while controls verify.
- **Lean containment (`W1-07`, `C2T-04`).** Job Object, output cap, tree kill and admission semaphore unchanged; the new `assign_pid` warnings do not alter behaviour.
- **Knowledge trust boundary (`W1-05`, `W1-06`, `C2T-03`).** Artifact binding still requires a stored passing artifact, standard axioms and `statement_text` equality; `canonical_form` remains non-authoritative.
- **Anti-conflation.** `analogy` now returns `INCONCLUSIVE` where it previously could label `REFUTED`; no path was found that promotes a heuristic to `VERIFIED`.
- **REST/MCP injection surfaces.** All new SQL is parameterised or uses internal column names; the new middleware reads headers only; no `eval`/`pickle`/filesystem path was added.
- **MCP tool surface.** Every tool that takes arguments now calls `_enforce_argument_size`; the four prompts are guidance text only and execute nothing.
- **API/MCP auth.** Bearer comparison remains constant-time; `/api/v1/health` remains the only REST exemption; MCP HTTP/SSE still requires the token when configured.
- **Frontend.** No frontend file changed in Wave 13; the Cycle 5 frontend evidence (typecheck, 15 Vitest tests, build) is unchanged and was not re-run.

---

## 7. Gate Assessment and Recommendations

The project gate requires **zero unresolved Critical or High findings across two consecutive independent cycles** (`docs/ISSUE_LEDGER.md:5`). Cycle 6 records **0 Critical and 0 High** after the Wave 13 changes, so the previously completed two-cycle requirement (Cycle 4 + Cycle 5) is not regressed and no new release blocker exists in `backend/mathmind/`.

Remaining items are Medium/Low only: `C3T-06` (bind enforcement not socket-level), `C5T-13` (framework-level MCP echo), `C6T-01`–`C6T-09`, plus the still-carried `C2T-17`, `C4T-03`, `ARCH-09`, `ARCH-10`, `C3-R-M-*` and release Lows.

Recommended next steps, in order:

1. Re-run the full suite after any further Wave 13 edits (current evidence: `165 passed in 382.58s`, Ruff clean).
2. Add regression pins for `C5T-07`, `C5T-09`–`C5T-11`, `C5T-13`, `C3T-03`–`C3T-06`, `C2T-07`, `C2T-09`, `C2T-10` (`C6T-02`).
3. Decide `C3T-06`: either check the actual bound socket (or document that the Host guard is the accepted mitigation) and close it, or keep it as the remaining Medium.
4. Align the Mathlib documentation with transitive tactic availability and refresh the allowlisted Mathlib roots (`C6T-01`, `C6T-07`).
5. Correct the client-disconnect wording or implement disconnect-driven cancellation (`C6T-04`).

---

## Appendix A — Full Suite and Lint

```
> .venv\Scripts\python.exe -m ruff check backend tests benchmarks demos examples
All checks passed!

> .venv\Scripts\python.exe -m pytest -q
........................................................................ [ 43%]
........................................................................ [ 87%]
.....................                                                    [100%]
165 passed in 382.58s (0:06:22)
```

No test was skipped, no failure occurred. Wave 13 added 13 tests to the Cycle 5 count of 152.

## Appendix B — Cycle 6 Probes and Exact Outputs

Scripts run from the repository root with `PYTHONPATH=backend` (plus the repo root for the benchmark probe), using the project `.venv`:

- `C:\Users\davea\AppData\Local\Temp\opencode\cycle6\probe_sandbox_c6.py` (+ `.log`)
- `...\probe_knowledge_c6.py`
- `...\probe_api_c6.py`
- `...\probe_wiring_c6.py`
- `...\probe_mcp_c6.py`
- `...\probe_lean_c6.py`

**B.1 Sandbox / experiment** (excerpt)

```
BLOCKED  pow(10, 10 ** 9): Exponent magnitude 1000000000.0 exceeds limit (1000)
BLOCKED  pow(10, exp=10 ** 9): Exponent magnitude 1000000000.0 exceeds limit (1000)
BLOCKED  pow(10, 999999999): Exponent magnitude 999999999 exceeds limit (1000)
ALLOWED  pow(2, 10) [control] -> True
RETURNED f-string !r: True
RETURNED f-string nested quote key: True
RETURNED factorial outside string: True
int range 0..10^9, cap 50: n=50 ... truncated=True (0.00s)
```

**B.2 API** (excerpt)

```
GET /health no token -> 401 ; GET /docs no token -> 401 ; GET /openapi.json no token -> 401 ; GET /redoc no token -> 401
GET /api/v1/health no token -> 200
Host 'evil.example' -> 400 INVALID_HOST ; Host 'localhost:8000' -> 200
Origin 'http://evil.example' -> 403 INVALID_ORIGIN ; Origin 'null' -> 403 ; Origin 'http://localhost:5173' -> 200
lean_source 262146 chars -> 422 VALIDATION_ERROR
3 MiB body -> 413 PAYLOAD_TOO_LARGE
unknown dataset -> 404 NOT_FOUND
experiment w/o record -> 404 NOT_FOUND
host='0.0.0.0' token=False -> REFUSED RuntimeError ; token=True -> ACCEPTED
```

**B.3 Knowledge** (excerpt)

```
index uq_knowledge_dedup_version unique=1 cols=['structural_fingerprint','canonical_form','tier','version']
stored.canonical_form='1 = 1' ; promoted.canonical_form='1 = 1'
RAW DUPLICATE INSERT: IntegrityError (UNIQUE constraint failed …)
recovered: created=False id=ki_fa4b0fb9005d4ca4 same=True
on_duplicate=error: DuplicateKnowledgeError ; create_version: version=2 parent=True
two threads: both ki_2b87100139a947c4 ; rows=1
reconciled=2 statuses={'live': 'RUNNING', 'dead': 'FAILED', 'legacy': 'FAILED'}
```

**B.4 Lean** (excerpt)

```
scan 'Mathlib.Data.Nat.Basic': forbidden=[]
scan 'Mathlib.Tactic': forbidden=['unauthorized_import:Mathlib.Tactic']
verify Mathlib.Data.Nat.Basic: verified=True matched=True exit=0 axioms=[] (13.7s)
RH := True, expected RH: verified=False matched=False exit=0
True theorem, expected True: verified=True matched=True exit=0
True theorem, expected 1 = 1: verified=False matched=False exit=0
C3T-01 SPOOF 0 = 1: verified=False matched=False exit=0 axioms=['propext']
C3T-01 CONTROL (0 : Fin 1) = 1: verified=True matched=True exit=0 axioms=['propext']
skipKernelTC + unsafeCast: verified=False exit=1 forbidden=['unsafeCast','set_option','debug.skipKernelTC']
```

**B.5 Jobs** (excerpt)

```
cancel COMPLETED job -> returned=COMPLETED persisted=COMPLETED
submitted 2 (cap 2) ; third submit: JobQueueFullError (2/2)
cancelled-before-start job status=CANCELLED
telemetry down: invoke returned OperatorOutput status=CANDIDATE
```

**B.6 MCP** (excerpt)

```
framework-level bad type (limit):
  ToolError: … input_value='SENTINEL_ECHO_C6', input_type=str …
in-body validation (timeout_s out of bounds):
  ToolError: {"details": {"errors": [{"loc": "timeout_s", "msg": "Input should be greater than 0.5", "type": "greater_than"}]}}
oversized query:
  ToolError: {"error_code": "PAYLOAD_TOO_LARGE", "details": {"limit_bytes": 2097152, "observed_bytes": 2097317}}
GET /mcp no token -> 401 ; wrong token -> 401 ; right token -> 400
```

**B.7 Mathlib timing** (`lake env lean`, workspace toolchain)

```
Mathlib.Data.Nat.Basic : 6.26 s
Mathlib.Data.Real.Basic: 44.00 s (first run, cold) / 4.36 s (second run)
```

## Appendix C — Inspection Evidence for Carried Items

| ID | File:line | Excerpt / observed behaviour |
| :--- | :--- | :--- |
| `C3T-06` | `api/app.py:421,474-480,538` | `_enforce_remote_bind_security(bootstrap_settings.host, …)` uses the *configured* host; `app = create_app()` runs before uvicorn binds; the Host guard accepts `Host: localhost`. |
| `C5T-13` | `mcp/server.py:72-85,236-245` | Sanitisation is applied only to `ValidationError` raised inside a tool body; the mcp framework validates the tool signature before the body. |
| `C6T-02` | `tests/regression/test_wave2_repairs.py` | Wave 13 added tests for `C5T-01`–`06`, `C5T-12`, `C4T-01`, Mathlib and prompts only. |
| `C6T-03` | `knowledge/db.py:115-160` | Duplicate check then `CREATE UNIQUE INDEX`; failures only log. |
| `C6T-05` | `mcp/server.py:1253` | `max_request_body_size` is passed only in `main()`. |

---

*No source file was modified by this review; the only repository artifact is this document.*
