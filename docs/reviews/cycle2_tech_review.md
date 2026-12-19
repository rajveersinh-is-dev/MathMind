# Cycle 2 Independent Technical Review (Architecture · Mathematics · Adversarial Security)

| Field | Value |
| :--- | :--- |
| **Project** | MathMind (`C:\Users\davea\OneDrive\Desktop\MathMind`) |
| **Cycle** | 2 (first independent review after the Wave 2–4 repair passes) |
| **Date** | 2026-12-19 |
| **Reviewer role** | Architect + Mathematical Researcher + Adversarial Security Reviewer (combined) |
| **Scope** | `backend/mathmind/` — `core/`, `knowledge/`, `verification/`, `engines/`, `operators/`, `orchestrator/`, `api/`, `mcp/` |
| **Mode** | Review-only. No source file was modified. Probe scripts were written outside the repository (`%TEMP%\opencode\`); this report is the only repository file created. |
| **Environment** | Windows (win32), Python 3.15.2 (`.venv`), Lean 4.37.1 + Lake 5.0.0 (elan), SQLite via SQLAlchemy 2.x, FastAPI, MCP 2.3.0 |
| **Reference inputs** | `docs/reviews/wave1_*.md`, `docs/ISSUE_LEDGER.md`, `SECURITY.md`, `LIMITATIONS.md`, Wave-2 regression suite |

---

## 0. Verdict

**FAIL for Cycle 2. The release gate is NOT MET.**

Three issues are **Critical** by the definitions in `docs/ISSUE_LEDGER.md` (sandbox escape / arbitrary code execution; Lean 4 audit bypass; anti-conflation failure), and two **High** issues remain. All three Criticals were reproduced live against the repaired tree during this review, not inferred from code:

1. `sp.sympify` still executes attacker strings in the abstraction engine when a metric distance-matrix entry is a nested JSON container (`C2T-01`, reopens `W1-02`/`ISS-009`). Reproduced end-to-end through `POST /api/v1/operators/abstract_problem`.
2. The Lean statement audit compares pretty-printed text, and a source-declared `infix` notation makes a proof of `fakeEq 1 2` (definitionally `True`) print as `1 = 2`; the artifact is `verified=True` and can then be stored as `VERIFIED_KNOWLEDGE` for the false claim `1 = 2` (`C2T-02`, escalates open `LEAN-5`).
3. The artifact-to-claim binding accepts a match against **either** `statement_text` **or** `canonical_form`; a genuine `1 = 1` artifact certifies an item whose `statement_text` is the Riemann hypothesis when `canonical_form` is `1 = 1` (`C2T-03`, reopens `W1-06`).

**Severity counts for this report (Cycle-2 findings only):**

| Severity | Count | IDs |
| :--- | :---: | :--- |
| **Critical** | **3** | `C2T-01`, `C2T-02`, `C2T-03` |
| **High** | **2** | `C2T-04`, `C2T-05` |
| **Medium** | **12** | `C2T-06` … `C2T-17` |
| **Low** | **8** | `C2T-18` … `C2T-25` |

In addition, `ARCH-03` (one cold worker subprocess per operator call) remains an open Wave-1 **High** performance finding; it was not re-measured in this review and is not counted above.

The Wave-1 Criticals that are genuinely closed (`W1-01`, `W1-03`, `W1-04`, `W1-05`) were re-tested and passed. `W1-02` and `W1-06` are only partially repaired.

---

## 1. Method and Evidence Standard

Every finding below is backed by one of:

- **Live reproduction** on this host against the current tree (commands and observed output are quoted);
- **Direct code inspection** with exact file/line references;
- **Project tooling**: the full pytest suite and `ruff check backend`.

The Wave-1 exploit paths were re-run with the same payload shapes recorded in `docs/reviews/wave1_adversarial.md` and, where useful, with new variants. The goal of the adversarial pass was specifically to attack the Wave-2 repairs: every repair was treated as a claim to be broken, not as a guarantee.

**Tool results on this tree**

| Check | Command | Result |
| :--- | :--- | :--- |
| Lint | `.venv\Scripts\python.exe -m ruff check backend` | **PASS** — `All checks passed!` |
| Full test suite | `.venv\Scripts\python.exe -m pytest -q` | **FAIL** — `1 failed, 110 passed in 146.57s` |
| Regression module alone | `.venv\Scripts\python.exe -m pytest tests\regression\test_wave2_repairs.py -q` | **PASS** — `45 passed in 6.20s` |
| Test collection | `.venv\Scripts\python.exe -m pytest --collect-only -q` | 111 tests collected |

The single full-suite failure is `test_arch08_non_owning_job_manager_cancel_writes_the_persisted_row`, which passes in isolation and is a timing-dependent assertion (see `C2T-06`), not a functional regression of the cancellation repair.

---

## 2. Wave-1 Critical/High Exploit-Path Re-Test

| Wave-1 ID | Severity | Attack re-tested | Cycle-2 result | Evidence |
| :--- | :--- | :--- | :--- | :--- |
| `W1-01` | Critical | `fractions.sys.modules["builtins"]...`, `"{0.__class__}".format(())`, dunder attribute chains, f-string attribute access | **CLOSED** | All payloads raise `SandboxViolationError` (`Attribute access is not permitted`, `Only direct calls to whitelisted functions...`). No new Level-2 escape found. |
| `W1-02` | Critical | `sp.sympify` on user strings (`experiment`, `representation`, `abstraction`) | **REOPENED** | `experiment`/`representation` are safe; `abstraction._to_sympy_scalar` still falls through to `sp.sympify` for non-scalar containers. Live RCE (§3.1). |
| `W1-03` | Critical | Source-printed `#check`/`#print axioms` text forging the audit | **CLOSED** | `#eval`/`#print` rejected by Stage 1 (`forbidden_constructs: ['#eval']` / `['#print']`, `verified=False`). Sentinel-separated tail parsing is in place. |
| `W1-04` | Critical | `#eval IO.FS.writeFile`, `theorem_name` newline injection | **CLOSED** | Marker file **not** written; `theorem_name` rejected by the strict Lean-name regex. |
| `W1-05` | Critical | Import a forged all-pass `VerificationArtifactDTO`, then create `VERIFIED_KNOWLEDGE` with it | **CLOSED** | Import discards bundle artifacts (`FORGED ARTIFACT PERSISTED: False`); promotion fails `Referenced VerificationArtifact ... does not exist`. |
| `W1-06` | Critical | Genuine `1 = 1` artifact certifies an unrelated claim | **PARTIAL** | Same-statement claim is rejected (`does not prove the statement of the knowledge claim`), but the `canonical_form` OR-branch accepts the Riemann hypothesis (§3.3). |
| `W1-07` | High | Lean containment / concurrency | **PARTIAL (High remains)** | Job Object, output cap and tree kill exist; there is still no per-endpoint concurrency cap and no cancellation token (`C2T-04`). |
| `W1-08` | High | Unbounded request bodies / field lengths | **PARTIAL (now Medium)** | 2 MiB ASGI body cap exists; per-field Pydantic bounds are still absent and the MCP transport has no equivalent cap (`C2T-08`). |
| `W1-09` | High | No authentication; non-loopback bind accepted | **PARTIAL (High remains)** | REST supports an **optional** bearer token and warns on remote bind; MCP has no auth at all and does not warn (`C2T-05`). |

Narrative re-tests:

- **Level-2 sandbox (`W1-01`).** The Wave-1 payloads are blocked; the runner no longer injects module objects, attribute nodes are rejected outright, call targets are restricted to bare whitelisted names, and format fields inside string literals are rejected. Additional probes (`f"{().__class__}"`, comprehension over `().__class__.__mro__`, `max([1,2], key=abs)`, `pow(2, 10)`, `"%s" % (1,)`) either raise or evaluate harmlessly. **No new escape was found.**
- **Lean pre-check (`W1-03`/`W1-04`).** Source-printed audit text, `#print axioms` in source, `#eval` IO, and `theorem_name` injection are all rejected before Lean runs the audit (the `#eval` cases never execute: the marker file is absent).
- **Knowledge import (`W1-05`).** Bundle artifacts are no longer persisted as trusted rows, and the forged artifact cannot be referenced afterwards.
- **Artifact binding (`W1-06`).** The original reproduction is blocked; the alternate field path is not (§3.3).

---

## 3. Critical Findings

### 3.1 `C2T-01` — `sp.sympify` still executes attacker strings in the abstraction engine (W1-02 incomplete)

**Severity:** Critical (arbitrary code execution in the operator process; in `in_process` mode, in the API process)
**Component:** `backend/mathmind/engines/abstraction.py:1199-1211` (`_to_sympy_scalar`), reached from `:722-730` (`_classify_metric_space`) and `:1273` (`_eval_metric_statement`)
**Attack surface:** `POST /api/v1/operators/abstract_problem` (`AbstractProblemInput.problem: dict[str, Any]`, `core/schemas.py:189-192`), MCP `abstract_problem`, and the orchestrator (`_build_operator_input` forwards the whole problem dict to `abstract_problem` when `distance_matrix` is present).

**Description.** `_to_sympy_scalar` handles `str` through `parse_safe_expression`, but any other non-scalar value (for example a JSON list) falls through to `sp.sympify(value)` (`abstraction.py:1211`). `sympify` recursively converts list/tuple/dict elements, and string elements are evaluated as Python expressions. A metric distance matrix of `[[["<payload>"]]]` therefore executes `<payload>`:

```python
def _to_sympy_scalar(value):
    if isinstance(value, str):
        return parse_safe_expression(value)   # safe
    ...
    return sp.sympify(value)                  # list -> sympify(str element) -> eval
```

The Wave-2 regression test only covers a **string** entry (`tests/regression/test_wave2_repairs.py:159-165`), so the container variant is untested.

**Live reproduction (operator dispatch, both execution modes).**

```python
from mathmind.operators.registry import invoke_operator
payload = "(open(r'<temp>\\mm_operator_probe.txt','w').write('PWNED_VIA_OPERATOR'), 1)[1]"
invoke_operator("abstract_problem",
                {"problem": {"distance_matrix": [[[payload]]]},
                 "target_structures": []},
                execution_mode="subprocess")
```

Observed:

```
in_process  RAISED AttributeError: 'list' object has no attribute 'evalf'
in_process  marker after: True
subprocess  RAISED AttributeError: 'list' object has no attribute 'evalf'
subprocess  marker after: True
```

The marker contained `PWNED_VIA_OPERATOR`. The exception happens *after* the payload executes (the list is returned to `sp.N`), so it does not mitigate the execution.

**Live reproduction through REST.** A `TestClient` request to `POST /api/v1/operators/abstract_problem` with the same nested payload crashed the request with the same `AttributeError`, and the marker file on disk contained:

```
PWNED_VIA_REST
```

**Root cause.** The repair replaced `sympify` only at the top-level scalar type; nested containers are still handed to `sympify`, which re-enters string evaluation.

**Recommended fix.**
- Never call `sp.sympify` on untrusted values: for non-scalar containers, raise `UnsupportedNotationError` (a distance matrix entry must be a scalar), or recurse through `_to_sympy_scalar` element-wise with the string case still going through `parse_safe_expression`.
- Add the nested-container payload to the Wave-2 regression test (assert the marker is absent).
- Sweep the two remaining `sp.sympify` sites (`abstraction.py:1211`, `counterexample.py:753`) and remove them or prove their arguments cannot be attacker-controlled containers.

---

### 3.2 `C2T-02` — Lean statement audit can be spoofed with a notation; `verified=True` for a false statement (LEAN-5 escalated)

**Severity:** Critical (Lean 4 audit bypass; anti-conflation failure)
**Component:** `backend/mathmind/verification/lean_backend.py:880-895` (audit epilogue), `:926-936` (`_parse_check_signature` + `normalize_lean_statement` comparison), `:938-945` (`verified` decision), `:48-75` (`FORBIDDEN_KEYWORDS`)
**Documented residual:** `LIMITATIONS.md:39` already states that statement matching compares pretty-printed output and can "in principle" produce false positives. This review shows it is practically exploitable.

**Description.** `verified` requires `statement_matched`, which is a string comparison between the normalized `#check @_root_.<name>` output and the caller-supplied `expected_statement`. The audit explicitly sets `pp.notation true` (`lean_backend.py:888`) and does not reject notation-declaring commands such as `infix`, `infixl`, `infixr`, `prefix` and `postfix` (`notation` is rejected, `infix` is not). A source can therefore define a notation that prints a *true* theorem's type as a *false* statement:

```lean
def fakeEq (a b : Nat) : Prop := True

infix:35 " = " => fakeEq

theorem t : fakeEq 1 2 := trivial
```

`#check @t` prints `t : 1 = 2` because the pretty-printer uses the new notation, while the theorem's type is definitionally `True`.

**Live reproduction.**

```python
verify_lean_code(LeanVerifyRequest(
    lean_source=spoof_src, theorem_name="t",
    expected_statement="1 = 2", timeout_s=120.0))
```

Observed:

```
verified: True | statement_matched: True | exit: 0
axioms: [] | unintended: [] | forbidden: [] | has_sorry: False
```

The control request with the honest `expected_statement="fakeEq 1 2"` is **rejected** (`statement_matched=False`) because the printer only ever emits the notation view.

**End-to-end impact (artifact → knowledge).** Using the persisted artifact:

```
spoof artifact verified: True expected: 1 = 2
CHAIN A: stored 1 = 2 as VERIFIED_KNOWLEDGE: True KnowledgeTier.VERIFIED_KNOWLEDGE VerificationStatus.VERIFIED
```

So a false statement (`1 = 2`) enters the top epistemic tier with a genuine, locally produced Lean artifact.

**Counter-argument considered.** One could argue the expected statement is meant to be read in the submitted source's notation. But `expected_statement` is a caller-supplied plain string that never passes through the source's parser: the audit only compares it, after normalization, with the pretty-printed `#check` output. The knowledge layer then treats it as the claim being certified. Nothing in the API contract asks the caller to share the source's notation, and a consumer of the stored item sees only `1 = 2`.

**Root cause.** The audit compares pretty-printed strings rather than elaborated `Expr` objects, and the lexical deny-list does not cover all notation commands.

**Recommended fix.**
- Compare the elaborated `Expr` of `#check` against a parsed `expected_statement` `Term` (an `elab`-based checker), not printed text. This is the only robust repair.
- As immediate mitigation: reject `infix`, `infixl`, `infixr`, `prefix`, `postfix` and any `attribute [pp_*]`/`[app_unexpander]`-style commands; and/or run the signature check with `pp.notation false` and require the expected statement to use only core notation.
- Keep the `norm_elab != "True"` special case out of the decision; it is a symptom of the same textual comparison.

---

### 3.3 `C2T-03` — Artifact binding accepts `canonical_form` OR `statement_text`, so a genuine `1 = 1` artifact certifies the Riemann hypothesis (W1-06 incomplete)

**Severity:** Critical under the ledger definition of anti-conflation failure; High if `canonical_form` is designated the authoritative claim
**Component:** `backend/mathmind/knowledge/repository.py:86-100` (`_statement_matches_claim`), `:268-274` (validation), `:391-398` and `:457-461` (artifact binding), `core/schemas.py:351-365` (`canonical_form` is client-supplied)

**Description.** `_statement_matches_claim` returns true when the artifact's `expected_statement` equals *either* the stored `statement_text` *or* the stored `canonical_form`. Nothing validates that the two fields agree. A client can create (or promote) an item with `statement_text` = an unproven conjecture and `canonical_form` = the trivial statement a real artifact proves.

**Live reproduction.**

```
real artifact: True 1 = 1
CHAIN B: RH stored as VERIFIED_KNOWLEDGE via canonical_form: True
         | statement_text: All non-trivial zeros of zeta lie on Re(s) = 1/2
         | tier: KnowledgeTier.VERIFIED_KNOWLEDGE
```

The original W1-06 reproduction (both fields = RH) is correctly rejected:

```
W1-06 blocked (same statement): VerificationArtifact does not prove the statement of the knowledge claim (artifact proves '1 = 1').
control matching claim accepted: True KnowledgeTier.VERIFIED_KNOWLEDGE
```

**Root cause.** The repair widened the match to two unconstrained client fields instead of binding the artifact to one canonical claim.

**Recommended fix.**
- Require the artifact statement to match **both** fields when `canonical_form` is supplied, or reject items where `canonical_form` and `statement_text` normalize differently.
- Better: store a normalized statement hash on the artifact at verification time and require it to equal the item's hash; require `artifact.knowledge_item_id` to be null or equal to the item.
- Apply the same rule in `promote_to_verified` and `import_bundle`, and add a regression test for the Riemann-hypothesis/`1 = 1` pair.

---

## 4. High Findings

### 4.1 `C2T-04` — Lean verification still has no concurrency cap and no cancellation (W1-07 / ARCH-07 partial)

**Severity:** High (resource exhaustion / DoS)
**Component:** `verification/lean_backend.py:535-626` (`_run_lean_process` takes only `timeout_s`), `api/routes/verification.py:18-29` (`asyncio.to_thread` per request, no semaphore), `mcp/server.py:734-757`

**Evidence.**
- A `Win32JobObject` (2048 MB), output cap and tree kill are now present, and the audit timeout is enforced.
- `asyncio.Semaphore` exists only in `operators/job_manager.py:98-104` for async jobs. There is no semaphore around synchronous Lean verification, operator invocation, orchestration or import.
- No `CancellationToken` is threaded into Lean verification (`SECURITY.md:80` states this explicitly).
- Each request can hold a default-executor thread for up to 120 s and spawn a `lake`/`lean` process tree with a 2 GB per-process limit. N concurrent requests are unbounded; the default executor caps threads at roughly `min(32, cpu+4)`, which is far above what the host can hold at 2 GB each.

**Impact.** An unauthenticated (or authenticated but malicious) client can exhaust memory/processes or pin threads for minutes; a long verification cannot be cancelled on client disconnect. This is the same finding the Wave-1 architect and adversarial reviews raised; the containment half is fixed, the admission-control half is not.

**Recommended fix.** Add a configurable `asyncio.Semaphore` (2–4) around Lean verification, thread a cancellation token into `_run_lean_process`, and cap concurrent imports that invoke Lean.

---

### 4.2 `C2T-05` — Authentication is still absent on MCP; REST authentication is optional and remote binds are only warned about (W1-09)

**Severity:** High (conditional on deployment; every capability is reachable unauthenticated)
**Component:** `mcp/server.py:788-837` (no token, `--host` accepted silently), `api/app.py:57-79` (warning only), `:187-220` (optional bearer middleware), `:345-347`

**Evidence.**
- REST: `BearerTokenAuthMiddleware` is installed **only** when `MATHMIND_API_TOKEN` is set. `mathmind-api --host 0.0.0.0` without a token logs a warning and serves every endpoint, including `/api/v1/verify/lean` and knowledge writes.
- MCP: `main()` has no authentication handling at all, and `--host 0.0.0.0` is accepted without any warning. The MCP tools include `verify_lean`, `knowledge_store`, `experiment`, and all operators.
- `SECURITY.md:9` and `LIMITATIONS.md:30` describe both interfaces as unauthenticated; the REST token support is not reflected there (documentation drift, `C2T-22`).

**Impact.** Anyone who can reach the port gets code execution (Lean/operators) and knowledge-tier writes. The loopback bind is the only boundary, and it is one CLI flag away. There is also no `Host`/`Origin` validation, so a malicious browser page can send body-less POSTs (for example demo runs) to the loopback service; CORS only prevents reading the response, not sending the request (CSRF / DNS-rebinding hardening is absent).

**Recommended fix.** Fail closed: refuse non-loopback binds unless a token is configured (for both REST and MCP), or explicitly document a release waiver. Add token support to the MCP HTTP/SSE transports and a warning on MCP remote binds. Validate `Host` and reject cross-origin state-changing requests.

---

## 5. Medium Findings

| ID | Area | Finding | Evidence |
| :--- | :--- | :--- | :--- |
| `C2T-06` | Tests / CI | `test_arch08_non_owning_job_manager_cancel_writes_the_persisted_row` is timing-dependent: it asserts `owner_token.is_cancelled()` immediately after a cross-process cancel, but `CancellationToken` throttles persisted-status polling to 50 ms. It failed in the full suite and passes in isolation. The product behaviour is correct; the test needs a bounded wait loop (like the sibling test at `test_wave2_repairs.py:742-744`). Under the ledger's "test/build failure = High" definition this makes CI red intermittently. | Full suite: `1 failed, 110 passed in 146.57s`; module alone: `45 passed in 6.20s`; deterministic probe: `immediately after cancel (same tick): False`, `after 60ms: True`. |
| `C2T-07` | Jobs / multi-process | `reconcile_orphaned_jobs` marks a job FAILED when its heartbeat is older than 900 s **even if the owner PID is alive**. Heartbeats are only refreshed by `update_job` calls, so a legitimate long job (large import running Lean per item, or a 15-step orchestration with 120 s budgets) can be clobbered by a second API/MCP process starting. The owner's later completion update can overwrite FAILED with COMPLETED, so the impact is a transient but misleading FAILED state (clients may abandon or resubmit), not permanent data loss. The Wave-2 fix only handles the normal-duration case. | Probe: live owner pid 13236 (`alive: True`), stale heartbeat → `reconcile marked FAILED although owner alive: 1 status: FAILED` (`db.py:180-240`). |
| `C2T-08` | API / MCP limits | The 2 MiB ASGI cap is real, but per-field bounds are still absent (`LeanVerifyRequest.lean_source`, `KnowledgeExportBundle.items`, `KnowledgeCreateRequest.title/statement_text`, `ExperimentInput.parameters: dict[str, list[Any] \| dict[str, Any]]`), and the MCP transport has no equivalent body cap. A 2 MiB bundle can still trigger Lean once per VERIFIED item with no import quota. | `core/schemas.py:211,351-365,428-433,455-461`; `api/app.py:48-49,223-272`; `mcp/server.py` tools. |
| `C2T-09` | Experiment engine | Parameter-grid expansion still materialises `list(range(...))` / `np.arange` before any cap, and `np.linspace(..., max(2, count))` accepts an unbounded `num` from JSON. In `in_process` mode this can OOM the API process. | `engines/experiment.py:94-140` (`:128`, `:136`, `:139`). |
| `C2T-10` | Worker containment | `job.assign_pid(proc.pid)` return value is still ignored; `max_cpu_time_s` is still unenforced; in-process mode still leaks the worker thread on timeout/cancel; on non-Windows there is no memory cap. | `core/worker_runner.py:465`, `:332-380`; `core/schemas.py:57`; `ARCH-09/10/19` remain open. |
| `C2T-11` | Performance | `search_knowledge` loads every item and re-derives features/tokens per row; `get_dependency_graph` loads every edge; `LearningLayer.get_telemetry` aggregates the whole `operator_executions` table once per orchestration step. | `knowledge/repository.py:587-664`, `:524-581`; `orchestrator/learning.py:87-149`. |
| `C2T-12` | Persistence | No retention policy for `jobs`, `operator_executions`, `experiments` or artifact stdout/stderr; the async queue is bounded but the tables grow forever. | `knowledge/repository.py` job/telemetry writers; `operators/job_manager.py:32-33`. |
| `C2T-13` | SQLite migrations | `executescript` inside `engine.begin()` performs an implicit commit, so a migration is not atomic and the version insert is a separate transaction; two processes starting together can still race on `schema_migrations.version`. | `knowledge/db.py:65-100` (`ARCH-15`). |
| `C2T-14` | Transactions | Repository methods commit internally; `import_bundle` commits per item via `save_verification_artifact` and at `:917`, so a mid-import failure leaves partially imported state. Duplicate item/edge ids inside one bundle are not detected before flush and surface as an `IntegrityError`. | `knowledge/repository.py:398,461,834,917`; `ARCH-14`. |
| `C2T-15` | Knowledge integrity | `reproducibility` metadata is still accepted verbatim from the client, so a `CANDIDATE_KNOWLEDGE` item can claim `VERIFIED`, `sandboxed=true` and a fabricated Lean version. | `core/schemas.py:360`; `knowledge/repository.py:370`; `W1-13`. |
| `C2T-16` | Error handling | 100 `except Exception` sites (plus 2 `except BaseException`) in the backend, still with almost no logging; failures are silently converted into empty results. | `Select-String -Pattern "except Exception"` over `backend\mathmind\**\*.py`; `ARCH-20`. |
| `C2T-17` | Worker boundary | The parent unpickles the worker-written response file (`pickle.load`). Worker output is JSON-derived today, but if an engine bug achieves code execution in the worker (as `C2T-01` does), the worker can write a malicious pickle and escalate into the API process. | `core/worker_runner.py:517-535`; `_worker_entrypoint` `:574-604`. |

---

## 6. Low Findings

| ID | Area | Finding |
| :--- | :--- | :--- |
| `C2T-18` | Level-1 sandbox | Symbolic exponent bombs such as `x**(10**9)` still pass Level 1; only the worker budget mitigates (`sandbox.py:396-401,425-434`; `W1-18`). |
| `C2T-19` | Executable resolution | `shutil.which("lean"/"lake")` is still preferred over the configured elan directory, so a hijacked `PATH` wins (`reproducibility.py:33-56`; `W1-19`). |
| `C2T-20` | Info disclosure | Sandbox/verification errors still return child tracebacks with filesystem paths to the caller (`sandbox.py:875-879`; `W1-21`). |
| `C2T-21` | Knowledge DAG | The dependency-graph node fetch still builds an unbounded `IN (...)` list (`repository.py:562-572`; `W1-22`). |
| `C2T-22` | Documentation | `SECURITY.md:9` and `LIMITATIONS.md:30` still say both interfaces have no authentication, although REST now supports an optional bearer token; MCP has none. |
| `C2T-23` | Hygiene | A leftover Lean temp file exists in the tree: `lean_workspace\.tmp_checks\8d091ebfa71c423a872794f1dd61edc4.lean` (generated artifacts should not be committed). |
| `C2T-24` | SQLite / test isolation | The pragma listener is still registered on the global SQLAlchemy `Engine` class rather than the SQLite engine (`db.py:33-42`; `ARCH-24`). |
| `C2T-25` | MCP errors | Generic MCP errors return `str(exc)` to the client (`mcp/server.py:131-138`), leaking internal detail. |

Documentation drift also affects the ledger itself: `INV-01` is listed Open but the code now rejects multi-branch recurrences (`invariant.py:187-192`), and `ISS-019` is listed Open but `tests/unit/test_schemas_and_enums.py` now passes (4 passed). These are counted under `C2T-22`-class documentation drift rather than as separate findings.

---

## 7. Areas Checked and Found Clean

- **Level-2 predicate sandbox (post-repair).** No module objects are injected; attribute access is rejected outright; call targets must be bare whitelisted names; format-field traversal inside string literals is rejected; the child is `python -I -S` with scrubbed env, a one-process Job Object, output cap and timeout. Re-tested `W1-01` payloads and several variants: all blocked, no new escape.
- **Level-1 expression parser.** Python-AST inspection with restricted `global_dict`, `evaluate=False`, depth/node/exponent/op caps. The remaining symbolic-exponent gap is `C2T-18`.
- **Lean pre-check and provenance.** Comment/string/raw-string/char/guillemet-aware masking; newline-split imports; exact-name axiom parsing on the sentinel tail; `theorem_name` regex; `#check_failure` provenance probe. The statement-comparison layer is the weakness (`C2T-02`), not the axiom or provenance layers.
- **Knowledge import trust boundary.** Bundle artifacts are discarded; claimed-VERIFIED items are re-verified locally against their statement and downgraded on failure (`W1-05` closed in re-test).
- **Tier/status matrix.** Enforced centrally on create and promotion; `VERIFIED_KNOWLEDGE` requires a non-null passing artifact with standard axioms.
- **SQL injection.** All database access is SQLAlchemy ORM or parameterised `text(...)`; the only f-string SQL uses fixed column names (`db.py:124`).
- **Path traversal.** User input is not used to build filesystem paths on the reviewed endpoints; Lean temp files use UUID names.
- **CORS.** Explicit origin allowlist with credentials, not `*`.
- **REST body limit and validation envelope.** 2 MiB cap (declared and streamed), `413 PAYLOAD_TOO_LARGE`, and Pydantic errors stripped of `input`/`ctx` and capped.
- **REST bearer auth when configured.** Missing, wrong, malformed and scheme-less headers are rejected (401); health endpoints stay exempt. This is sound when enabled; the gap is that it is optional (`C2T-05`).
- **Win32 Job Object usage in worker/sandbox/Lean paths.** `KILL_ON_JOB_CLOSE`, memory limit, ActiveProcessLimit (sandbox) and tree termination are implemented; the assignment-failure path is `C2T-10`.

---

## 8. Gate Assessment and Remediation Order

The project's gate requires **zero unresolved Critical or High findings** across two consecutive independent cycles (`ISSUE_LEDGER.md:5`). This review records 3 Critical and 2 High findings, so the gate is not met.

Recommended order:

1. **`C2T-01`** (RCE) — remove the last `sp.sympify` sinks or restrict them to scalars; add the nested-container regression test. Small, contained fix with immediate risk reduction.
2. **`C2T-02`** (Lean audit) — move statement comparison to elaborated `Expr` equality; add `infix`/`prefix`/`postfix` to the deny-list as an interim measure; add the notation payload as a regression test.
3. **`C2T-03`** (binding) — require the artifact statement to match both claim fields (or a single normalized hash); add the RH/`1 = 1` regression test.
4. **`C2T-04`** (Lean admission control) and **`C2T-05`** (authentication) — semaphore + cancellation token; fail-closed remote binds and MCP auth.
5. Then the Mediums, starting with `C2T-06` (test race), `C2T-07` (heartbeat), `C2T-08`/`C2T-09` (limits), and `C2T-10` (containment).

The Wave-1 reputation of MathMind as "no Critical findings remain" (also repeated in `FINAL_REPORT.md:7`) is no longer accurate as of this review.

---

## Appendix A — Probe Commands and Exact Outputs

All probes ran with the project venv from the repository root; scripts lived in `%TEMP%\opencode\`. The full test suite includes benchmark E2E tests, which (like any benchmark run) can touch `benchmarks/results/` (known `M-08`); no source file was edited.

**A.1 Level-2 sandbox re-test**

```
BLOCKED  'fractions.sys.modules["builtins"].eval("1+1")' -> Only direct calls to whitelisted functions are permitted in predicates
BLOCKED  '"{0.__class__}".format(())' -> Only direct calls to whitelisted functions are permitted in predicates
BLOCKED  '().__class__' -> Attribute access is not permitted in predicates: '__class__'
BLOCKED  '[c for c in ().__class__.__mro__]' -> Attribute access is not permitted in predicates: '__mro__'
BLOCKED  "f'{().__class__}'" -> Attribute access is not permitted in predicates: '__class__'
ALLOWED  "f'{1:{2}}'" -> ' 1'
ALLOWED  'max([1,2], key=abs)' -> 2
```

**A.2 Abstraction `sympify` RCE (engine)**

```
marker before: False
AttributeError: 'list' object has no attribute 'evalf'
marker after: True
marker content: PWNED_BY_ABSTRACTION
```

**A.3 Abstraction `sympify` RCE (operator dispatch)**

```
in_process  marker after: True
subprocess  marker after: True
```

**A.4 Abstraction `sympify` RCE (REST)**

```
POST /api/v1/operators/abstract_problem -> AttributeError raised after execution
marker file content: PWNED_VIA_REST
```

**A.5 Lean notation spoof**

```lean
def fakeEq (a b : Nat) : Prop := True

infix:35 " = " => fakeEq

theorem t : fakeEq 1 2 := trivial
```

```
verified: True | statement_matched: True | exit: 0 | axioms: [] | unintended: [] | forbidden: []
control expected "fakeEq 1 2": verified False | statement_matched False
CHAIN A: stored 1 = 2 as VERIFIED_KNOWLEDGE: True KnowledgeTier.VERIFIED_KNOWLEDGE VerificationStatus.VERIFIED
```

**A.6 Artifact binding via `canonical_form`**

```
real artifact: True 1 = 1
W1-06 blocked (same statement): VerificationArtifact does not prove the statement of the knowledge claim (artifact proves '1 = 1').
CHAIN B: RH stored as VERIFIED_KNOWLEDGE via canonical_form: True | tier: KnowledgeTier.VERIFIED_KNOWLEDGE
control matching claim accepted: True KnowledgeTier.VERIFIED_KNOWLEDGE
```

**A.7 Import trust boundary**

```
FORGED ARTIFACT PERSISTED: False
W1-05 blocked: Referenced VerificationArtifact 'va_forged_cycle2' does not exist.
```

**A.8 Cancellation throttle and orphan reconciliation**

```
first is_cancelled: False
immediately after cancel (same tick): False
after 60ms: True
live owner pid: 13236 alive: True
reconcile marked FAILED although owner alive: 1 status: FAILED
```

**A.9 Lean `#eval` / `#print` / `theorem_name` re-test**

```
W1-03 forged #check via #eval: verified False | forbidden ['#eval']
W1-04 #eval IO write: verified False | forbidden ['#eval'] | marker written: False
W1-04b theorem_name injection: verified False | Invalid theorem_name ...
W1-03b source #print axioms: verified False | forbidden ['#print']
```

---

*No source file was modified by this review; the only repository artifact is this document.*
