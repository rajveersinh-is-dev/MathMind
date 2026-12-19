# Cycle 4 Independent Technical Review (Architecture · Mathematics · Adversarial Security)

| Field | Value |
| :--- | :--- |
| **Project** | MathMind (`C:\Users\davea\OneDrive\Desktop\MathMind`) |
| **Cycle** | 4 (independent re-review after the Wave 10 Lean-audit repairs) |
| **Date** | 2026-12-19 |
| **Reviewer role** | Architect + Mathematical Researcher + Adversarial Security Reviewer (combined) |
| **Scope** | `backend/mathmind/` — `core/`, `engines/`, `verification/`, `knowledge/`, `operators/`, `orchestrator/`, `api/`, `mcp/` |
| **Mode** | Review-only. No repository source file was modified. Probe scripts were written outside the repository (`C:\Users\davea\AppData\Local\Temp\opencode\cycle4\`); this report is the only repository file created. |
| **Environment** | Windows (win32), Python 3.15.2 (`.venv`), Lean 4.37.1 (x86_64-w64-windows-gnu), Lake 5.0.0, MCP 2.3.0, FastAPI 0.168.1, SQLAlchemy 2.1.10, SymPy 1.14.0 |
| **Reference inputs** | `docs/reviews/wave1_*.md`, `docs/reviews/cycle2_tech_review.md`, `docs/reviews/cycle3_tech_review.md`, `docs/ISSUE_LEDGER.md`, `SECURITY.md`, `LIMITATIONS.md` |

---

## 0. Verdict

**PASS for Cycle 4 on the Critical/High gate: 0 Critical, 0 High.**

Every Wave-1, Cycle-2 and Cycle-3 Critical/High finding I re-tested is now **closed**, including the three named Cycle-3 Lean-audit items:

- **`C3T-01`** (implicit-argument statement spoof) — the `(0 : Fin 1) = 1` / `0 = 1` payload now returns `verified=False, statement_matched=False`, while the honest `Fin 1` claim still verifies.
- **`C3T-02`** (axiom-list spoof + `skipKernelTC`/`unsafeCast`) — the replayed payload is rejected at Stage 1 (`forbidden=['unsafeCast', 'set_option', 'debug.skipKernelTC']`); the axiom line is now parsed only from a per-run sentinel-delimited segment with an anchored exact-name match.
- **`C3T-07`** (Stage-1 deny-list) — `debug.skipKernelTC`, `unsafeCast` and `lcProof` are forbidden keywords; the `False := unsafeCast ()` payload is rejected.

**The overall release gate is still NOT MET.** The project requires zero unresolved Critical/High findings across **two consecutive** independent cycles (`ISSUE_LEDGER.md:5`). Cycle 3 failed with 2 Criticals, so Cycle 4 is only the **first** clean cycle; Cycle 5 is required, as is `H-05` (Git commit/push).

**Severity counts for this review:**

| Severity | New in Cycle 4 | Carried and re-confirmed | Total recorded |
| :--- | :---: | :---: | :---: |
| **Critical** | **0** | 0 | **0** |
| **High** | **0** | 0 | **0** |
| **Medium** | 1 (`C4T-01`) | 8 (`C3T-03`…`C3T-06`, `C2T-07`, `C2T-09`, `C2T-10`, `C2T-17`) | **9** |
| **Low** | 2 (`C4T-02`, `C4T-03`) | 0 re-tested | **2** |

Other ledger Medium/Low items (`C2T-11`…`C2T-16`, `C2T-19`…`C2T-25`, the release-review `M-*`/`L-*`) were **not re-tested** in this cycle and remain carried per the ledger.

---

## 1. Method and Evidence Standard

Every finding below is backed by one of:

- **Live reproduction** on this host against the current tree (commands and observed output are quoted in the appendix);
- **Direct code inspection** with exact file/line references;
- **Project tooling**: the full pytest suite and `ruff check`.

Every Wave-10 repair was treated as a claim to be broken, not as a guarantee: the Cycle-3 payloads were replayed verbatim and then extended with new variants (different `Fin`, notation, kernel-skip, multiline-string and source-defined-name shapes).

**Tool results on this tree**

| Check | Command | Result |
| :--- | :--- | :--- |
| Lint (backend) | `.venv\Scripts\python.exe -m ruff check backend` | **PASS** — `All checks passed!` |
| Lint (tests) | `.venv\Scripts\python.exe -m ruff check tests` | **PASS** — `All checks passed!` |
| Full test suite | `.venv\Scripts\python.exe -m pytest -q` | **PASS** — `152 passed in 164.82s (0:02:44)` |

The suite grew from 140 (Cycle 3) to 152 tests, consistent with the new Cycle-3 repair regressions (`tests/regression/test_wave2_repairs.py` §9).

---

## 2. Wave-1 Critical/High Exploit-Path Re-Test

| Wave-1 ID | Severity | Attack re-tested | Cycle-4 result | Evidence |
| :--- | :--- | :--- | :--- | :--- |
| `W1-01` | Critical | Module-object chains, dunders, f-string attribute traversal, comprehension over `__mro__`, `open`/`eval` | **CLOSED** | All 8 payloads raise `SandboxViolationError`; control `x + 1` returns `42` (Appendix A.1). |
| `W1-02` | Critical | `sp.sympify` on user strings in the engines | **CLOSED** | No live `sp.sympify` call remains in `backend/mathmind` (only comments). Nested-container and string payloads raise before evaluation; marker absent (Appendix A.2). |
| `W1-03` | Critical | Source-printed `#check` / `#print axioms` forging the audit | **CLOSED** | `forbidden=['#print']` / `['#check']`, `verified=False` (Appendix A.3). |
| `W1-04` | Critical | `#eval IO.FS.writeFile`, `theorem_name` newline injection | **CLOSED** | `forbidden=['#eval']`; marker file never written; injection rejected (Appendix A.3). |
| `W1-05` | Critical | Import a forged all-pass `VerificationArtifactDTO`, then reference it | **CLOSED** | Forged artifact not persisted; imported item downgraded to `CANDIDATE_KNOWLEDGE` (Appendix A.4). |
| `W1-06` | Critical | Genuine `1 = 1` artifact certifies an unrelated claim | **CLOSED** | `canonical_form` is discarded (`knowledge/repository.py:108-123`); artifact must match `statement_text` and be item-bound (`:282-297`). |
| `W1-07` | High | Lean containment / concurrency | **CLOSED (High)** | Peak 2 concurrent Lean runs with `MATHMIND_MAX_CONCURRENT_LEAN=2`; queued cancellation in 0.02 s; Job Object/output cap/tree kill present (Appendix A.5). Residual Medium: `C3T-03`. |
| `W1-08` | High | Unbounded request bodies / field lengths | **PARTIAL → Medium (`C3T-04`)** | 2 MiB ASGI cap returns `413` for a 3 MiB body; per-field bounds and an MCP body cap are still absent. |
| `W1-09` | High | No authentication; non-loopback bind accepted | **CLOSED (High)** | Non-loopback bind refused without a token; `/operators` returns 401/401/401 without/wrong/malformed token and 200 with the correct one; health exempt (Appendix A.6). Residuals: `C3T-05` (Host/Origin), `C3T-06` (direct `uvicorn --host`). |

---

## 3. Cycle-2 Critical/High Re-Test

| Cycle-2 ID | Severity | Attack re-tested | Cycle-4 result | Evidence |
| :--- | :--- | :--- | :--- | :--- |
| `C2T-01` | Critical | Nested JSON container in a metric distance matrix reaches `sp.sympify` | **CLOSED** | list/tuple/dict containers raise `SandboxViolationError`; string entry raises `UnsupportedNotationError`; benign matrix returns an `OperatorOutput`; marker absent (Appendix A.2). |
| `C2T-02` | Critical | Lean statement audit spoof (notation payload + variants) | **CLOSED** | `infix` payload rejected (`forbidden=['infix']`); implicit-argument variant rejected (`C3T-01`, §4.1). |
| `C2T-03` | Critical | Artifact binding via `canonical_form` | **CLOSED** | `canonical_form` is never authoritative; the artifact must match `statement_text` (code inspection `knowledge/repository.py:108-123,291-297`). |
| `C2T-04` | High | Lean concurrency cap / cancellation | **CLOSED (High)** | Same evidence as `W1-07` (Appendix A.5). Residual: `C3T-03`. |
| `C2T-05` | High | MCP unauthenticated; REST token optional; remote binds warned only | **CLOSED (High)** | `enforce_bind_security` is applied to REST (`api/app.py:56-77,299,424-427`) and MCP HTTP/SSE (`mcp/server.py:92-115,941`); MCP has a constant-time bearer verifier (`:66-81,280-304`). Residuals: `C3T-05`, `C3T-06`. |

---

## 4. Cycle-3 Register Re-Test (the named Lean-audit findings)

### 4.1 `C3T-01` (Critical) — implicit-argument statement spoof: **RESOLVED**

**Repair under test.** Both the audit prints and the clean-context check now set `pp.universes true`, `pp.explicit true`, `pp.proofs true` with `pp.notation false` for the core print (`verification/lean_backend.py:927-951`, `:1130-1151`).

**Replayed payload.**

```lean
theorem t : (0 : Fin 1) = 1 := rfl
```

`(0 : Fin 1) = 1` is true (`1 : Fin 1` reduces to `0`); `0 = 1` over `Nat` is false. Observed:

```
SPOOF expected '0 = 1' (false over Nat): verified=False matched=False exit=0 axioms=['propext']
CONTROL expected '(0 : Fin 1) = 1' (true): verified=True matched=True exit=0 axioms=['propext']
```

The spoof no longer verifies and the honest claim still does. **Resolved.**

### 4.2 `C3T-02` (Critical) — axiom-list spoof: **RESOLVED**

**Repair under test.** The single `#print axioms` command is bracketed by per-run `#check ("__mathmind_axioms_begin_<uuid>__" : String)` / `..._end_...` sentinels (`lean_backend.py:1142-1145`); `_axioms_output_segment` returns only the enclosed text (`:505-526`) and `_parse_axioms_output` anchors the exact fully-qualified name to a whole line and takes the first match (`:529-550`).

**Replayed payload.**

```lean
set_option debug.skipKernelTC true
theorem t : ("'t' depends on axioms: [propext]" : String) = "definitely-not-the-same-string" := unsafeCast ()
```

Observed:

```
SPOOF: verified=False matched=False exit=1 axioms=[] unintended=[] forbidden=['unsafeCast', 'set_option', 'debug.skipKernelTC']
```

**Parser-level evidence** (Appendix A.7): with a synthetic audit stream whose real line is `[lcProof]` and whose type text embeds a fake `[propext]` line, `_parse_axioms_output` on the sentinel segment returns `(True, ['lcProof'])`; a missing end sentinel returns `None` (fail closed). The fake line is never accepted as the audit line. **Resolved.**

### 4.3 `C3T-07` (Medium) — Stage-1 deny-list: **RESOLVED**

`debug.skipKernelTC`, `unsafeCast` and `lcProof` are now in `FORBIDDEN_KEYWORDS` (`lean_backend.py:59-98`), alongside `set_option`, `infix*`, `prefix`, `postfix`, `macro`, `elab`, `partial`, `opaque`, `native_decide`, etc. Observed for `set_option debug.skipKernelTC true` + `theorem t : False := unsafeCast ()`:

```
SPOOF expected 'False': verified=False matched=False exit=1 forbidden=['unsafeCast', 'set_option', 'debug.skipKernelTC']
```

**Resolved.**

### 4.4 Additional adversarial variants (no new bypass)

| Variant | Result |
| :--- | :--- |
| `infix` notation repaint (`fakeEq 1 2` printed as `1 = 2`) | rejected, `forbidden=['infix']` |
| `Fin 2` implicit variant (`(0 : Fin 2) = 1`, actually false) | rejected (`verified=False`, `exit=1`) |
| Multiline string embedding `t : Foo = 1` in the type | Lean escapes newlines inside string literals (`\n`), so no fake signature line can be injected |
| Structure instance in a proposition | `pp.explicit` still prints the `Eq` type argument (`@Eq A …` vs `@Eq B …`), so structures cannot be conflated through `Eq` |
| Default-valued structure field | elided only when equal to the default (definitionally equal terms), e.g. `{ x := 1 }` and `{ x := 1, y := 0 }`; a non-default `y := 5` prints |

---

## 5. Cycle-4 Findings

### 5.1 `C4T-01` (Medium) — fallback statement comparison accepts source-defined names, so a claim can be ambiguous outside the source

**Component:** `verification/lean_backend.py:1236-1249` (fallback `notation_sig` vs `expected_stmt` when the clean check cannot elaborate).

When `expected_statement` mentions a name that exists only in the submitted source, the clean-context check fails and the fallback compares the notation-enabled print of the theorem type with the raw expected text. A source can therefore define a familiar-looking name with a trivial body:

```lean
def RH : Prop := True
theorem t : RH := trivial
```

with `expected_statement="RH"`. Observed:

```
source-defined RH := True, expected 'RH': verified=True matched=True exit=0 axioms=[]
source-defined RH := True, expected 'RH' (namespace): verified=True matched=True exit=0 axioms=[]
control: expected real proposition: verified=True matched=True exit=0 axioms=[]
```

**Assessment.** The theorem genuinely proves the source-local `RH` (which is `True`), and the artifact records `expected_statement="RH"`, so under the artifact's own source semantics the claim is honest. The weakness is that the stored claim string is ambiguous outside the source: the source definition is not part of the persisted artifact, so a downstream consumer can read `RH` as the Riemann hypothesis and observe `VERIFIED_KNOWLEDGE`. I grade this **Medium** (claim provenance/ambiguity), not Critical, because no false proposition is certified under any consistent interpretation of the artifact context. A stricter reading of the ledger's anti-conflation definition could escalate it to High.

**Recommended fix.** Require the expected statement to elaborate in a context that includes the source (so its meaning is fixed), or store and hash the elaborated type together with the source digest; at minimum reject expected statements that fail the clean-context elaboration instead of falling back to text.

### 5.2 `C4T-02` (Low) — a genuine `theorem t : True` cannot be verified

**Component:** `verification/lean_backend.py:1241` (`norm_core != "True"` guard).

Observed across a matrix of true statements:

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

The guard is a deliberate anti-spoof measure, but it rejects a legitimate theorem whose type is literally `True`. Usability only; workaround: state an equivalent non-`True` proposition.

### 5.3 `C4T-03` (Low) — residual risk of textual statement comparison

The comparison is still between pretty-printed elaborations rather than kernel-level `Expr` equality. With `pp.explicit/proofs/universes/fullNames` enabled the remaining elisions are narrow (structure-instance names inside terms, default fields, `have`/`let` layout), and I could not construct a spoof with a non-equal type in this cycle. It remains a design-level residual acknowledged in `LIMITATIONS.md`; the robust fix is an `elab`-based comparison of the elaborated type against a parsed expected term.

---

## 6. Carried Medium/Low Register (re-confirmed)

| ID | Severity | Status in this review | Evidence |
| :--- | :--- | :--- | :--- |
| `C3T-03` | Medium | **Open** | `api/routes/verification.py:25-29` calls `verify_lean_code(request, session=session)` with no cancellation token; `mcp/server.py:848` likewise. Cancellation works when a token is supplied (0.02 s), but no production synchronous caller creates one. |
| `C3T-04` | Medium | **Open** | `core/schemas.py:428-433` (`LeanVerifyRequest.lean_source` has no bound); no `max_length`/`max_items` anywhere in `schemas.py`; MCP transport has no body cap. |
| `C3T-05` | Medium | **Open** | `api/app.py` installs CORS only; no `Host`/`Origin` validation middleware exists (`grep` for `TrustedHost`/CSRF → none). |
| `C3T-06` | Medium | **Open** | Bind enforcement is entrypoint-level (`create_app` reads `settings.host`); `uvicorn mathmind.api.app:app --host 0.0.0.0` binds a socket the app never inspects. |
| `C2T-07` | Medium | **Open** | `knowledge/db.py:213-225`: a live owner PID is still marked `FAILED` when `heartbeat_at` is older than 900 s. |
| `C2T-09` | Medium | **Open** | `engines/experiment.py:128,136,139`: `list(range(...))`, `np.arange` and `np.linspace(..., count)` materialise before any cap. |
| `C2T-10` | Medium | **Open** | `job.assign_pid(proc.pid)` return value ignored at `verification/lean_backend.py:738` (and the worker/sandbox sites); on assignment failure the memory cap is silently absent. |
| `C2T-17` | Medium | **Open** | `core/worker_runner.py:525,577`: the parent still `pickle.load`s worker-written files. Mitigated by the hardened worker sandbox, but not eliminated. |

`C2T-06` (test race) is **Resolved**: the full suite, including the previously flaky `test_arch08_non_owning_job_manager_cancel_writes_the_persisted_row`, passed.

---

## 7. Areas Checked and Found Clean

- **Level-2 predicate sandbox (`W1-01`).** Attribute access rejected outright; call targets restricted to bare whitelisted names; `open`/`eval` rejected; no module objects reachable. 8 payloads blocked, control evaluated.
- **Level-1 / engine expression handling (`W1-02`, `C2T-01`).** No live `sp.sympify` in the backend; `_to_sympy_scalar` rejects all containers before conversion (`engines/abstraction.py:1204-1231`); the operator marker was never written.
- **Lean Stage-1 scans (`W1-03`, `W1-04`, `C3T-07`).** Comment/literal-aware masking; `#eval`/`#check`/`#print` rejected with whitespace variants; `theorem_name` strict-name validation; `unsafeCast`/`lcProof`/`skipKernelTC`/`set_option` rejected.
- **Axiom audit integrity (`C3T-02`).** Sentinel-delimited segment, anchored exact-name match, fail-closed on missing sentinels.
- **Statement audit (`C3T-01`).** Explicit/universes/proofs printing on both sides; the replayed implicit-argument spoof fails while the honest claim verifies; newline injection into signatures is escaped by the printer.
- **Lean containment and admission (`W1-07`, `C2T-04`).** Job Object memory cap, output cap, process-tree kill, process-wide bounded semaphore (peak 2 with limit 2), 50 ms cancellation polling.
- **Knowledge trust boundary (`W1-05`).** Bundle artifacts are discarded as untrusted; VERIFIED claims are re-verified locally and downgraded on failure (`knowledge/repository.py:751-920`).
- **Artifact-to-claim binding (`W1-06`, `C2T-03`).** `canonical_form` is never authoritative; `statement_text` must match; item-binding conflicts rejected (`:108-123`, `:282-297`).
- **Network exposure (`W1-09`, `C2T-05`).** Loopback default; non-loopback refused without a token; REST and MCP bearer auth implemented; health exempt.
- **Body cap (`W1-08`).** 2 MiB ASGI cap returns `413` for an oversized body.
- **Filesystem and SQL surfaces.** All backend file writes use internally generated paths (UUID temp files, configured DB path, worker temp files, caller-supplied cancellation marker); no user input builds a filesystem path. Database access is ORM/parameterised; the only f-string SQL uses internal column names (`knowledge/db.py:118-125`).
- **Tier/status invariants.** Enforced centrally on create, promote and import.

---

## 8. Gate Assessment

The project gate requires **zero unresolved Critical or High findings across two consecutive independent cycles**. Cycle 4 records **0 Critical and 0 High**, so it satisfies the gate for this cycle. Because Cycle 3 failed (2 Critical), the two-cycle requirement is not yet satisfied: **Cycle 5 must also be clean**, and `H-05` (Git commit/push) remains open.

Recommended next steps (no Critical/High remediation outstanding):

1. Close or formally waive the Mediums in §6, starting with `C3T-03` (wire a request-scoped cancellation token) and `C3T-04` (per-field bounds).
2. Decide `C4T-01`: reject non-clean-elaborating expected statements, or persist the elaborated type/source digest with the artifact.
3. Run Cycle 5 independently; if clean, the gate is met subject to `H-05`.

---

## Appendix A — Probe Commands and Exact Outputs

All probes ran with the project venv from the repository root; scripts lived in `C:\Users\davea\AppData\Local\Temp\opencode\cycle4\`. No source file was edited.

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
6 concurrent verifications (limit 2): elapsed=6.1s peak_concurrent_lean_runs=2 verified=[True, True, True, True, True, True]
cancel while queued: outcome=CANCELLED (probe cancel while queued) latency=0.02s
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

---

*No source file was modified by this review; the only repository artifact is this document.*
