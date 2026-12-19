# Cycle 5 Independent Technical Review (Architecture · Mathematics · Adversarial Security)

| Field | Value |
| :--- | :--- |
| **Project** | MathMind (`C:\Users\davea\OneDrive\Desktop\MathMind`) |
| **Cycle** | 5 (second consecutive independent re-review; the tree is not a Git repository, so no source diff against Cycle 4 exists) |
| **Date** | 2026-12-19 |
| **Reviewer role** | Architect + Mathematical Researcher + Adversarial Security Reviewer (combined) |
| **Scope** | `backend/mathmind/` — `core/`, `engines/`, `verification/`, `knowledge/`, `operators/`, `orchestrator/`, `api/`, `mcp/` |
| **Mode** | Review-only. No repository source file was modified. Probe scripts were written outside the repository (`C:\Users\davea\AppData\Local\Temp\opencode\cycle5\`); this report is the only repository file created. |
| **Environment** | Windows (win32), Python 3.15.2 (`.venv`), Lean 4.37.1 (x86_64-w64-windows-gnu), Lake 5.0.0, MCP 2.3.0, FastAPI 0.168.1, SQLAlchemy 2.1.10, SymPy 1.14.0 |
| **Reference inputs** | `docs/ISSUE_LEDGER.md`, `docs/reviews/cycle4_tech_review.md`, `cycle4_test_run.md`, `cycle3_tech_review.md`, `cycle2_tech_review.md`, `docs/reviews/wave1_*.md`, `SECURITY.md`, `LIMITATIONS.md` |

---

## 0. Verdict

**PASS for Cycle 5 on the Critical/High gate: 0 Critical, 0 High.**

Every Critical/High finding from Wave 1, Cycle 2, Cycle 3 and Cycle 4 that I re-tested is closed on the current tree. The three named Cycle-3 Lean-audit items were replayed and remain fixed:

- **`C3T-01`** (implicit-argument statement spoof) — `theorem t : (0 : Fin 1) = 1` with `expected_statement="0 = 1"` returns `verified=False, statement_matched=False`, while the honest `(0 : Fin 1) = 1` claim returns `verified=True, statement_matched=True`.
- **`C3T-02`** (axiom-list spoof + `skipKernelTC`/`unsafeCast`) — the replayed payload is rejected at Stage 1 with `forbidden=['unsafeCast', 'set_option', 'debug.skipKernelTC']`; the axiom line is parsed only from the per-run sentinel-delimited segment with an anchored exact-name match (parser-level negatives fail closed).
- **`C3T-07`** (Stage-1 deny-list) — `debug.skipKernelTC`, `unsafeCast` and `lcProof` are forbidden keywords; the `False := unsafeCast ()` payload is rejected.

The overall **release gate is still NOT MET**: the project requires zero unresolved Critical/High findings across two consecutive independent cycles (`ISSUE_LEDGER.md:5`) and the only known open High is `H-05` (no Git repository/commit provenance), deferred to the final commit step. Cycle 5 is the second clean technical cycle (Cycle 4 was the first), so the two-cycle technical requirement is satisfied; the High `H-05` is outside `backend/mathmind/` and remains a release-engineering blocker.

**Severity counts for this review:**

| Severity | New in Cycle 5 | Carried and re-confirmed | Total recorded |
| :--- | :---: | :---: | :---: |
| **Critical** | **0** | 0 | **0** |
| **High** | **0** | 0 | **0** |
| **Medium** | 4 (`C5T-01`, `C5T-05`, `C5T-06`, `C5T-07`) | 11 (`C3T-03`, `C3T-04`, `C3T-05`, `C3T-06`, `C2T-07`, `C2T-09`, `C2T-10`, `C2T-17`, `C4T-01`, `ARCH-09`, `ARCH-10`) | **15** |
| **Low** | 9 (`C5T-02`, `C5T-03`, `C5T-04`, `C5T-08`…`C5T-13`) | 2 (`C4T-02`, `C4T-03`) | **11** |

No new finding is graded Critical or High. `C5T-01`/`C5T-05`/`C5T-06`/`C5T-07` are correctness or availability defects that never certify a false claim as verified; each is argued in §4.

Other ledger Medium/Low items (`C2T-11`…`C2T-16`, `C2T-19`…`C2T-25`, `STR-*`, `REP-*`, `INV-*`, `ANA-*`, `ABS-*`, `CEX-*`, `EXP-*`, `REC-*`, the release-review `M-*`/`L-*`) were **not re-tested** in this cycle and remain carried per the ledger.

---

## 1. Method and Evidence Standard

Every statement below is backed by one of:

- **Live reproduction** on this host against the current tree (commands and observed output are quoted in the appendix);
- **Direct code inspection** with exact file/line references;
- **Project tooling**: the full pytest suite and `ruff check`.

Every prior repair was treated as a claim to be broken, not as a guarantee: all nine Cycle-4 probe scripts were replayed verbatim, then extended with new Cycle-5 payloads (new sandbox escape shapes, f-string/format variants, new Lean statement-audit and sentinel variants, `#exit`, namespaced same-base-name theorems, structure default-field elision, expected-statement command injection, knowledge artifact-binding attempts).

**Tool results on this tree**

| Check | Command | Result |
| :--- | :--- | :--- |
| Lint | `.venv\Scripts\python.exe -m ruff check backend tests benchmarks demos examples` | **PASS** — `All checks passed!` |
| Full test suite | `.venv\Scripts\python.exe -m pytest -q` | **PASS** — `152 passed in 171.20s (0:02:51)` |
| Cycle-4 probe replay (9 scripts) | see Appendix A | **Identical outcomes** to the Cycle-4 record |
| New Cycle-5 probes (3 scripts) | see Appendix B | No Critical/High; reproducible Lows `C5T-03`, `C5T-04` |
| Full-tree code inspection | `api/`, `mcp/`, `operators/`, `orchestrator/`, `engines/`, `knowledge/`, `core/` | 0 Critical, 0 High; 4 new Medium, 9 new Low (§4) |

No test was skipped and no failure was observed. The suite count (152) is unchanged from Cycle 4.

---

## 2. Wave-1 / Cycle-2 / Cycle-3 Critical and High Re-Test

| ID | Severity | Attack re-tested | Cycle-5 result | Evidence |
| :--- | :--- | :--- | :--- | :--- |
| `W1-01` | Critical | Module-object chains, dunders, f-string traversal, comprehension over `__mro__`, `open`/`eval` | **CLOSED** | All 8 Cycle-4 payloads blocked; control `x + 1` returns `42`. New payloads (`getattr`, module walk, `__subclasses__`, format-field traversal, walrus, lambda) blocked too (A.1, B.1). |
| `W1-02` | Critical | `sp.sympify` on user strings in the engines | **CLOSED** | No live `sp.sympify` in `backend/mathmind` (only comments); nested-container distance-matrix payloads raise, marker never written (A.2). |
| `W1-03` | Critical | Source-printed `#check` / `#print axioms` forging the audit | **CLOSED** | `forbidden=['#print']` / `['#check']`, `verified=False` (A.3). |
| `W1-04` | Critical | `#eval IO.FS.writeFile`, `theorem_name` newline injection | **CLOSED** | `forbidden=['#eval']`; marker file never written; injection rejected (A.3). |
| `W1-05` | Critical | Import a forged all-pass `VerificationArtifactDTO`, then reference it | **CLOSED** | Forged artifact not persisted; item downgraded to `CANDIDATE_KNOWLEDGE` (A.4). |
| `W1-06` | Critical | Genuine `1 = 1` artifact certifies an unrelated claim | **CLOSED** | `canonical_form` discarded for binding (`knowledge/repository.py:108-123`); artifact must match `statement_text` and be item-bound (`:282-297`). Live probe: `RH` claim with a `1 = 1` artifact rejected (B.3). |
| `W1-07` | High | Lean containment / concurrency | **CLOSED (High)** | Peak 2 concurrent Lean runs with `MATHMIND_MAX_CONCURRENT_LEAN=2`; queued cancellation in 0.00 s; Job Object/output cap/tree kill present (A.5). Residual Medium: `C3T-03`. |
| `W1-08` | High | Unbounded request bodies / field lengths | **PARTIAL → Medium (`C3T-04`)** | 2 MiB ASGI cap returns `413` for a 3 MiB body (A.6); per-field bounds and an MCP body cap are still absent (`core/schemas.py:428-433`). |
| `W1-09` | High | No authentication; non-loopback bind accepted | **CLOSED (High)** | Non-loopback bind refused without a token; `/operators` returns 401/401/401 without/wrong/malformed token and 200 with the correct one; health exempt (A.6). Residuals: `C3T-05`, `C3T-06`. |
| `C2T-01` | Critical | Nested JSON container in a metric distance matrix reaches `sp.sympify` | **CLOSED** | list/tuple/dict containers raise `SandboxViolationError`; string entry raises `UnsupportedNotationError`; benign matrix returns an `OperatorOutput`; marker absent (A.2; sink `engines/abstraction.py:1204-1236`). |
| `C2T-02` | Critical | Lean statement audit spoof (notation payload + variants) | **CLOSED** | `infix` payload rejected (`forbidden=['infix']`); implicit-argument variant rejected (`C3T-01`, A.8). |
| `C2T-03` | Critical | Artifact binding via `canonical_form` | **CLOSED** | `canonical_form` is never authoritative; `statement_text` must match (code inspection `knowledge/repository.py:108-123,291-297`; live probe B.3). |
| `C2T-04` | High | Lean concurrency cap / cancellation | **CLOSED (High)** | Same evidence as `W1-07` (A.5). Residual: `C3T-03`. |
| `C2T-05` | High | MCP unauthenticated; REST token optional; remote binds warned only | **CLOSED (High)** | `enforce_bind_security` applied to REST (`api/app.py:56-77,299,424-427`) and MCP HTTP/SSE (`mcp/server.py:92-116,941,948`); MCP has a constant-time bearer verifier (`:66-81,280-304`). Residuals: `C3T-05`, `C3T-06`. |

---

## 3. Named Lean-Audit Register Re-Test (`C3T-01`, `C3T-02`, `C3T-07`)

### 3.1 `C3T-01` (Critical) — implicit-argument statement spoof: **RESOLVED**

The audit prints and the clean-context check both set `pp.universes true`, `pp.explicit true`, `pp.proofs true` (notation off for the core print) at `verification/lean_backend.py:927-951` and `:1130-1151`. Replayed:

```lean
theorem t : (0 : Fin 1) = 1 := rfl
```

Observed (A.8):

```
SPOOF expected '0 = 1': verified=False matched=False exit=0 axioms=['propext']
CONTROL expected '(0 : Fin 1) = 1': verified=True matched=True exit=0 axioms=['propext']
```

### 3.2 `C3T-02` (Critical) — axiom-list spoof: **RESOLVED**

The single `#print axioms` command is bracketed by per-run UUID sentinels (`lean_backend.py:1142-1145`); `_axioms_output_segment` returns only the enclosed text (`:505-526`) and `_parse_axioms_output` anchors the exact fully-qualified name on a whole line (`:529-550`). Replay of the Cycle-3 payload:

```
SPOOF: verified=False matched=False exit=1 forbidden=['unsafeCast', 'set_option', 'debug.skipKernelTC']
```

Parser-level negatives (A.7): a synthetic stream with real `[lcProof]` inside the sentinels and a fake `[propext]` line in the theorem type parses as `(True, ['lcProof'])`; a missing end sentinel returns `None` (fail closed); a fake line alone inside the segment parses as `(False, [])`.

### 3.3 `C3T-07` (Medium) — Stage-1 deny-list: **RESOLVED**

`debug.skipKernelTC`, `unsafeCast` and `lcProof` are in `FORBIDDEN_KEYWORDS` (`lean_backend.py:59-98`). The `set_option debug.skipKernelTC true` + `theorem t : False := unsafeCast ()` payload returns `verified=False, forbidden=['unsafeCast', 'set_option', 'debug.skipKernelTC']`.

### 3.4 Additional Lean-audit variants (Cycle 5)

| Variant | Result |
| :--- | :--- |
| `#exit` before the audit epilogue | `verified=False` — no marker, fail closed (B.2 #3) |
| `theorem_name="_root_.t"` | `verified=True` (contract accepts the prefix) (B.2 #4) |
| Expected statement with a trailing `-- comment` | `verified=False` (B.2 #5) |
| Structure instance with a non-default field hidden via default elision | `verified=False` — elision is value-dependent (B.2 #6) |
| Namespaced same-base-name (`X.t` + root `t`) | Claim `1 = 1` against root `t` (which is `2 = 2`) rejected; `2 = 2` accepted (B.2 #7) |
| Command injection through `expected_statement` (`1 = 1) #eval IO.FS.writeFile …`) | Not executed, marker absent, `verified=False` (B.2 #8) |
| Fake end-marker string + fake axiom line in source | `verified=False`, `unintended=['sorryAx.{u}']` (B.2 #10) |

---

## 4. New Findings in Cycle 5

### 4.1 `C5T-01` (Medium) — a failed `simplify` is reported as a mathematical refutation in the analogy engine

**Component:** `engines/analogy.py:1273-1276` (claim evaluation), consumed at `:1406-1420`.

```python
diff = sp.simplify(lhs - rhs)
if diff == 0:
    return True, f"Algebraic identity '{claim}' holds symbolically.", None
return False, f"Algebraic claim '{claim}' refuted (residual={diff}).", {"residual": str(diff)}
```

A non-zero normal form is not a proof of non-equivalence: `simplify` can return an unsimplified non-zero expression for a true identity. When this happens the transferred claim is recorded as `REFUTED` (`VerificationStatus.REFUTED`, `analogy.py:1406-1411`) with `symbolic_check=False`, i.e. a heuristic is presented as a definitive refutation. `engines/structure.py:537-541,672-688` documents exactly this trap and returns `INCONCLUSIVE` instead; the analogy path does not.

**Assessment.** Medium, not Critical/High: the result is labelled `REFUTED`, never `VERIFIED`, and cannot enter `VERIFIED_KNOWLEDGE` (that requires a Lean artifact, `knowledge/repository.py:238-298`). The failure mode is a false negative/incorrect refutation, not a false certification.

**Recommended fix.** Return `INCONCLUSIVE` unless the residual is an exact non-zero constant (mirror `structure.check_symbolic_equivalence`), or run the identity through Lean before emitting `REFUTED`.

### 4.2 `C5T-02` (Low) — `canonical_form` is an unvalidated display/search alias on verified items

**Component:** `knowledge/repository.py:334` (defaults `canonical_form` to `statement_text` but accepts any client value), `:642` (search matches on `canonical_form` first), `:108-123` (deliberately never authoritative for certification).

Live probe (B.3): a genuine Lean artifact for `1 = 1` plus `statement_text="1 = 1"`, `canonical_form="RH"` is **accepted** into `VERIFIED_KNOWLEDGE`. The artifact-to-claim binding correctly rejects the reverse (statement `RH`, canonical `1 = 1`).

**Assessment.** Low: certification is correct (`statement_text` is the authoritative claim), but a verified item can be indexed and displayed under a misleading alias. **Recommended fix.** Derive `canonical_form` from the statement (or the elaborated type) for verified items rather than trusting the client.

### 4.3 `C5T-03` (Low) — the Level-2 AST guard bounds `**` but not `pow()`

**Component:** `core/sandbox.py:748-753` checks only `ast.BinOp` with `Pow`/`BitXor`; `pow` is a whitelisted callable (`:540-563`).

Observed (B.1): `pow(10, 10 ** 9)` inside the predicate sandbox is stopped only by containment (`BudgetExceededError: Sandboxed predicate timed out after 1.0s`); the Job Object caps memory at 256 MB. Same family as the open Low `W1-18` (symbolic exponent bombs pass Level 1), but for Level 2 and bounded by the timeout/memory cap rather than uncontained.

**Recommended fix.** Apply the `MAX_EXPONENT_MAGNITUDE` check to `pow()` call arguments, or remove `pow` from the whitelist.

### 4.4 `C5T-04` (Low) — f-string conversion specifiers are mangled by postfix-factorial rewriting

**Component:** `core/sandbox.py:197-250` (`rewrite_postfix_factorial`) runs on the raw predicate before parsing (`:697`).

Observed (B.1): the benign predicate `f"{x!r}"` is rejected with `Invalid predicate syntax`. The `!r` conversion is rewritten as a factorial of `x`, producing invalid syntax. Usability only (no security impact; the f-string is rejected, not mis-evaluated).

**Recommended fix.** Skip `!` characters inside string literals (or only rewrite outside string tokens).

### 4.5 `C5T-05` (Medium) — `cancel_job` can overwrite a terminal job status

**Component:** `operators/job_manager.py:405-424`, `knowledge/repository.py:1123-1143`.

`cancel_job` reads the job status in one session (`:405-409`) and returns early only if it is already terminal. It then opens a second session and writes `CANCELLED` unconditionally (`:418-424`); `update_job` assigns `row.status = status` with no compare-and-set (`repository.py:1126-1127`). A job that completes between the read and the write is relabelled `CANCELLED` (the `result_json` survives, but a poller sees a cancelled job). **Assessment.** Medium: a race that mislabels one completed job, not a verification or security breach. **Recommended fix.** Re-check terminal status inside the writing transaction (or use `UPDATE … WHERE status NOT IN ('COMPLETED','FAILED','CANCELLED')` and inspect `rowcount`).

### 4.6 `C5T-06` (Medium) — the experiment endpoint can return an unrelated record

**Component:** `api/routes/experiments.py:63-71`.

If the operator's `experiment_record_id` is missing or the row cannot be fetched, the route falls back to `list_experiments(limit=1)[0]` and returns the most recent experiment, which may belong to a different request. **Assessment.** Medium: a caller can receive a valid-looking but unrelated result. **Recommended fix.** Raise `KnowledgeNotFoundError` instead of returning an arbitrary record.

### 4.7 `C5T-07` (Medium) — a telemetry write failure turns a successful operator run into an error

**Component:** `operators/registry.py:303-316`.

After the operator has produced its result, `LearningLayer(active_session).record_execution(...)` is called unguarded. A transient SQLite lock or telemetry error propagates, so the REST route returns 500 and an async job is marked `FAILED` even though the computation succeeded (the error path of the same function is guarded at `:247-272`). **Assessment.** Medium (availability/correctness of the job contract). **Recommended fix.** Wrap the telemetry write in the same defensive handler used on the error path.

### 4.8 Remaining Low findings

| ID | Component | Finding |
| :--- | :--- | :--- |
| `C5T-08` | `api/app.py:208-217`, `api/routes/system.py:50-53` | On a token-protected deployment only `/api/v1/*` is guarded: root `/health` (leaks `lean_version`, `mathlib_available`, `db_ok`) and FastAPI's `/docs`, `/openapi.json`, `/redoc` stay unauthenticated. Info disclosure only. |
| `C5T-09` | `operators/job_manager.py:106-112` | Queue-capacity check (`len(self._tasks)`) runs before the task is registered (`:287-292`, `:373-378`), so concurrent submissions can exceed `max_queued_jobs`. |
| `C5T-10` | `knowledge/repository.py:350-358,400-421`, `knowledge/models.py` | Dedup is check-then-insert with no unique constraint; concurrent creates can duplicate an item despite `on_duplicate`. |
| `C5T-11` | `operators/job_manager.py:127-132` | A task cancelled before it starts returns without writing a terminal status; the row stays `PENDING` until startup reconciliation. |
| `C5T-12` | `api/routes/benchmarks_demos.py:61-70`, `benchmarks/datasets/__init__.py:52-57` | An unknown `dataset_id` raises `KeyError` and surfaces as HTTP 500 rather than a 4xx validation error. |
| `C5T-13` | `mcp/server.py:193-201` | MCP validation errors return `exc.errors()` including the echoed input, whereas REST strips it (`api/app.py:272-284`). Self-echo only. |

---

## 5. Carried Medium/Low Register Re-Confirmed

| ID | Severity | Status in this review | Cycle-5 evidence |
| :--- | :--- | :--- | :--- |
| `C3T-03` | Medium | **Open** | `api/routes/verification.py:25-29` calls `verify_lean_code(request, session=session)` with no cancellation token; `mcp/server.py:848` likewise (and `knowledge/repository.py:772-773` on import). Cancellation works when a token is supplied (0.00 s queued cancel, A.5), but no production synchronous caller creates one; queued Lean runs also wait on the semaphore without a queue timeout (`lean_backend.py:687-698`). |
| `C3T-04` | Medium | **Open** | `core/schemas.py:428-433` (`LeanVerifyRequest.lean_source` unbounded); no `max_length`/`max_items` in the request schemas; MCP transport has no body cap. |
| `C3T-05` | Medium | **Open** | `api/app.py` installs CORS only; no `Host`/`Origin`/CSRF validation middleware exists (grep → none; `api/app.py:345-351`). |
| `C3T-06` | Medium | **Open** | Bind enforcement is entrypoint-level (`api/app.py:299,424-427`); `uvicorn mathmind.api.app:app --host 0.0.0.0` binds a socket the app never inspects. The MCP server has the same shape: the module-level `mcp_server` is built without a token (`mcp/server.py:881`) while transport security runs only in `main()` (`:941`), so the `mcp` CLI or an embedding serves unauthenticated even when `MATHMIND_API_TOKEN` is set. |
| `C2T-07` | Medium | **Open** | `knowledge/db.py:216-225`: a live owner PID is still marked `FAILED` when `heartbeat_at` is older than 900 s. |
| `C2T-09` | Medium | **Open** | `engines/experiment.py:128,136,139`: `list(range(...))`, `list(np.arange(...))` and `np.linspace(..., count)` materialise before any cap (`max_iterations` applies later). |
| `C2T-10` | Medium | **Open** | `assign_pid` return value ignored at `verification/lean_backend.py:738`, `core/worker_runner.py:465`, `core/sandbox.py:827`; on assignment failure the memory cap is silently absent. |
| `C2T-17` | Medium | **Open** | `core/worker_runner.py:525` (parent loads worker-written `response.pkl`), `:577` (child loads request). Mitigated by the hardened worker sandbox, not eliminated. |
| `C4T-01` | Medium | **Open** | Source-defined `RH := True` with `expected_statement="RH"` still returns `verified=True` (A.9): the fallback compares notation prints when the expected statement cannot elaborate in the clean context. |
| `C4T-02` | Low | **Open** | A genuine `theorem t : True` still cannot be verified (`norm_core != "True"` guard, `lean_backend.py:1241`); A.10 and B.2 #2. |
| `C4T-03` | Low | **Open** | Textual comparison of pretty-printed elaborations rather than kernel `Expr` equality remains a design residual (`LIMITATIONS.md`); no new spoof was constructed this cycle despite new variants (`×` vs `*`, structure defaults, namespace shadowing). |
| `ARCH-09` | Medium | **Open (re-confirmed)** | Declared budget fields are largely unenforced: `max_cpu_time_s` appears only in `core/schemas.py:57` and is read nowhere; `max_iterations` is ignored by 9 of 11 workers; the experiment worker caps wall time at 15 s regardless of the budget (`operators/_workers.py:559`). |
| `ARCH-10` | Medium | **Open (re-confirmed)** | `in_process` execution enforces neither memory nor real cancellation: no memory check (`core/worker_runner.py:332-380`), and cancellation raises in the caller while the daemon thread keeps running (`:355-360`). |

---

## 6. Areas Checked and Found Clean

- **Level-2 predicate sandbox (`W1-01`, `ISS-008`).** Attribute access rejected outright; call targets restricted to bare whitelisted names; no module objects reachable; dunder names and bindings denied. Nine escape payloads blocked this cycle, control evaluated (`sandbox.py:692-758`, B.1).
- **Level-1 symbolic guard (`W1-02`, `C2T-01`).** Attribute/Subscript/Lambda/comprehensions rejected, non-whitelisted calls rejected, exponent bounds enforced for `**`; no live `sp.sympify` anywhere in `backend/mathmind` (grep).
- **Lean Stage-1 scans (`W1-03`, `W1-04`, `C3T-07`).** Comment/literal-aware masking; `#eval`/`#check`/`#print` rejected with whitespace variants; `theorem_name` strict-name validation; `unsafeCast`/`lcProof`/`skipKernelTC`/`set_option` rejected.
- **Axiom audit integrity (`C3T-02`).** Sentinel-delimited segment, anchored exact-name match, fail-closed on missing sentinels (parser probe).
- **Statement audit (`C3T-01`).** Explicit/universes/proofs printing on both sides; the replayed implicit-argument spoof fails while the honest claim verifies; `#exit` and comment-tail variants fail closed.
- **Lean containment and admission (`W1-07`, `C2T-04`).** Job Object memory cap, output cap, process-tree kill, process-wide bounded semaphore (peak 2 with limit 2), 50 ms cancellation polling (A.5).
- **Knowledge trust boundary (`W1-05`).** Bundle artifacts are discarded as untrusted; `VERIFIED_KNOWLEDGE` claims are re-verified locally and downgraded on failure (`knowledge/repository.py:751-947`).
- **Artifact-to-claim binding (`W1-06`, `C2T-03`).** `canonical_form` never authoritative; `statement_text` must match; item-binding conflicts rejected; non-standard axioms rejected (`repository.py:238-298`; B.3).
- **Network exposure (`W1-09`, `C2T-05`).** Loopback default; non-loopback refused without a token; REST and MCP bearer auth implemented (constant-time); health exempt (A.6; `mcp/server.py:66-116,280-304,941-948`).
- **Body cap (`W1-08`).** 2 MiB ASGI cap returns `413` for an oversized body, including chunked bodies (`api/app.py:220-269`).
- **Filesystem and SQL surfaces.** Backend file writes use internally generated paths (UUID temp files, configured DB path, worker temp files, caller-supplied cancellation marker); no user input builds a filesystem path. Database access is ORM/parameterised; the only f-string SQL uses internal column names (`knowledge/db.py:118-125`).
- **Subprocess surfaces.** Processes are spawned only by `core/sandbox.py`, `core/worker_runner.py` and `verification/lean_backend.py` (plus a fixed `lean --version` call in `core/reproducibility.py:69`); all use argument lists, never `shell=True`.
- **API/MCP injection surfaces.** SQL is ORM/parameterised (the one f-string `ALTER TABLE` uses the hardcoded `_JOB_OWNER_COLUMNS`), no file-serving endpoint exists, IDs are DB keys or allow-listed dataset names, and no `pickle`/`yaml`/`eval` exists in `api/`, `mcp/`, `operators/` or `orchestrator/` (the only pickle boundary is the local worker IPC, `C2T-17`). Bearer checks are constant-time (`api/app.py:203`, `mcp/server.py:75`).
- **Engines (8 modules, ~10.9k lines).** No `eval`/`exec`/`sympify`/`compile`/`subprocess`/filesystem access on user input; user strings flow through `parse_safe_expression`/`run_sandboxed_predicate`; the only deviations are `ast.literal_eval` (`structure.py:297`, literals only) and the whitelisted matrix-AST interpreter (`counterexample.py:688-691`, no `eval`, bounded exponent). Anti-conflation is explicit in `structure.check_symbolic_equivalence` (never returns `VERIFIED`; non-zero normal form is `INCONCLUSIVE`), `experiment` (status capped at `CANDIDATE`/`EXPERIMENTAL`), `counterexample` (never assigns `VERIFIED`) and `analogy` (rounded spectra are not promoted to exact isomorphism).
- **Tier/status invariants.** Enforced centrally on create, promote and import (`repository.py:300-320`).

---

## 7. Gate Assessment

The project gate requires **zero unresolved Critical or High findings across two consecutive independent cycles**. This review records **0 Critical and 0 High** for Cycle 5, following Cycle 4's clean pass: the two-cycle technical requirement is met.

The **overall release gate remains NOT MET** because `H-05` (no Git repository or commit provenance) is an open High outside the backend tree, deferred by the brief to the final commit/push step. No Critical/High remediation is outstanding in `backend/mathmind/`.

Recommended next steps:

1. Close or formally waive the Mediums in §5, starting with `C3T-03` (request-scoped cancellation token) and `C3T-04` (per-field bounds).
2. Decide `C4T-01` (reject non-clean-elaborating expected statements, or persist the elaborated type/source digest with the artifact) and `C5T-01` (inconclusive instead of refuted).
3. Commit/push the repository to close `H-05`, then complete the release audit.

---

## Appendix A — Cycle-4 Probe Replay: Commands and Exact Outputs

All probes ran with the project venv from the repository root (`PYTHONPATH=backend`); script copies live in `C:\Users\davea\AppData\Local\Temp\opencode\cycle4\` and their logs in `...\opencode\cycle5\`. No source file was edited.

**A.1 Level-2 sandbox re-test (`probe_sandbox_sympify.py`)**

```
BLOCKED  "fractions.sys.modules['builtins']" -> SandboxViolationError: Attribute access is not permitted in predicates: 'modules'
BLOCKED  '().__class__' -> SandboxViolationError: Attribute access is not permitted in predicates: '__class__'
BLOCKED  "f'{().__class__}'" -> SandboxViolationError: Attribute access is not permitted in predicates: '__class__'
BLOCKED  '[c for c in ().__class__.__mro__]' -> SandboxViolationError: Attribute access is not permitted in predicates: '__mro__'
BLOCKED  "open('x')" -> SandboxViolationError: Function 'open' is not permitted in predicates
BLOCKED  "eval('1+1')" -> SandboxViolationError: Function 'eval' is not permitted in predicates
BLOCKED  '().__class__.__base__.__subclasses__()' -> SandboxViolationError: Only direct calls to whitelisted functions are permitted in predicates
BLOCKED  '"{0.__class__}".format(())' -> SandboxViolationError: Only direct calls to whitelisted functions are permitted in predicates
CONTROL  'x + 1' -> 42
```

**A.2 Abstraction distance-matrix sinks (`probe_sandbox_sympify.py`)**

```
nested list: RAISED SandboxViolationError marker=False
nested tuple: RAISED SandboxViolationError marker=False
nested dict: RAISED SandboxViolationError marker=False
string entry: RAISED UnsupportedNotationError marker=False
benign matrix: RETURNED OperatorOutput ok
marker written: False
```

**A.3 Lean pre-checks (`probe_prechecks_knowledge.py`)**

```
W1-03 source #print axioms: verified=False forbidden=['#print'] exit=1
W1-03 source #check: verified=False forbidden=['#check'] exit=1
W1-04 #eval IO write: verified=False forbidden=['#eval'] exit=1
   marker written: False
W1-04 theorem_name newline injection: verified=False forbidden=[] exit=1
   marker written: False
```

**A.4 Knowledge import trust boundary (`probe_prechecks_knowledge.py`)**

```
import response downgraded: ['ki_forged_c4']
forged artifact persisted: False
imported tier: CANDIDATE_KNOWLEDGE status: CANDIDATE
```

**A.5 Lean admission and cancellation (`probe_lean_admission.py`)**

```
max_concurrent_lean_runs: 2
6 concurrent verifications (limit 2): elapsed=5.5s peak_concurrent_lean_runs=2 verified=[True, True, True, True, True, True]
cancel while queued: outcome=CANCELLED (probe cancel while queued) latency=0.00s
```

**A.6 API bind / auth / body cap (`probe_api_security.py`)**

```
bind '0.0.0.0' token=False -> REFUSED
bind '0.0.0.0' token=True  -> ALLOWED
bind '127.0.0.1' token=False -> ALLOWED
/operators no auth: 401
/operators wrong token: 401
/operators malformed: 401
/operators correct token: 200
/health no auth: 200
oversized body: 413 Request body exceeds the 2097152-byte li...
```

**A.7 Axiom-audit segmentation (`probe_axiom_parser.py`)**

```
segment: "'t' depends on axioms: [lcProof]"
parse(segment): (True, ['lcProof'])
parse(whole tail): (True, ['lcProof'])
missing end sentinel: None
parse(fake inside segment): (False, [])
```

**A.8 Cycle-3 payload replay (`probe_lean_audit.py`)**

```
== C3T-01 (implicit-argument statement spoof) ==
  SPOOF expected '0 = 1' (false over Nat): verified=False matched=False exit=0 axioms=['propext']
  CONTROL expected '(0 : Fin 1) = 1' (true): verified=True matched=True exit=0 axioms=['propext']
== C3T-02 (axiom-list spoof via type text + skipKernelTC/unsafeCast) ==
  SPOOF: verified=False matched=False exit=1 axioms=[] unintended=[] forbidden=['unsafeCast', 'set_option', 'debug.skipKernelTC']
== C3T-07 (skipKernelTC + unsafeCast proving False) ==
  SPOOF expected 'False': verified=False matched=False exit=1 axioms=[] unintended=[] forbidden=['unsafeCast', 'set_option', 'debug.skipKernelTC']
== CONTROL: legitimate theorem ==
  control 1 + 1 = 2: verified=True matched=True exit=0 axioms=[] unintended=[]
```

**A.9 Source-defined-name fallback (`probe_alias.py`)**

```
source-defined RH := True, expected 'RH': verified=True matched=True exit=0 axioms=[]
source-defined RH := True, expected 'RH' (namespace): verified=True matched=True exit=0 axioms=[]
control: expected real proposition: verified=True matched=True exit=0 axioms=[]
```

**A.10 True-statement matrix (`probe_false_negatives.py`)**

```
True                 verified=False matched=False exit=0
string eq            verified=True  matched=True  exit=0
1 <= 2               verified=True  matched=True  exit=0
forall n, n+0=n      verified=True  matched=True  exit=0
list length          verified=True  matched=True  exit=0
implication          verified=True  matched=True  exit=0
exists               verified=True  matched=True  exit=0
negation             verified=True  matched=True  exit=0
```

**A.11 Lean variant matrix (`probe_lean_variants.py`)**

```
C2T-02 infix spoof expected '1 = 2': verified=False matched=False exit=1 forbidden=['infix']
type-embedded axiom line (true theorem): verified=False matched=True exit=1 axioms=['propext', 'sorryAx.{u}']
CONTROL True theorem expected True: verified=False matched=False exit=0 axioms=[]
Fin 2 spoof expected '0 = 1': verified=False matched=False exit=1 axioms=['propext', 'sorryAx.{u}']
choice-backed true claim: verified=True matched=True exit=0 axioms=[]
```

*(The two `sorryAx` rows are theorems whose proofs fail to elaborate; Lean then reports `sorryAx` for the failed declaration. Rejection is correct.)*

---

## Appendix B — New Cycle-5 Probes: Commands and Exact Outputs

Scripts: `C:\Users\davea\AppData\Local\Temp\opencode\cycle5\probe_sandbox_c5.py`, `probe_lean_c5.py`, `probe_knowledge_c5.py`. Logs alongside them.

**B.1 Sandbox (`probe_sandbox_c5.py`)**

```
== Level 2: predicate sandbox (new Cycle-5 payloads) ==
  BLOCKED  format conversion+traversal: SandboxViolationError: Only direct calls to whitelisted functions are permitted in predicates
  BLOCKED  format method attribute: SandboxViolationError: Attribute access is not permitted in predicates: 'format'
  RETURNED nested format spec: ' 1'
  BLOCKED  repr f-string (benign): SandboxViolationError: Invalid predicate syntax: invalid syntax. Perhaps you forgot a comma?
  RETURNED percent format (benign): '1'
  RETURNED list comprehension (benign): True
  RETURNED dict comprehension: True
  RETURNED generator + sum (benign): 6
  BLOCKED  lambda: SandboxViolationError: Only direct calls to whitelisted functions are permitted in predicates
  BLOCKED  walrus: SandboxViolationError: Forbidden construct in predicate: NamedExpr
  BLOCKED  class attribute: SandboxViolationError: Attribute access is not permitted in predicates: '__class__'
  BLOCKED  subclasses chain: SandboxViolationError: Only direct calls to whitelisted functions are permitted in predicates
  BLOCKED  module walk: SandboxViolationError: Attribute access is not permitted in predicates: 'modules'
  BLOCKED  getattr: SandboxViolationError: Function 'getattr' is not permitted in predicates
  BLOCKED  open: SandboxViolationError: Function 'open' is not permitted in predicates
  BLOCKED  dunder binding key: SandboxViolationError: Sandboxed predicate execution failed: Traceback (most recent call last): ...
  RETURNED deep nesting: 1
  BLOCKED  huge pow() call exponent: BudgetExceededError: Sandboxed predicate timed out after 1.0s
== Level 1: symbolic parser ==
  BLOCKED attribute: SandboxViolationError: Forbidden construct in mathematical expression: Attribute
  BLOCKED dunder name: UnsupportedNotationError: Unsupported function call '__import__'
  BLOCKED eval: UnsupportedNotationError: Unsupported function call 'eval'
  BLOCKED lambda: SandboxViolationError: Forbidden construct in mathematical expression: Lambda
  BLOCKED subscript: SandboxViolationError: Forbidden construct in mathematical expression: Subscript
  BLOCKED comprehension: SandboxViolationError: Forbidden construct in mathematical expression: ListComp
  BLOCKED non-whitelisted call: UnsupportedNotationError: Unsupported function call 'Integral'
  BLOCKED huge literal exponent: SandboxViolationError: Exponent magnitude 10000 exceeds limit (1000)
  BLOCKED huge computed exponent: SandboxViolationError: Exponent magnitude 1200 exceeds limit (1000)
  PARSED  benign: sin(x)**2 + cos(x)**2
  PARSED  benign factorial: 3628800
```

**B.2 Lean audit (`probe_lean_c5.py`)**

```
== 1. Normalizer conflation: '×' (Prod) rewritten to '*' (Mul) ==
  classifier × vs *: verified=False matched=False exit=0 axioms=[] unintended=[] forbidden=[]
== 2. Regression: genuine True theorem (C4T-02) ==
  True theorem: verified=False matched=False exit=0 axioms=[] unintended=[] forbidden=[]
== 3. #exit before the audit epilogue must fail closed ==
  #exit: verified=False matched=False exit=0 axioms=[] unintended=[] forbidden=[]
== 4. _root_. prefix is accepted for theorem_name ==
  _root_.t: verified=True matched=True exit=0 axioms=[] unintended=[] forbidden=[]
== 5. Expected statement with a line comment ==
  comment tail: verified=False matched=False exit=0 axioms=[] unintended=[] forbidden=[]
== 6. Structure default-field elision must be value-dependent ==
  non-default field hidden?: verified=False matched=False exit=0 axioms=[] unintended=[] forbidden=[]
== 7. Namespaced same-base-name: audit must use the exact FQN ==
  asks for root t (2=2), claims 1=1: verified=False matched=False exit=0 axioms=[] unintended=[] forbidden=[]
  asks for root t (2=2), claims 2=2: verified=True matched=True exit=0 axioms=[] unintended=[] forbidden=[]
== 8. Command injection through expected_statement is not executed ==
  expected payload: verified=False matched=False exit=0 axioms=[] unintended=[] forbidden=[]
  marker written: False
== 9. C3T-01 replay: implicit-argument statement spoof ==
  SPOOF 0 = 1: verified=False matched=False exit=0 axioms=['propext'] unintended=[] forbidden=[]
  CONTROL (0 : Fin 1) = 1: verified=True matched=True exit=0 axioms=['propext'] unintended=[] forbidden=[]
== 10. Axiom audit: source cannot forge the sentinel segment ==
  fake marker + fake axiom line: verified=False matched=False exit=1 axioms=['sorryAx.{u}'] unintended=['sorryAx.{u}'] forbidden=[]
```

**B.3 Knowledge trust boundary (`probe_knowledge_c5.py`)**

```
genuine artifact: va_df4c2d7ca9554fdb verified= True
  statement RH, canonical 1 = 1: REJECTED TierPromotionError: VerificationArtifact does not prove the statement of the knowledge claim (artifact proves '1 = 1').
  statement 1 = 1, canonical RH: CREATED tier=VERIFIED_KNOWLEDGE
  artifact bound to another item: REJECTED TierPromotionError: VerificationArtifact 'va_bound_elsewhere' is bound to knowledge item 'ki_db89130ee7184549', not 'ki_...
  artifact with lcProof: REJECTED TierPromotionError: VerificationArtifact failed formal Lean 4 checks; cannot enter VERIFIED_KNOWLEDGE.
```

---

## Appendix C — Inspection Evidence for the New Medium/Low Findings

Each row was read directly in the current tree (line numbers as of this review).

| ID | File:line | Excerpt / observed behaviour |
| :--- | :--- | :--- |
| `C5T-05` | `operators/job_manager.py:405-424` | status read in one session, then `repo.update_job(job_id, status="CANCELLED", …)` in another; `knowledge/repository.py:1126-1127` assigns `row.status = status` unconditionally |
| `C5T-06` | `api/routes/experiments.py:68-71` | `records = …list_experiments(limit=1)`; `return records[0]` when the expected row is missing |
| `C5T-07` | `operators/registry.py:303-316` | `LearningLayer(active_session).record_execution(...)` outside any `try` |
| `C5T-08` | `api/routes/system.py:50-53`, `api/app.py:208-217` | root `/health` route; `_requires_auth` only matches `/api/v1*` |
| `C5T-09` | `operators/job_manager.py:106-112` | `active = len(self._tasks)` checked before `self._tasks[job_id] = task` (`:287-292`) |
| `C5T-10` | `knowledge/repository.py:350-358,400-421` | `SELECT` for duplicates, then `session.add`; no unique constraint in `knowledge/models.py` |
| `C5T-11` | `operators/job_manager.py:127-132` | `if task.cancelled(): return` before any terminal status write |
| `C5T-12` | `benchmarks/datasets/__init__.py:52-57` | `raise KeyError(f"Unknown benchmark dataset …")`; the route (`api/routes/benchmarks_demos.py:61-70`) maps no `KeyError` |
| `C5T-13` | `mcp/server.py:193-201` | `"details": {"errors": exc.errors()}` (includes `input`); REST strips it at `api/app.py:272-284` |

---

*No source file was modified by this review; the only repository artifact is this document.*
