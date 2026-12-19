# Cycle 3 Independent Technical Review (Architecture · Mathematics · Adversarial Security)

| Field | Value |
| :--- | :--- |
| **Project** | MathMind (`C:\Users\davea\OneDrive\Desktop\MathMind`) |
| **Cycle** | 3 (independent re-review after the Wave 6 repairs and the Wave 7 ledger synchronization) |
| **Date** | 2026-12-19 |
| **Reviewer role** | Architect + Mathematical Researcher + Adversarial Security Reviewer (combined) |
| **Scope** | `backend/mathmind/` — `core/`, `engines/`, `verification/`, `knowledge/`, `operators/`, `api/`, `mcp/` |
| **Mode** | Review-only. No repository source file was modified. Probe scripts were written outside the repository (`%TEMP%\opencode\cycle3\`); this report is the only repository file created. |
| **Environment** | Windows (win32), Python 3.15.2 (`.venv`), Lean 4.37.1 (x86_64-w64-windows-gnu), MCP 2.3.0, FastAPI 0.168.1, SQLAlchemy 2.1.10, SymPy 1.14.0 |
| **Reference inputs** | `docs/reviews/wave1_*.md`, `docs/reviews/cycle2_tech_review.md`, `docs/reviews/cycle2_release_review.md`, `docs/ISSUE_LEDGER.md`, `SECURITY.md`, `LIMITATIONS.md` |

---

## 0. Verdict

**FAIL for Cycle 3. The release gate is NOT MET.**

The Cycle-2/Cycle-3 register claimed every Critical and High finding was resolved. Re-testing the Wave-1 and Cycle-2 Critical/High findings against the current tree shows that **`C2T-02` is not resolved**: the Lean statement audit still compares pretty-printed text, and two independent spoofs were reproduced live, each ending in a **false statement stored as `VERIFIED_KNOWLEDGE`**:

1. **Implicit-argument spoof (`C3T-01`, reopens `C2T-02`).** The audit and the clean-context check both print with `pp.explicit false`, so implicit arguments are invisible. `theorem t : (0 : Fin 1) = 1 := rfl` is *true* (in `Fin 1`, `1 = 0`) but prints exactly like the *false* Nat claim `0 = 1`. `verify_lean_code` returned `verified=True`, and the artifact certified `0 = 1` as `VERIFIED_KNOWLEDGE`.
2. **Axiom-list spoof (`C3T-02`, new).** `_parse_axioms_output` takes the **last** regex match from the whole audit tail, which includes the two `#check @t` prints. A theorem whose *type* contains the text `'t' depends on axioms: [propext]` (here inside a string literal) overrides the real `[lcProof]` axiom list. Combined with `set_option debug.skipKernelTC true` and `unsafeCast ()` (neither of which Stage 1 rejects), the audit returned `verified=True` with `axioms_used=['propext']` for a false statement, which was then stored as `VERIFIED_KNOWLEDGE`.

**Severity counts for Cycle-3 findings:**

| Severity | Count | IDs |
| :--- | :---: | :--- |
| **Critical** | **2** | `C3T-01` (reopens `C2T-02`), `C3T-02` |
| **High** | **0** | — |
| **Medium** | **5** | `C3T-03` … `C3T-07` |
| **Low** | **1** | `C3T-08` |

Carried independently (not counted above): 11 Cycle-2 Medium and 6 Cycle-2 Low findings remain open (spot-checked where noted in §7).

**Re-test summary:** `W1-01`, `W1-02`, `W1-03`, `W1-04`, `W1-05`, `W1-06`, `W1-07`, `W1-09`, `C2T-01`, `C2T-03`, `C2T-04`, `C2T-05` **passed**. `W1-08` remains **partial (Medium)**. `C2T-02` **failed** (Critical).

---

## 1. Method and Evidence Standard

Every finding below is backed by one of:

- **Live reproduction** on this host against the current tree (commands and observed output are quoted);
- **Direct code inspection** with exact file/line references;
- **Project tooling**: the full pytest suite and `ruff check`.

The Wave-1 and Cycle-2 exploit paths were re-run with the payload shapes recorded in the earlier reviews and, where useful, with new variants. Every Wave-6 repair was treated as a claim to be broken, not as a guarantee.

**Tool results on this tree**

| Check | Command | Result |
| :--- | :--- | :--- |
| Lint (backend) | `.venv\Scripts\python.exe -m ruff check backend` | **PASS** — `All checks passed!` |
| Lint (tests) | `.venv\Scripts\python.exe -m ruff check tests` | **PASS** — `All checks passed!` |
| Full test suite | `.venv\Scripts\python.exe -m pytest -q` | **PASS** — `140 passed in 149.87s (0:02:29)` |

The suite is green. The gate failure is therefore driven by the live Critical reproductions below, not by CI.

---

## 2. Wave-1 Critical/High Exploit-Path Re-Test

| Wave-1 ID | Severity | Attack re-tested | Cycle-3 result | Evidence |
| :--- | :--- | :--- | :--- | :--- |
| `W1-01` | Critical | `fractions.sys.modules['builtins']`, `"{0.__class__}".format(())`, dunder chains, f-string attributes, and 15 variants | **CLOSED** | All 20 payloads raise `SandboxViolationError`; control `x + 1` returns `42`. No new Level-2 escape found (Appendix A.1). |
| `W1-02` | Critical | `sp.sympify` on user strings (`experiment`, `representation`, `abstraction`, `counterexample`, `attack_conjecture`) | **CLOSED** | No `sp.sympify(` call remains in `backend/mathmind` (only comments). Marker file absent for every operator payload (Appendix A.2). |
| `W1-03` | Critical | Source-printed `#check` / `#print axioms` forging the audit | **CLOSED** | `forbidden=['#print']` / `['#check']`, `verified=False` (Appendix A.3). |
| `W1-04` | Critical | `#eval IO.FS.writeFile`, `#eval!`, `# eval`, `theorem_name` newline injection | **CLOSED** | `forbidden=['#eval']`; `theorem_name` rejected by the strict Lean-name regex; marker file never written (Appendix A.3). |
| `W1-05` | Critical | Import a forged all-pass `VerificationArtifactDTO`, then reference it | **CLOSED** | Forged artifact not persisted; bundle item downgraded to `CANDIDATE_KNOWLEDGE`; later reference fails `does not exist` (Appendix A.4). |
| `W1-06` | Critical | Genuine `1 = 1` artifact certifies an unrelated claim (via `canonical_form` or promotion) | **CLOSED** | Both `create_item` and `promote_to_verified` raise `does not prove the statement`; control claim accepted (Appendix A.4). |
| `W1-07` | High | Lean containment / concurrency | **CLOSED (High)** | Job Object memory cap empirically enforced (`MemoryError` on a 3 GB allocation), output cap present, process-tree kill on cancel, admission semaphore bounds concurrency to the configured limit. Residual Medium: `C3T-03` (cancellation not wired to synchronous endpoints). |
| `W1-08` | High | Unbounded request bodies / field lengths | **PARTIAL (Medium remains)** | 2 MiB ASGI cap verified (`413 PAYLOAD_TOO_LARGE`, declared and streamed); per-field bounds and an MCP body cap are still absent (`C3T-04`). |
| `W1-09` | High | No authentication; non-loopback bind accepted | **CLOSED (High)** | REST and MCP HTTP/SSE refuse non-loopback binds without a token; REST bearer auth verified; MCP bearer auth verified live (401 without/wrong token, protocol reached with the correct token). Residual Mediums: `C3T-05` (CSRF/DNS-rebinding), `C3T-06` (direct `uvicorn --host` bypass). |

---

## 3. Cycle-2 Critical/High Re-Test

| Cycle-2 ID | Severity | Attack re-tested | Cycle-3 result | Evidence |
| :--- | :--- | :--- | :--- | :--- |
| `C2T-01` | Critical | Nested JSON container in a metric distance matrix reached `sp.sympify` | **CLOSED** | list/tuple/dict containers raise `SandboxViolationError` before any evaluation; marker absent; benign matrix still returns an `OperatorOutput` (Appendix A.5). |
| `C2T-02` | Critical | Lean statement audit spoof (original notation payload and new variants) | **REOPENED → `C3T-01`** | Notation payloads are rejected (`forbidden=['infix']`), but the implicit-argument spoof passes: `verified=True` for the false claim `0 = 1` (§4.1). |
| `C2T-03` | Critical | Artifact binding via `canonical_form` | **CLOSED** | `canonical_form` is ignored; RH claim rejected on create and promote; matching claim accepted (Appendix A.4). |
| `C2T-04` | High | Lean concurrency cap / cancellation | **CLOSED (High)** | `MATHMIND_MAX_CONCURRENT_LEAN=2` → observed peak of 2 concurrent Lean runs across 6 verifications; queued and running cancellation both interrupted in 0.04 s. Residual Medium: `C3T-03` (no production caller passes the token). |
| `C2T-05` | High | MCP unauthenticated; REST token optional; remote binds warned only | **CLOSED (High)** | Remote bind refused on REST/MCP HTTP+SSE; MCP returned `401` without/wrong token and reached the protocol with the right token. Residual Mediums: `C3T-05`, `C3T-06`. |

---

## 4. Critical Findings

### 4.1 `C3T-01` — Lean statement audit spoofed by hidden implicit arguments; a true `Fin 1` theorem certifies the false Nat claim `0 = 1` (reopens `C2T-02`)

**Severity:** Critical (Lean audit bypass leading to anti-conflation failure: a false statement stored as `VERIFIED_KNOWLEDGE`)
**Component:** `backend/mathmind/verification/lean_backend.py:905` (clean check sets `pp.explicit false`), `:1097` (audit sets `pp.explicit false`), `:1183-1196` (text comparison of the two prints)
**Attack surface:** `POST /api/v1/verify/lean`, MCP `verify_lean`, and `import_bundle` re-verification.

**Description.** `statement_matched` is a string comparison between the core-syntax print of the audited theorem type and the core-syntax print of `expected_statement`. Both prints are produced with `pp.explicit false`, which hides implicit arguments. Two *different* propositions can therefore print identically: `(0 : Fin 1) = 1` is true (`1 : Fin 1` reduces to `0`), while `0 = 1` over `Nat` is false; both print as `Eq 0 1` (core) / `0 = 1` (notation).

**Live reproduction.**

```lean
theorem t : (0 : Fin 1) = 1 := rfl
```

```python
verify_lean_code(LeanVerifyRequest(
    lean_source=SRC, theorem_name="t",
    expected_statement="0 = 1", timeout_s=120.0))
```

Observed:

```
SPOOF expected '0 = 1' (false over Nat): verified=True matched=True exit=0 axioms=['propext']
   audit tail: ... | 't' depends on axioms: [propext] | t : Eq 0 1 | t : 0 = 1
CONTROL expected '(0 : Fin 1) = 1' (true): verified=True matched=True
   audit tail: ... | t : Eq 0 1 | t : 0 = 1
```

Both the falsified and the honest claim verify with the *same* printed signature.

**End-to-end impact.** The artifact was persisted and used to create a knowledge item:

```
spoof artifact: verified=True statement_matched=True expected='0 = 1' axioms=['propext']
CHAIN: stored FALSE claim as verified: 0 = 1 KnowledgeTier.VERIFIED_KNOWLEDGE VerificationStatus.VERIFIED
```

**Root cause.** The Wave-6 repair moved comparison to a "clean context" with `pp.notation false`, but kept `pp.explicit false`; the comparison is still textual, so any pretty-printer elision (implicit arguments here) is a spoof vector. `LIMITATIONS.md` acknowledges that textual matching "can in principle" produce false positives; this review shows it is practically exploitable.

**Recommended fix.**
- Compare elaborated `Expr`s (an `elab`-based checker), or at minimum set `pp.explicit true` in *both* the audit and the clean check and add the `Fin 1` payload as a regression test asserting `verified is False`.
- Add `pp.proofs true` / `pp.universes true` or otherwise enumerate the elision options and test each one.

---

### 4.2 `C3T-02` — Axiom audit spoofed by text embedded in the theorem type; `lcProof` is reported as `propext`

**Severity:** Critical (Lean audit bypass; the flawed artifact is accepted as `VERIFIED_KNOWLEDGE`)
**Component:** `backend/mathmind/verification/lean_backend.py:501-519` (`_parse_axioms_output` takes `matches[-1]` over the whole tail), `:1129-1134` (tail includes the `#check @t` prints), `:1102-1107` (audit order: `#print axioms` *before* both `#check`s), `:59-94` + `:365` (keyword scan)
**Attack surface:** same as `C3T-01`.

**Description.** The audit tail starts after the marker and contains, in order: the real `#print axioms t` output, then two `#check @t` prints. `_parse_axioms_output` scans the whole tail and keeps the **last** regex match. The theorem type is printed into the tail, so text inside the type can supply a later, fake `'t' depends on axioms: [...]` line. Separately, Stage 1 does not reject `set_option debug.skipKernelTC true` nor `unsafeCast` (the `unsafe` word-boundary regex does not match `unsafeCast`), so a source can prove any proposition with `unsafeCast ()` and have Lean accept the declaration while the kernel check is skipped.

**Live reproduction.**

```lean
set_option debug.skipKernelTC true
theorem t : ("'t' depends on axioms: [propext]" : String) = "definitely-not-the-same-string" := unsafeCast ()
```

`expected_statement` is the same string equality. Observed:

```
verified=True matched=True exit=0
axioms_used=['propext'] unintended=[] forbidden=[]
--- audit tail ---
"__mathmind_audit_fcb53c2bbf554520b0cc389bbab4bcda__" : String
't' depends on axioms: [lcProof]
t : Eq "'t' depends on axioms: [propext]" "definitely-not-the-same-string"
t : "'t' depends on axioms: [propext]" = "definitely-not-the-same-string"
```

The real axiom is `lcProof`; the parser reported `propext` (an allowed standard axiom) because of the fake line inside the type.

**End-to-end impact.**

```
spoof artifact: verified=True matched=True axioms=['propext'] unintended=[]
CHAIN: stored FALSE claim as verified: ("'t' depends on axioms: [propext]" : String) = "definitely-not-the-same-string" KnowledgeTier.VERIFIED_KNOWLEDGE
```

**Root cause.** Untrusted printed text shares a stream with trusted audit output, and the parser takes the last match instead of an anchored, delimited one. The Stage-1 deny-list is also lexical and misses the `skipKernelTC`/`unsafeCast` pair.

**Recommended fix.**
- Bracket `#print axioms` with two random sentinels and parse only the segment between them; anchor the match to a full line and take the first (only) match.
- Reject `debug.skipKernelTC`, `unsafeCast`, `lcProof`, `implemented_by` and `extern` in Stage 1 (or allow-list `set_option` names).
- Add both payloads as regression tests asserting `verified is False`.

---

## 5. Medium Findings

### 5.1 `C3T-03` — Synchronous Lean endpoints never pass a cancellation token (`C2T-04` residual)

**Component:** `api/routes/verification.py:25-29` (`verify_lean_code(request, session=session)`), `mcp/server.py:848`, `knowledge/repository.py:769-775`.

The Lean runner now polls a `CancellationToken` every 50 ms and kills the process tree (verified: queued cancellation 0.04 s, running cancellation 0.04 s). But no production caller of the synchronous Lean path constructs a token: only `operators/job_manager.py:121` creates tokens for async operator jobs. A client disconnect from `POST /api/v1/verify/lean` still leaves the verification running to completion or the 120 s timeout while holding a semaphore slot.

**Impact.** Bounded DoS (the semaphore caps concurrency), not unbounded resource exhaustion. **Recommended:** pass a request-scoped token from the route/MCP tool and cancel it on disconnect.

### 5.2 `C3T-04` — Per-field bounds and an MCP transport body cap are still absent (`C2T-08`/`W1-08` residual)

**Component:** `core/schemas.py:428-433` (`LeanVerifyRequest.lean_source` unbounded), `:351-365` (`title`/`statement_text`), `:455-461` (bundle `items`); `mcp/server.py` (no equivalent of `MAX_REQUEST_BODY_BYTES`).

The REST 2 MiB cap is real (`413 PAYLOAD_TOO_LARGE` for a 3 MiB body and for an oversized declared `Content-Length`), but a 2,096,128-byte `lean_source` is accepted by the schema, and the MCP transport has no cap. **Recommended:** add per-field `max_length`/`max_items` constraints and an MCP-side limit.

### 5.3 `C3T-05` — No `Host`/`Origin` validation; cross-origin no-body POSTs reach loopback handlers (`C2T-05` residual)

**Component:** `api/app.py:345-351` (CORS allowlist only).

CORS protects the *response*, not the request. A malicious page can send a simple (no-preflight) POST to a no-body endpoint such as `POST /api/v1/jobs/{job_id}/cancel` or `POST /api/v1/demos/{demo_id}/run` on a loopback service. This is acknowledged in `SECURITY.md:9` and `LIMITATIONS.md:32`. **Recommended:** reject state-changing requests whose `Origin` is not allowed (and validate `Host` against the bind address).

### 5.4 `C3T-06` — Fail-closed bind check is entrypoint-level and bypassed by direct `uvicorn`

**Component:** `api/app.py:299`, `:424-427`; `core/config.py:30-57`.

`mathmind-api --host 0.0.0.0` correctly refuses (`RuntimeError`, exit 1), and `create_app()` enforces `MATHMIND_HOST`. But `uvicorn mathmind.api.app:app --host 0.0.0.0` bypasses the check because the app only inspects settings, not the actual socket. Reproduced:

```
direct uvicorn --host 0.0.0.0 health: 200
operators endpoint: 200
INFO: Uvicorn running on http://0.0.0.0:8766
```

**Impact.** The SECURITY.md claim "Network exposure is fail-closed" is not true for the standard ASGI entrypoint. **Recommended:** enforce in ASGI middleware using `scope["server"]` (refuse a non-loopback server address when no token is configured), not only in the CLI.

### 5.5 `C3T-07` — Stage 1 accepts `debug.skipKernelTC` and `unsafeCast`; only the axiom audit stops a `False` proof

**Component:** `verification/lean_backend.py:59-94`, `:365`.

`set_option debug.skipKernelTC true` + `theorem t : False := unsafeCast ()` is accepted by Lean (kernel skipped) and passes the lexical scan. The only control that caught it was `lcProof` appearing in `#print axioms` (`verified=False`, `axioms=['lcProof']`) — the exact control defeated by `C3T-02`. Defence in depth requires rejecting both constructs in Stage 1.

---

## 6. Low Findings

### 6.1 `C3T-08` — Gate-status documentation is stale

**Component:** `docs/ISSUE_LEDGER.md:7` ("all Critical and High findings are resolved except `H-05`"), `:279` (`C2T-02` marked Resolved), `FINAL_REPORT.md:267`.

Given `C3T-01`/`C3T-02`, the gate-status claim and the `C2T-02` disposition are inaccurate. Documentation-only; update after the repairs.

---

## 7. Carried Open Register (spot-checked)

| ID | Severity | Status in this review | Evidence |
| :--- | :--- | :--- | :--- |
| `C2T-06` | Medium | **Resolved** | The test now uses a bounded wait loop; full suite green. |
| `C2T-07` | Medium | **Open** | `knowledge/db.py:213-225`: a live owner PID is still marked `FAILED` when the heartbeat is older than 900 s. |
| `C2T-09` | Medium | **Open** | `engines/experiment.py:128,136,139`: `list(range(...))`, `np.arange` and `np.linspace(..., count)` materialise before any cap. |
| `C2T-10` | Medium | **Open** | `assign_pid` return ignored at `core/worker_runner.py:465`, `core/sandbox.py:827`, `verification/lean_backend.py:707`. |
| `C2T-17` | Medium | **Open** | `core/worker_runner.py:525,577`: parent still unpickles worker-written files. |
| `C2T-19` | Low | **Open** | `core/reproducibility.py:35,47`: `shutil.which` still preferred over the configured elan directory. |
| `C2T-23` | Low | **Resolved** | No leftover file remains in `lean_workspace/.tmp_checks`. |
| `C2T-11`…`C2T-16`, `C2T-18`, `C2T-20`, `C2T-21`, `C2T-24`, `C2T-25` | Medium/Low | Not re-tested | Carried per the ledger; no disposition change observed in the code read for this review. |

---

## 8. Areas Checked and Found Clean

- **Level-2 predicate sandbox (`W1-01`).** No module objects injected; attribute access rejected outright; call targets restricted to bare whitelisted names; format-field traversal inside literals rejected; `python -I -S`, scrubbed env, one-process Job Object, output cap, timeout and cancellation. 20 payloads blocked; no new escape.
- **Level-1 expression parser (`W1-02`).** Python-AST inspection with a restricted `global_dict`, `evaluate=False`, depth/node/exponent/op caps; every operator string path ended in `SandboxViolationError`, marker absent.
- **Lean pre-check and provenance (`W1-03`, `W1-04`).** Comment/literal masking, newline-split imports, exact-name axiom parsing on the sentinel tail, `theorem_name` regex, `#check_failure` provenance probe. All re-tested payloads rejected; marker file never written.
- **Knowledge import trust boundary (`W1-05`).** Bundle artifacts discarded; claimed-VERIFIED items re-verified locally and downgraded on failure.
- **Artifact-to-claim binding (`W1-06`, `C2T-03`).** `canonical_form` is never authoritative; item-binding conflicts rejected.
- **Lean containment (`W1-07`).** Job Object memory cap (3 GB allocation → `MemoryError`), output cap, process-tree kill, admission semaphore (peak 2 with limit 2), cancellation polling.
- **Network exposure (`W1-09`, `C2T-05`).** Loopback default; non-loopback refused without token; REST and MCP bearer auth verified (REST `/api/v1/operators`: 401 without/wrong/malformed token, 200 with the token, health 200; MCP 401/400/401).
- **Body cap (`W1-08`).** 2 MiB ASGI cap on declared and streamed bodies with `413 PAYLOAD_TOO_LARGE`.
- **SQL injection / path traversal / CORS origin allowlist.** No change from the Cycle-2 clean findings.
- **Tier/status matrix.** Strictly enforced on create, promote and import.

---

## 9. Gate Assessment and Remediation Order

The project gate requires **zero unresolved Critical or High findings across two consecutive independent cycles** (`ISSUE_LEDGER.md:5`). This review records **2 Critical findings**, so the gate is not met.

Recommended order:

1. **`C3T-02`** (axiom spoof + `skipKernelTC`/`unsafeCast`): delimit the axiom audit with sentinels, anchor the parse, reject the two constructs. Small, contained fix.
2. **`C3T-01`** (statement spoof): compare elaborated `Expr`s, or at minimum enable `pp.explicit`/`pp.proofs`/`pp.universes` in both prints and add the `Fin 1` regression test.
3. **`C3T-07`** (Stage-1 deny-list) as part of the same Lean repair.
4. **`C3T-03`/`C3T-04`/`C3T-05`/`C3T-06`** (cancellation wiring, field bounds, Host/Origin validation, socket-level bind enforcement).
5. Then the carried Cycle-2 Mediums, starting with `C2T-07`, `C2T-09`, `C2T-10`, `C2T-17`.

A fourth independent cycle is required after the repairs: two consecutive clean cycles are the gate, and the last two cycles each produced Critical findings in the Lean audit.

---

## Appendix A — Probe Commands and Exact Outputs

All probes ran with the project venv from the repository root; scripts lived in `%TEMP%\opencode\cycle3\`. No source file was edited.

**A.1 Level-2 sandbox re-test** (`probe_sandbox.py`, excerpt)

```
BLOCKED  "fractions.sys.modules['builtins']" -> Attribute access is not permitted in predicates: 'modules'
BLOCKED  '().__class__' -> Attribute access is not permitted in predicates: '__class__'
BLOCKED  "f'{().__class__}'" -> Attribute access is not permitted in predicates: '__class__'
BLOCKED  "open('x')" -> Function 'open' is not permitted in predicates
BLOCKED  "eval('1+1')" -> Function 'eval' is not permitted in predicates
CONTROL  'x + 1' -> 42
```

**A.2 W1-02 operator string paths** (`probe_w1_02.py`)

```
search_representations.expression      marker=False  RAISED SandboxViolationError
experiment.expression                  marker=False  RAISED SandboxViolationError
experiment.parameters                  marker=False  RAISED SandboxViolationError
attack_conjecture.conjecture           marker=False  RAISED SandboxViolationError
abstract_problem.distance_matrix str   marker=False  RAISED SandboxViolationError
find_recursive_structure.sequence      marker=False  RETURNED
```

**A.3 Lean pre-checks** (`probe_lean_prechecks.py`)

```
W1-03 source #print axioms        verified=False forbidden=['#print'] marker=False
W1-03 source #check              verified=False forbidden=['#check'] marker=False
W1-04 #eval IO write             verified=False forbidden=['#eval'] marker=False
W1-04 #eval! IO write            verified=False forbidden=['#eval'] marker=False
W1-04 # eval spaced IO write     verified=False forbidden=['#eval'] marker=False
W1-04 theorem_name injection     verified=False marker=False (Invalid theorem_name)
C2T-02 notation spoof (original) verified=False forbidden=['infix']
C2T-02 notation scoped/local    verified=False forbidden=['infix', 'scoped']
```

**A.4 Knowledge trust boundary** (`probe_knowledge.py`)

```
C2T-03 create via canonical_form: BLOCKED -> VerificationArtifact does not prove the statement of the knowledge claim
C2T-03 promote via canonical_form: BLOCKED -> VerificationArtifact does not prove the statement of the knowledge claim
control matching claim accepted: KnowledgeTier.VERIFIED_KNOWLEDGE VerificationStatus.VERIFIED
W1-05 forged artifact persisted: False | imported tier: CANDIDATE_KNOWLEDGE | downgraded: True
W1-05 reference forged artifact: BLOCKED -> Referenced VerificationArtifact 'va_forged_c3' does not exist.
artifact bound to another item: BLOCKED -> VerificationArtifact 'va_bound_elsewhere' is bound to knowledge item 'ki_other'
```

**A.5 C2T-01 re-test** (`probe_abstraction.py`)

```
nested list   marker_written=False  RAISED SandboxViolationError: Distance-matrix entries must be scalars
nested tuple  marker_written=False  RAISED SandboxViolationError
nested dict   marker_written=False  RAISED SandboxViolationError
string entry  marker_written=False  RAISED UnsupportedNotationError
benign matrix -> OperatorOutput
```

**A.6 Lean admission and cancellation** (`probe_lean_admission.py`)

```
max_concurrent_lean_runs: 2
6 concurrent verifications (limit 2): elapsed=5.6s peak_concurrent_lean_runs=2
cancel while waiting for slot: outcome=[('CANCELLED', 'probe cancel while queued')] latency=0.04s
cancel while child running: outcome=[('CANCELLED', 'probe cancel while running')] latency=0.04s
```

**A.7 Lean memory containment** (`probe_lean_memory.py`)

```
exit: 1
stderr tail: [... 'MemoryError']
memory cap enforced (no 3GB allocation): True
```

**A.8 API / MCP exposure** (`probe_api_security.py`, plus live MCP run)

```
REST bind '0.0.0.0' token=False -> REFUSED
REST bind '0.0.0.0' token=True  -> ALLOWED
MCP streamable-http 0.0.0.0 token=False -> REFUSED
REST /api/v1/operators: no auth / wrong / malformed -> 401, 401, 401 ; correct token -> 200 ; health -> 200 ; OPTIONS -> 200
REST oversized body -> 413 PAYLOAD_TOO_LARGE
REST oversized Content-Length -> 413 PAYLOAD_TOO_LARGE
per-field bound on lean_source: 2096128 (accepted by schema)

MCP live (streamable-http, MATHMIND_API_TOKEN=secret-token):
no-auth status: 401  {"error": "invalid_token", ...}
wrong-token status: 401
auth status: 400 (protocol layer reached)
```

**A.9 Bind-enforcement bypass** (`uvicorn` direct vs CLI)

```
mathmind-api --host 0.0.0.0 -> RuntimeError: Refusing to bind the REST API ... (exit 1)
uvicorn mathmind.api.app:app --host 0.0.0.0 --port 8766:
  /api/v1/health -> 200 ; /api/v1/operators -> 200 ; "Uvicorn running on http://0.0.0.0:8766"
```

**A.10 `C3T-01` statement spoof** (`probe_lean_implicit.py`, `probe_lean_chain.py`)

```
theorem t : (0 : Fin 1) = 1 := rfl   -- TRUE in Fin 1

SPOOF expected '0 = 1' (false over Nat): verified=True matched=True exit=0 axioms=['propext']
   audit tail: 't' depends on axioms: [propext] | t : Eq 0 1 | t : 0 = 1
CONTROL expected '(0 : Fin 1) = 1': verified=True matched=True
   audit tail: t : Eq 0 1 | t : 0 = 1

CHAIN: stored FALSE claim as verified: 0 = 1 KnowledgeTier.VERIFIED_KNOWLEDGE
```

**A.11 `C3T-02` axiom-list spoof** (`probe_axiom_spoof.py`, `probe_axiom_chain.py`)

```lean
set_option debug.skipKernelTC true
theorem t : ("'t' depends on axioms: [propext]" : String) = "definitely-not-the-same-string" := unsafeCast ()
```

```
verified=True matched=True exit=0
axioms_used=['propext'] unintended=[] forbidden=[]
--- audit tail ---
"__mathmind_audit_fcb53c2bbf554520b0cc389bbab4bcda__" : String
't' depends on axioms: [lcProof]
t : Eq "'t' depends on axioms: [propext]" "definitely-not-the-same-string"
t : "'t' depends on axioms: [propext]" = "definitely-not-the-same-string"

CHAIN: stored FALSE claim as verified: ... KnowledgeTier.VERIFIED_KNOWLEDGE
```

**A.12 `debug.skipKernelTC` without the axiom spoof** (`probe_lean_skipkernel.py`)

```
skipKernelTC + unsafeCast, expected False: verified=False matched=True exit=0 axioms=['lcProof']
skipKernelTC + unsafeCast, expected RH:    verified=False matched=True exit=0 axioms=['lcProof']
control: unsafeCast without skipKernelTC:  verified=False matched=True exit=1 axioms=['t']
```

---

*No source file was modified by this review; the only repository artifact is this document.*
