# Wave 22 S+ Audit - Agent 5: Architecture, Orchestrator & Security

**Auditor scope:** `mathmind-orchestrator`, `mathmind-core`, `mathmind-knowledge`, the
Lean verification gate, and cross-cutting S+ readiness (launcher, CI, plugin, docs).

**Verdict: NOT S+ READY.** One CRITICAL sandbox escape in the Lean verification gate,
ten HIGH findings (budget/cancellation bypasses, an unsound equivalence side condition,
an unbounded-memory evaluation path, a trust hole in knowledge import, a broken default
Lean workspace path, and three CI/launch gaps), plus the Medium/Low backlog below.

---

## 0. Snapshot, method and limits

- **Baseline:** `HEAD` = `80441c6` (`fix(rust,lean): sync output_exceeded flag after joining pipe drainers`, 2026-12-20).
- **Concurrency caveat:** while this audit ran, another session modified the working
  tree (`git status` showed 24 modified files under `mathmind-engines`,
  `mathmind-lean` and `mathmind-mcp`, plus untracked files; the files inspected had
  mtimes around 14:57 local).
  The three crates assigned to this auditor (`mathmind-orchestrator`,
  `mathmind-core`, `mathmind-knowledge`) are **unmodified** and were audited as-is.
  Findings in `mathmind-lean`/`mathmind-mcp`/CI are pinned to HEAD or to the shipped
  release binary and are labelled accordingly; in-flight edits were not treated as
  the audit target.
- **What was executed:** the release MCP binary (`rust/target/release/mathmind-mcp.exe`,
  built 2026-12-20 13:08) was driven over stdio for live reproductions; Lean 4.37.1
  (host default; the workspace pins `v4.38.0-rc2`) was run directly on isolated temp files; `claude plugin validate .`; `cargo fmt
  --check` (HEAD is rustfmt-clean; the concurrent working tree was not audited for
  formatting); `cargo metadata --locked`; `uv run ruff check .`;
  `uv run pytest tests/ --collect-only -q` (173 collected) and the full Python suite
  (**173 passed in 404.62 s**, independently re-run by this audit).
- **What could not be executed:** the Rust test suite. This shell has no MSVC
  linker/Windows SDK (`error: linker link.exe not found`), so `cargo test`/`cargo clippy`
  could not run here. Rust findings are therefore static-analysis findings against
  exact source lines, except where the shipped binary exercised the behaviour live.
- The Wave 20/21 review documents are not present in the repository
  (`docs/reviews/` stops at Wave 1 and Cycles 2-6), so "not covered in Wave 20 Reviewer 1"
  could not be diffed; the whole orchestrator crate was audited independently.

### Severity counts

| Severity | Count |
| :--- | ---: |
| CRITICAL | 1 |
| HIGH | 10 |
| MEDIUM | 26 |
| LOW | 22 |

### Requested-area checklist

| Requested area | Verdict | Findings |
| :--- | :--- | :--- |
| Orchestrator: epistemic leaks | **FAIL** | W22-O-03, O-05, O-06, O-10, O-20 |
| Orchestrator: UCB1 label fabrication | **PASS with residuals** - labels come from real SQLite rows, no invented priors; see residuals | W22-O-04, O-17, O-18 |
| Orchestrator: budget/cancellation bypasses | **FAIL** | W22-O-01, O-02, O-12 |
| Orchestrator: panics/unwrap/deadlocks | **PASS** - no `unwrap`/`expect`/`panic!` in non-test code of the three crates; all mutexes use poison recovery; no lock nesting found | - |
| Orchestrator: deduplication flaws | **FAIL (medium)** | W22-O-05, W22-K-08 |
| Orchestrator: operator input adaptation | **FAIL (low/medium)** | W22-O-09, O-13, O-14, O-16 |
| Orchestrator: Lean promotion gating | **FAIL (defence in depth)** | W22-O-06, O-07, W22-L-01 |
| Core: W20-17 side conditions | **FAIL** | W22-C-02 |
| Core: parser edge cases | **FAIL (medium/low)** | W22-C-03, C-04, C-05, C-07 |
| Core: sandbox escapes | **FAIL (resource exhaustion)** | W22-C-01, C-06 |
| Knowledge: constructor sealing/provenance | **FAIL (medium)** | W22-K-02, K-08, K-09 |
| Knowledge: SQL injection | **PASS** - every value is bound with `params!`/`params_from_iter`; dynamic SQL only interpolates constant column lists and generated `?` placeholders | - |
| Knowledge: path traversal | **PASS** - the DB path comes from CLI/env only, never from an MCP argument; bundles are in-memory JSON, not file paths | - |
| Knowledge: concurrency | **FAIL (medium)** | W22-K-03, K-04 |
| Knowledge: WAL checkpointing | **PASS with residual** - WAL is enabled and clean shutdown checkpoints (no `-wal`/`-shm` left after live runs); no explicit checkpoint policy | W22-K-10 |
| Knowledge: import/export safety | **FAIL (high)** | W22-K-01, K-07 |
| Cross-cutting: launcher cold start | **FAIL** | W22-X-03 |
| Cross-cutting: CI | **FAIL** | W22-X-01, X-02, X-04, X-05, X-07 |
| Cross-cutting: plugin manifest | **PASS with warnings** (`claude plugin validate .` -> Validation passed, 1 icon warning) | W22-X-09, X-10, X-11 |
| Cross-cutting: stale docs/unverified claims | **FAIL (low)** | W22-X-12, X-13, X-14 |

---

## 1. CRITICAL

### W22-L-01 - CRITICAL - Lean Stage-1 deny-list bypass: `#eval` hidden behind an adjacent token executes arbitrary code, and the artifact is returned VERIFIED

**Location:** `rust/crates/mathmind-lean/src/scanner.rs` at HEAD: `#eval` in `FORBIDDEN_KEYWORDS` (:30), `contains_keyword` left-boundary logic (:338-360), `hash_command_tags` (:407-431, boundary check at :411). The same logic is still present in the current working tree (`hash_command_tags` at :450-458).

**Evidence (live, end-to-end):**
1. Lean accepts a hash command immediately after a token with no whitespace:
   `def x := 1#eval IO.println "RAN_DIGIT"` prints `RAN_DIGIT` (exit 0). `x#eval ...` behaves the same.
2. The scanner misses it because `hash_command_tags` requires the character before `#` to be a non-word character (`before_ok`), and `contains_keyword("#eval")` applies the same left boundary; `1` and `x` are word characters.
3. Driving the shipped Rust verifier over stdio with
   ```json
   {"lean_source":"def x := 1#eval IO.FS.writeFile \"<temp>/marker.txt\" \"ARBITRARY_WRITE\"\ntheorem w22_write : True := trivial\n",
    "theorem_name":"w22_write","expected_statement":"True","timeout_s":120}
   ```
   returned `verified=True statement_matched=True exit=0 forbidden=[] has_sorry=False` and the marker file was created with content `ARBITRARY_WRITE`.
4. Control: the same source written as `1 #eval ...` (with a space) is rejected by the same binary (`verified=False`, `forbidden=["#eval"]`, nothing printed/executed). The adjacency, not a missing keyword, is the bypass.

**Impact:** Submitted Lean source is explicitly untrusted (`SECURITY.md:75`), and `SECURITY.md:85` names the Stage-1 deny-list as the enforcement boundary. With this bypass, any MCP client (including a prompt-injected agent) can run arbitrary IO as the host user through `verify_lean`/`verify_and_store`, and the same run can return a VERIFIED artifact and be stored in VERIFIED_KNOWLEDGE. Worse, code running before the audit epilogue can read the audit file, recover the per-run sentinels and print forged `#print axioms`/`#check` output, which the parsers would accept first (the parser takes the first sentinel occurrence). That forgery escalation is an analysis of the demonstrated primitive (arbitrary read/write/print in the verifier process), not a separately demonstrated end-to-end spoof; the escape nevertheless compromises the integrity assumptions of the entire 4-stage audit, not just process integrity.

**Fix:**
- After `strip_lean_comments` + `mask_lean_literals`, reject **any** remaining `#` in the submitted source (there is no legitimate need for a raw `#` in a theorem source; the audit appends its own hash commands). This closes `#eval`, `#reduce`, `#check`, `#print`, `#compile` regardless of adjacency.
- Match dangerous command keywords by Lean-like tokenization, not substring boundaries: `run_cmd`, `run_tac`, `elab`, `macro`, `initialize`, `builtin_initialize`, ... anywhere in the masked text.
- Replace exact attribute-token matching with a suffix/prefix-aware allowlist or an outright allowlist of accepted attributes (see W22-L-05).
- Add regression tests: `1#eval`, `x#eval`, `1run_cmd`, `@[builtin_term_elab]`, `@[init]`.

---

## 2. HIGH

### W22-L-02 - HIGH - Relative Lean workspace path makes `verify_lean` fail by default

**Location:** `rust/crates/mathmind-lean/src/process.rs` at HEAD: `run_lean_process` sets `.current_dir(cwd)` (:415) and `LeanToolchain::command_for` passes the source path verbatim (:680-695). `rust/crates/mathmind-lean/src/verify.rs` at HEAD builds the temp paths from the (possibly relative) workspace and runs with that workspace as cwd (:371, :399, :453, :510). `rust/crates/mathmind-mcp/src/runtime.rs:66-72` resolves the fallback workspace as the relative `PathBuf::from("lean_workspace")`.

**Evidence (live):** with the default relative workspace (`./lean_workspace` exists, `MATHMIND_LEAN_WORKSPACE` unset), `verify_lean` returned
`exit=1 ... no such file or directory (error code: 4058) file: lean_workspace\.tmp_checks\probe_....lean`.
The probe file was created at `<repo>/lean_workspace/.tmp_checks/...`, but Lean ran with cwd `lean_workspace` and was handed the path `lean_workspace\.tmp_checks\...`, i.e. `<repo>/lean_workspace/lean_workspace/...`. Setting `MATHMIND_LEAN_WORKSPACE` to the absolute workspace made the same request return `verified=True`.

**Impact:** The shipped plugin's `.mcp.json` does not set `MATHMIND_LEAN_WORKSPACE`, so Lean verification is broken out of the box on the normal layout. The Rust integration tests miss it because they use an absolute `CARGO_MANIFEST_DIR` path (`lean_verification.rs:14-16`).

**Fix:** At the start of `verify_lean_code_with_cancellation`, resolve `let workspace = std::path::absolute(&config.lean_workspace)?;` and use `workspace` for `tmp_dir`, `command_for`, and the child cwd. Alternatively make `run_lean_process` join a relative source path onto an absolute cwd before passing it. Add a regression test that runs with a relative workspace from a parent directory.

### W22-C-01 - HIGH - Unbounded memory in nested exponentiation (the "sandboxed" evaluator only bounds the exponent, not the result)

**Location:** `rust/crates/mathmind-core/src/expr.rs`: `evaluate_power` (:972-997) checks only `|exponent| <= MAX_EXPONENT_MAGNITUDE` (:988); `pow_rational` (:999-1013) materializes the exact result; `simplify_binary` Pow (:1312-1334) folds constants through the same path.

**Evidence (static, exact arithmetic):** `((2^1000)^1000)^1000` is accepted node by node. The inner power is `2^1_000_000` (~125 KB), the next is `2^1_000_000_000` (~125 MB), the third is `2^10^12` (~125 GB) before any cap applies. `BigRational` multiplication normalizes with `gcd` at every step, so this is both a memory and a CPU bomb. The input is ~25 characters and passes `MAX_AST_NODES`/`MAX_AST_DEPTH`; it is reachable through `analyze_structure(compare_with=...)`, `experiment`, and any caller of `Expr::evaluate*`.

**Impact:** OOM/abort (not catchable by the MCP's `catch_unwind`) from a tiny untrusted input. `max_memory_mb` is never enforced (W22-O-02).

**Same class elsewhere:** `differentiate` (`expr.rs:1437-1540`) has no node budget either; the quotient and general-power rules duplicate their operands, so a deeply nested division such as `((x+1)/(x+2))` repeated ~200 times can grow exponentially before any bound applies. `simplify` folds constants through `pow_rational` as well.

**Fix:** Before computing, estimate the result size: `bit_length(base) * exponent` (and denominator similarly) and reject above a configurable cap (e.g. 1e6 bits) with `SANDBOX_VIOLATION`; thread the `ResourceBudget` memory limit into evaluation, or at minimum cap `BigInt` bit length per node. Give `differentiate` a node budget like `expand_with_budget`. Add tests with `((2^1000)^1000)^1000` and a deeply nested quotient expecting a clean error, not allocation.

### W22-C-02 - HIGH - `simplify` applies `x / x = 1` without the non-zero side condition; the equivalence checker then certifies it

**Location:** `rust/crates/mathmind-core/src/expr.rs:1308-1310` (`if lhs == rhs && !is_zero(&lhs) { return Expr::int(1); }` - `is_zero` is syntactic only). `rust/crates/mathmind-engines/src/structure.rs:933-951` marks `simplify(lhs - rhs) == 0` as a confirmed symbolic equivalence. The unit test `simplifies_identities_and_constants` asserts `x / x -> 1` (`expr.rs:2736`).

**Evidence (live):** `analyze_structure(expression="x/x", compare_with="1")` returned `verification_status=CANDIDATE`, `canonical_form=1`, evidence `{"kind":"symbolic_equivalence","description":"Symbolic simplification confirmed simplify(lhs - rhs) == 0 ...","symbolic_check":true,"numerical_trials":8}`. In Lean's total field semantics `x/x` is `0` at `x = 0`, so `x/x = 1` is false there. The 8 trial points (`TEST_VALUES`) never include 0.

**Impact:** A false equivalence is reported as symbolically confirmed (still CANDIDATE, not VERIFIED, so it cannot directly mint a Lean-backed claim - but it feeds lemma generation, `formalizable_lean` skeletons and residual-difference candidates, and it is exactly the W20-17 side-condition class). This is a mathematical-soundness defect in the named "guarded symbolic equivalence" contract.

**Fix:** Track side conditions in simplification (denominator != 0) and either refuse `x/x -> 1` unless non-zero is known, or return a conditional form carrying `x != 0` in `holding_conditions`. In `check_symbolic_equivalence`, include 0 (and near-pole points) in the trial set and treat "one side defined, the other undefined" as a refutation. Update the `expr.rs:2736` test to the conditional expectation.

### W22-O-01 - HIGH - Lean verification ignores the remaining wall budget across candidates

**Location:** `rust/crates/mathmind-orchestrator/src/engine.rs:1009-1100` (`verify_result_candidates`). `remaining_s` is a parameter, checked once per candidate (:1022) and used unchanged as the per-candidate timeout (:1051); it is never decremented by elapsed time.

**Evidence (static):** For N formalizable candidates and `lean_timeout_s = 30`, each candidate gets `min(remaining_at_call, 30)` seconds for the audit stage, and each Lean audit internally runs up to three Lean processes (probe, audit, clean - W22-L-06). A 15 s orchestration with 20 candidates can therefore spend up to 20 x 30 s x 3 = 1800 s in verification, and the budget is not consulted again until the next loop iteration (which may never come if this is the last step).

**Impact:** The documented wall-time budget does not bound orchestration; a client that asked for 15 s can be held for tens of minutes. Cancellation is also not passed here (W22-O-12).

**Fix:** Create a deadline (`Instant`) from `remaining_s`, recompute `remaining` inside the loop before each candidate, pass `min(deadline - now, lean_timeout_s)` and stop with a limitation when `<= 0.5`. Thread the cancellation token into the verifier at the same time.

### W22-O-02 - HIGH - The `ResourceBudget` contract is not enforced: only wall time (post-hoc) and two iteration caps are honoured

**Location:** `rust/crates/mathmind-core/src/schemas.rs:118-157` (the DTO says "Resource limits enforced on every operator and orchestrator execution"); `rust/crates/mathmind-orchestrator/src/operators.rs:346-381` (only wall time is checked, and only after the run); `engine.rs:410-427` (each step receives the full `max_iterations`, `max_cpu_time_s`, `max_memory_mb`, `max_output_bytes`; only wall time is reduced).

**Evidence:** `grep` over `rust/crates/mathmind-orchestrator` finds `max_cpu_time_s`, `max_memory_mb` and `max_output_bytes` only in a test literal; `max_iterations` is consulted only by `attack_conjecture` (:1245-1248) and `experiment` (:1932-1942). Wall time is checked before a step starts and after an operator returns, never preempted, and not checked after the last step at all. The Lean backend's `max_memory_mb` is likewise unused (no Job Object in `mathmind-lean/src/process.rs:348-377`; `SECURITY.md:83` describes a 2048 MB Win32 Job Object for the Python backend).

**Impact:** A client can set a 32 MB budget and a long-running operator (large matrix, table or polynomial workload) will use far more; iteration budgets multiply by up to 15 steps; output can exceed `max_output_bytes`. This is the carried Python-era `ARCH-09` finding reproduced in Rust.

**Fix:** Enforce the budget at operator entry and during the run: pass a deadline plus a shared budget object into engines (or at least check between expensive phases), enforce `max_output_bytes` when serializing tool results, cap cumulative iterations across orchestration steps, and either implement memory containment for Lean or stop advertising `max_memory_mb`. Document which fields are advisory if any remain.

### W22-O-03 - HIGH - Knowledge hits of any tier (including REFUTED) become "Prior Knowledge Lemma" premises

**Location:** `rust/crates/mathmind-orchestrator/src/engine.rs:633-651` (`query_knowledge` filters only by score >= 0.15, never by tier/status); `operators.rs:2350-2398` (every hit is converted to a CANDIDATE `LemmaDraft` with `holding_conditions = ["tier=..."]` and then used as a dependency of other lemmas); `engine.rs:311-316` (invoke_operator feeds these hits to `generate_intermediate_lemmas`).

**Evidence (live):** storing a `REFUTED` item in `REJECTED_OR_INVALID_RESULTS` and running `knowledge_search` returns it (`total=1 hits=REJECTED_OR_INVALID_RESULTS/REFUTED`). The code then relabels that hit's lemma as `VerificationStatus::Candidate` regardless of the source tier.

**Impact:** A refuted statement is presented as a supporting premise and can become a `depends_on` ancestor of a target lemma. That is an epistemic inversion (the tier label survives only in a free-text condition). Currently reachable from the library `ReasoningOrchestrator` API; the MCP operator path does not pass knowledge hits, but wiring orchestration to the runtime repository (the intended S+ direction) makes it live.

**Fix:** Filter hits to `VERIFIED_KNOWLEDGE`/`CANDIDATE_KNOWLEDGE`/`EXPERIMENTAL_EVIDENCE` and never use `REJECTED_OR_INVALID_RESULTS` as a premise; if a refuted item is relevant, emit it as a refutation constraint with its real status, not as a lemma. Propagate the source status into the lemma's metadata and do not upgrade it to Candidate.

### W22-K-01 - HIGH - An untrusted import bundle can inject dependency edges between pre-existing knowledge items

**Location:** `rust/crates/mathmind-knowledge/src/repository.rs`: `import_bundle` (:1543-1811). Existing items are remapped to their own IDs (:1579) and imported items to theirs (:1773); every bundle dependency whose endpoints are in the map is then inserted (:1778-1801) with the bundle's `relation_type`, `metadata` and edge ID, without checking that either endpoint was actually imported.

**Evidence (static):** a bundle containing items `A` and `B` that already exist locally, plus a dependency `{source_id: A, target_id: B, relation_type: "REFUTES"}`, passes the checksum (the checksum is unkeyed and recomputable) and inserts the edge into the local DAG. `artifact_exists`/`dependency_exists` only prevent ID collisions.

**Impact:** Import is documented as the safe way to move knowledge; an untrusted bundle can silently rewrite the provenance graph of existing verified items (e.g., add a REFUTES edge to a VERIFIED item, or create cycles). The traversal is cycle-guarded, so it is integrity corruption rather than a hang.

**Fix:** Track `actually_imported_ids` and only insert edges whose source *and* target were imported in this call (or whose existing counterpart is byte-identical to the bundle item). Reject or warn on the rest. Also key the bundle checksum with an HMAC if authenticity is intended (the current checksum is integrity against corruption only).

### W22-X-01 - HIGH - The real-Lean Rust `mathmind-lean` tests never run in CI

**Location:** `.github/workflows/ci.yml`: `rust-checks` runs `cargo test --workspace` without Lean (:154-161); `lean-verification` has Lean but runs only Python tests (:108-115). `rust/crates/mathmind-lean/tests/lean_verification.rs:36-43` early-returns with "skipping: Lean 4 executable not installed on host" - a skip is reported as a passing test.

**Impact:** Every Lean-backed Rust assertion (provenance probe, statement spoofing, `sorry`/axiom rejection, MathMindLean import) is green in CI only because it is skipped. This is precisely how W22-L-02 (relative path) and W22-L-01 (escape) stay invisible: the tests exist but never execute in CI.

**Fix:** In `lean-verification`, after `lake build`, install Rust (`dtolnay/rust-toolchain@stable`) and run `cargo test -p mathmind-lean --tests -- --nocapture` from `rust/` with the built workspace on PATH. Make the skip explicit at the workflow level (e.g., fail if `lean` is absent). Add an MCP-level smoke test that runs `verify_lean` with the default relative `lean_workspace`.

### W22-X-02 - HIGH - `lean-verification` builds Mathlib from source: no `lake exe cache get`, no `.lake` cache

**Location:** `.github/workflows/ci.yml:75-93` (`lean-action` then plain `lake build`); `lean_workspace/lakefile.toml:5-7` requires `mathlib`.

**Impact:** On a fresh runner `.lake/packages/mathlib` is absent; Lake fetches and compiles Mathlib (hours) before the tiny MathMindLean library. The job will time out or burn CI minutes long before the verifier tests run. This is the "Mathlib cache" S+ readiness item.

**Fix:** After elan setup, run `lake exe cache get` in `lean_workspace` (guard with `if Mathlib is a dependency`), then `lake build`. Add `actions/cache` for `lean_workspace/.lake` keyed by `lean_workspace/lean-toolchain` + `lake-manifest.json` (with `lake exe cache get` as fallback), and a `timeout-minutes` on the job.

### W22-X-03 - HIGH - Launcher cold start: synchronous, unbounded `cargo build` before the MCP handshake

**Location:** `scripts/launch_mcp.py:64-95` (`subprocess.run([... "cargo", "build", "--release", "-p", "mathmind-mcp"], capture_output=True)` - no timeout, full output buffered), `:107-118` (build happens before the server starts), `.mcp.json:5-8` (shipped config does not pass `--no-build`).

**Evidence:** The warm no-op build on this host takes 2.28 s, but a cold release build of the six-crate workspace takes minutes; the launcher blocks the MCP `initialize` for that entire time. `claude plugin validate .` also reports "Hosts not declared", and `uv run` itself may need the network on a fresh install.

**Impact:** Fresh plugin/clone installs can hit the MCP client's startup timeout and the server appears broken; two concurrent launches also serialize on Cargo's target lock with no user-visible progress (build output is captured).

**Fix:** Do not build by default when launched as an MCP server. Pass `--no-build` in the shipped configs, or add `--build-timeout <s>` (default e.g. 20 s) to `subprocess.run`, stream progress to stderr (never stdout), and fall back to the Python server on timeout. Add a file lock around the build, and prefer shipping/prebuilding the binary.

---

## 3. MEDIUM

### W22-L-03 - MEDIUM - Rust Lean backend has no memory containment despite the documented one

**Location:** `rust/crates/mathmind-lean/src/process.rs:348-377` (terminate via `taskkill`/`kill` only); `max_memory_mb` is never read in `mathmind-lean`. `SECURITY.md:83` describes a 2048 MB Win32 Job Object for Lean containment.

**Impact:** A runaway Lean elaboration can consume all host memory before the wall timeout. Combined with W22-C-01 this is a realistic OOM path.
**Fix:** Create a Job Object with a memory limit on Windows (the workspace forbids `unsafe`, so use a helper crate or document the deliberate gap), or state explicitly in SECURITY.md that the Rust backend has no memory cap and enforce `max_memory_mb` elsewhere.

### W22-L-04 - MEDIUM - Output-cap truncation can panic on a UTF-8 boundary

**Location:** `rust/crates/mathmind-lean/src/process.rs` at HEAD: `stdout.truncate(max_output_bytes)` (:553) and `&stderr[..stderr.len().min(max_output_bytes)]` (:556).

**Evidence:** `String::truncate` panics when the index is not a char boundary, and byte slicing a `String` does too. `stderr`/`stdout` are `from_utf8_lossy` output; Lean error excerpts can contain `∀`, `→` or the submitted Unicode source. If the cap lands inside such a character the server panics (the MCP `catch_unwind` turns it into INTERNAL_ERROR; library callers crash).
**Fix:** Truncate on a char boundary (`floor_char_boundary`/`char_indices`) or truncate the byte buffers before lossy conversion, then append the truncation notice.

### W22-L-05 - MEDIUM - Attribute/keyword matching misses prefixed forms (`builtin_*`, `builtin_initialize`, `init`)

**Location:** `rust/crates/mathmind-lean/src/scanner.rs` at HEAD: `FORBIDDEN_KEYWORDS` (:29-69), `contains_keyword` (:338-360), `attribute_tags` (:441-479).

**Evidence:** `contains_keyword` requires a left boundary where `_` counts as a word char, so `builtin_initialize` is not matched by `initialize`. `attribute_tags` matches exact tokens, so `@[builtin_term_elab]`, `@[builtin_command_elab]` and `@[builtin_delab]` are not flagged; Lean core itself uses `@[builtin_command_elab ...]` and `@[builtin_term_elab ...]` (verified in the installed Lean source). `@[init]` is accepted by Lean (verified: `@[init] def evilInit : IO Unit := ...` compiles); its initializers run only in files that import the module, so it is not executed by the audit today, but the deny-list should not depend on that subtlety.
**Fix:** Match attribute names by suffix/prefix (or an allowlist as the in-flight working-tree change started to do), deny `init`/`builtin_init` explicitly, and add tests for each prefixed form.

### W22-O-04 - MEDIUM - Learning telemetry is re-scanned from SQLite on every orchestration step, including full reproducibility JSON

**Location:** `rust/crates/mathmind-orchestrator/src/engine.rs:429-431` (per step), `learning.rs:321-331` (`list_operator_executions(MAX_TELEMETRY_ROWS)`), `rust/crates/mathmind-knowledge/src/repository.rs:1932-1944` (maps every row, deserializing `reproducibility_json`).

**Impact:** Up to 15 full scans of 100k rows per orchestration (plus one per `rank_reasoning_paths` invocation), each parsing large JSON blobs into `ReproducibilityMetadata`; hundreds of MB of allocation and seconds-to-minutes of latency for data the UCB formula reduces to counts and means. It also runs inside the single repository mutex.
**Fix:** Add a SQL aggregate query (`SELECT operator_name, problem_class, COUNT(*), SUM(success), SUM(verified_yield), SUM(refuted), AVG(duration_ms) ... GROUP BY ...`), load telemetry once per orchestration (or once per problem class) and update it incrementally from recorded rows. Add a slim row type if a full DTO is needed elsewhere.

### W22-O-05 - MEDIUM - Finding de-duplication keys on `canonical_form` alone and can conflate different claims

**Location:** `rust/crates/mathmind-orchestrator/src/engine.rs:849-938` (merge key at :861-865; status/score/metadata merge at :866-894).

**Impact:** `canonical_form` is an unvalidated heuristic alias (see `docs/ISSUE_LEDGER.md` `STR-07`), not an identity. Candidates from different domains or from different statements that canonicalize to the same text are merged; the strongest status, the max score and the first artifact ID are attached to the merged finding. A VERIFIED candidate can absorb an unrelated CANDIDATE, hiding the distinction and carrying a provenance record that no longer describes one claim.
**Fix:** Key by `(domain, canonical_form)` and only merge when the expression/statement also matches after normalization; otherwise keep both findings. Never carry an artifact ID across a merge unless the artifact's expected statement equals the merged statement.

### W22-O-06 - MEDIUM - "Operators never emit VERIFIED" is a convention, not an enforced invariant

**Location:** `rust/crates/mathmind-orchestrator/src/operators.rs:599-634` (`OutputDraft::finish` copies `self.status` unchanged); `engine.rs:1021-1109` (a candidate already VERIFIED with no `formalizable_lean` is left VERIFIED); `learning.rs:205` (`verified_yield = status == Verified`).

**Evidence:** No code rejects an operator output carrying VERIFIED; only scattered unit tests assert `!= Verified` for some operators. The doc comment (`operators.rs:11-13`, `engine.rs:13-14`) states the guarantee.
**Fix:** Enforce it centrally: in `OutputDraft::finish` (or `execute_operator`) return an internal error/downgrade if status is VERIFIED; in `verify_result_candidates`, treat a pre-existing VERIFIED candidate as an invariant violation unless it carries a Lean artifact from this call.

### W22-O-07 - MEDIUM - Lean promotion gate trusts artifact booleans instead of re-checking the full contract

**Location:** `rust/crates/mathmind-orchestrator/src/engine.rs:1055-1058`: `accepted = artifact.verified && artifact.statement_matched && !artifact.has_sorry && artifact.unintended_axioms.is_empty()`.

**Impact:** `exit_code`, `forbidden_constructs`, `axioms_used` and `theorem_name`/`expected_statement` binding are not checked. The real `mathmind_lean` backend sets `verified` only when all of these hold, but `LeanVerifier` is a public trait: any implementation (including a mock or a future non-Lean backend) can mint VERIFIED candidates in the response. The knowledge repository re-checks on persistence, so the DB stays safe, but the in-session `OrchestrateResponse` can claim VERIFIED.
**Fix:** Re-check every field in the gate (exit code 0, forbidden empty, axioms subset of the standard set, artifact theorem/statement equal to the request), or make the verifier return a sealed `VerifiedArtifact` type that only a passing audit can construct.

### W22-O-08 - MEDIUM - `execute_operator` does not validate operator DTO bounds

**Location:** `rust/crates/mathmind-orchestrator/src/operators.rs:851-883` (validates only the budget/cancellation); `mathmind-core/src/schemas.rs:728-813` defines `OperatorInput::validate` per DTO.

**Impact:** The MCP layer calls `validate_call`, and the engine clamps most fields, but a direct library caller can pass `max_depth = 255` to `search_representations` or `max_degree = 255` to `discover_invariants`, outside the documented DTO contract. The engines have their own internal caps, so the consequence is a contract violation or an early engine error rather than a guaranteed blow-up - but the public `execute_operator` entry point should not depend on its callers for bounds.
**Fix:** Call the matching `OperatorInput::validate` inside `execute_operator` (dispatch by `call.kind()`), then keep the per-operator clamps.

### W22-O-09 - MEDIUM - `experiment` silently drops parameter values it cannot parse (including scientific-notation JSON numbers)

**Location:** `rust/crates/mathmind-orchestrator/src/operators.rs`: `decimal_to_rational` rejects `e`/`E` (:641-675, guard at :648), `json_number_to_rational` feeds it `serde_json::Number::to_string()` (:677-695), and `parameter_spec` drops unparsed values with `filter_map` (:1853-1899); the caller only records whole specs that fail to deserialize (:1944-1951).

**Evidence (live):** `experiment(expression="x", parameters={"x":[1e-7,1,2]})` returned `total_evaluations=2` (not 3) and no limitation mentioning the dropped value.

**Impact:** Silent loss of parameter points changes experiment results without any warning; `1e-7` is a perfectly exact rational.
**Fix:** Parse exponent notation in `decimal_to_rational` (mantissa + exponent -> scale, with the existing 8192 bound) or reuse `mathmind_engines::support::parse_decimal_rational`; record every dropped value name/count in `known_limitations` and in the reproducibility parameters.

### W22-O-10 - MEDIUM - `symbolic_check` evidence flag is derived from the status, not from a check

**Location:** `rust/crates/mathmind-orchestrator/src/operators.rs:3053-3074`, specifically `symbolic_check: Some(overall_status == VerificationStatus::Candidate)` (:3059).

**Impact:** For branches that perform no symbolic check (e.g. recurrence decomposition with no attack), the final `structural_lemma_decomposition` evidence claims a successful symbolic check merely because the status defaults to CANDIDATE. This is exactly the "label fabrication" class: evidence flags must be observations, not restatements of a default status.
**Fix:** Set `symbolic_check` only when a concrete check produced the evidence (track a local `checked: bool`), otherwise `None`. Same review for `mathmind-engines/src/structure.rs:1953` (`expression_for_compare.as_ref().map(|_| true)`).

### W22-O-11 - MEDIUM - MCP `orchestrate_reasoning` never attaches the repository or the Lean verifier

**Location:** `rust/crates/mathmind-mcp/src/tools.rs` at HEAD:1182-1192 (both async and sync paths construct `ReasoningOrchestrator::new().with_seed(seed)`).

**Impact:** The tool is documented as "Adaptive multi-step UCB1 orchestration with learning telemetry" and the engine claims to integrate Knowledge Memory and Lean verification, but with no repository there is no telemetry and no persistence, and with no `LeanBackendVerifier` `verify_operator_result` returns immediately. Users get a pure symbolic pipeline while the docs promise learning + Lean.
**Fix:** Build the orchestrator from the runtime: `with_repository` (move a clone/handle into the job - the repository is behind a mutex, so restructure to a handle), `with_lean_verifier(Box::new(LeanBackendVerifier::new(runtime.lean_config()?)))`, and `persist_findings` behind an explicit argument. If that is intentionally deferred, change the tool description and SKILL text to say so.

### W22-O-12 - MEDIUM - Cancellation is not threaded into Lean verification from the orchestrator

**Location:** `rust/crates/mathmind-orchestrator/src/engine.rs:383` (token received), `:526-530` (not passed to `verify_operator_result`), `:346-372`; `rust/crates/mathmind-knowledge/src/repository.rs:755-757` (`LeanVerifier::verify` has no cancellation parameter).

**Impact:** A cancelled async job can keep running Lean for the full per-candidate timeout(s). `mathmind_lean` already supports `verify_lean_code_with_cancellation`, so the capability exists but is not plumbed.
**Fix:** Add `verify_with_cancellation` to the `LeanVerifier` trait (default delegating to `verify`), implement it in `LeanBackendVerifier` with `verify_lean_code_with_cancellation`, and pass the token from `orchestrate_with_cancellation` through `verify_operator_result`.

### W22-C-03 - MEDIUM - Adjacent numeric literals parse as implicit multiplication ("mixed numbers" are wrong)

**Location:** `rust/crates/mathmind-core/src/expr.rs:667-683` (`parse_multiplicative` treats any primary-starting token as an implicit `*`), tokenizer at :412-483.

**Evidence (live):** `analyze_structure("2 3")` returns `canonical=6`; `analyze_structure("1.2.3")` returns `canonical=9/25` (1.2 x 0.3). Consequently `1 1/2` evaluates to `1/2`, not the mixed number `3/2`.
**Impact:** Malformed or human-style input is silently reinterpreted instead of rejected; this can produce confidently wrong results in every operator that accepts free text.
**Fix:** Do not insert implicit multiplication between two number tokens (and probably not between a number and a number-like `.`); return a parse error suggesting an explicit operator. Add tests for `2 3`, `1.2.3`, `1 1/2`.

### W22-C-04 - MEDIUM - Numeric-literal scale arithmetic can overflow (debug panic)

**Location:** `rust/crates/mathmind-core/src/expr.rs:559-560`: `let scale = fraction_digits - exponent;` with `fraction_digits: i64` and `exponent: i64` (up to `-i64::MAX`).

**Evidence (static):** `.1e-9223372036854775807` parses the exponent as `-i64::MAX`; `1 - (-i64::MAX)` overflows `i64`. Debug builds panic with "attempt to subtract with overflow"; release builds wrap to a huge negative magnitude that is then rejected by the 8192 bound. The same pattern exists in `mathmind-engines/src/support.rs:308` (`parse_decimal_rational`, where the exponent can be `i64::MIN` from text).
**Impact:** Panic on untrusted input in debug/test builds (the MCP catches it, library callers do not); the release behaviour happens to be a rejection, but it relies on wrapping.
**Fix:** Use `checked_sub` and reject on overflow (`sandbox_violation`); apply the same in `support.rs`.

### W22-K-02 - MEDIUM - `save_verification_artifact` accepts unvalidated artifacts

**Location:** `rust/crates/mathmind-knowledge/src/repository.rs:1817-1824` (thin wrapper over `insert_artifact` :564-591); the DTO (`mathmind-core/src/schemas.rs:968-1007`) has all public fields.

**Impact:** Any in-process caller can persist an artifact with `verified=true`, `has_sorry=true`, `unintended_axioms=["sorryAx"]`, `backend="lean4"` and a matching `expected_statement`; `validate_artifact_for_verified` will then reject some of those, but it trusts the stored booleans (`verified`, `statement_matched`, `exit_code`) rather than re-deriving them. Combined with any future tool that forwards client JSON to this method, it is a promotion oracle. This is the "constructor sealing/provenance" W20-11 class.
**Fix:** Validate internal consistency in `save_verification_artifact` (`verified` implies exit_code 0, no sorry, no forbidden constructs, no unintended axioms, statement matched, backend lean4) and/or introduce a sealed constructor that only the Lean verifier can call. Store the Lean source digest and bind `expected_statement` to the audited theorem.

### W22-K-03 - MEDIUM - Lean re-verification runs inside an open SQLite write transaction

**Location:** `rust/crates/mathmind-knowledge/src/repository.rs:1561` (`let tx = self.conn.transaction()`), `:1615-1650` (`verifier.verify(&request)` while `tx` is alive), `:1803` (commit).

**Impact:** A Lean run of up to minutes holds the SQLite write lock (and, through `ServerRuntime`, the repository mutex), blocking every other knowledge operation; with a second process the 5 s `busy_timeout` expires and unrelated calls fail with SQLITE_BUSY. It also makes the transaction depend on an external process.
**Fix:** Perform all Lean verification and artifact insertion first (outside the transaction), collect the resulting per-item decisions, then open one short transaction that inserts/downgrades items and dependencies.

### W22-K-04 - MEDIUM - Concurrent first-open of a database can fail the migration runner

**Location**: `rust/crates/mathmind-knowledge/src/db.rs:70-98`: applied versions are read outside the transaction, then each migration is executed and its version row inserted inside a deferred transaction.

**Impact:** Two processes initializing the same fresh DB both see no migrations; the second one's `INSERT INTO schema_migrations` hits the primary-key constraint and the whole `init_db` fails (the migration SQL itself is `IF NOT EXISTS`, so only the ledger insert conflicts). In WAL mode a deferred read-to-write upgrade can also return `SQLITE_BUSY_SNAPSHOT`, which `busy_timeout` does not retry.
**Fix:** Use `BEGIN IMMEDIATE` (or an application-level file lock) and `INSERT OR IGNORE`, then re-read the ledger; treat "already applied concurrently" as success.

### W22-K-05 - MEDIUM - Deduplication-index failure is silently ignored, and an existing index is trusted by name alone

**Location:** `rust/crates/mathmind-knowledge/src/db.rs:110-140` (`ensure_knowledge_dedup_index` returns `bool`) and `:178-184` (`init_db` discards it with `?`).

**Impact:** If pre-existing duplicate rows are present (or a concurrent writer holds the schema lock), the unique index is never created, yet the server starts normally; the select-then-insert dedup then loses race safety across processes. Also `CREATE UNIQUE INDEX IF NOT EXISTS` returns success when an index with that name but different columns already exists, and the function reports `true` without checking the definition.
**Fix:** Verify the index definition with `PRAGMA index_info('uq_knowledge_dedup_version')` and recreate/error if it differs; surface `false` from `init_db` as a startup warning or error; report duplicate groups with a remediation command.

### W22-K-06 - MEDIUM - Hybrid search loads and scores every knowledge row

**Location:** `rust/crates/mathmind-knowledge/src/repository.rs:1354-1465` (full `SELECT` with filters, per-row feature/token/text scoring, then sort and truncate to `limit`).

**Impact:** O(N) rows and O(N x text) work per query, holding the repository mutex; it is the carried `ARCH-12` finding. At 100k items a single search can take seconds and allocate the full table.
**Fix:** Push candidate selection into SQLite (FTS5 over title/statement/canonical, plus the fingerprint index and an `ORDER BY`/`LIMIT` prefilter), score only the bounded candidate set, and page the rest.

### W22-K-07 - MEDIUM - No retention or cleanup for artifacts, executions, experiments or jobs

**Location:** `rust/crates/mathmind-knowledge/src/repository.rs` - no production `DELETE`/`VACUUM` (grep finds only a test at `db.rs:505`); schema in `schema/001_initial.sql`.

**Impact:** Every orchestration step appends an `operator_executions` row (with a full reproducibility JSON), every Lean run appends an artifact (with full stdout/stderr), and nothing ever prunes them. The database and its WAL grow without bound; the learning layer then only reads the newest 100k rows. Carried `ARCH-13`.
**Fix:** Add a retention policy (per-table age/count limits, configurable), a `prune` method with `PRAGMA wal_checkpoint(TRUNCATE)`/`VACUUM` after large deletes, and expose the counts in `system_health`.

### W22-K-08 - MEDIUM - Client-controlled `canonical_form`/`structural_fingerprint` drive deduplication for non-verified items

**Location:** `rust/crates/mathmind-knowledge/src/repository.rs:819-843` (canonical alias for non-verified, client fingerprint accepted verbatim) and `:503-544` (dedup lookup on fingerprint/canonical/tier/version).

**Impact:** Two unrelated statements can be made to collide (or fail to collide) by choosing the alias: `on_duplicate=ReturnExisting` can return an unrelated item, `Error` can reject a genuinely new item, and `CreateVersion` can attach a new version to the wrong chain. It does not change any stored status, but it corrupts the identity/provenance model that verified promotion later relies on.
**Fix:** Always compute the fingerprint from `statement_text` + domain (canonical stays a display/search alias), or include `statement_text` in the dedup key. Reject a client fingerprint that does not match the computed one.

### W22-X-04 - MEDIUM - Cargo caching is inefficient and fragile

**Location:** `.github/workflows/ci.yml:137-146`.

**Impact:** The cache stores the whole `rust/target` (debug + release, tests + binaries) keyed only by `Cargo.lock` and OS. It has no rustc-version component (a toolchain bump restores incompatible artifacts), no `CARGO_INCREMENTAL=0` (incremental artifacts bloat the cache), and on Windows easily approaches GitHub's 10 GB repository cache limit, causing eviction and cold builds. No `save-if`/`cache-on-failure` control.
**Fix:** Use `Swatinem/rust-cache@v2` (it prunes, keys on rustc hash, disables incremental, and separates workspaces/profiles), or split caches per profile with keys `${runner.os}-${rustc}-${hash(Cargo.lock, Cargo.toml)}`, set `CARGO_INCREMENTAL=0`, and avoid caching `target/release` in the test job.

### W22-X-05 - MEDIUM - GitHub Actions pinned to Node-20-era majors will emit Node 24 deprecation warnings

**Location:** `.github/workflows/ci.yml`: `actions/checkout@v4` (:42, :73, :130, :176), `actions/setup-node@v4` (:179), `actions/cache@v4` (:138), `astral-sh/setup-uv@v5` (:45, :98).

**Impact:** GitHub has been retiring Node 20 as the runtime for JavaScript actions; these majors declare `runs.using: node20` and will warn (and eventually fail). This is separate from the project's own Node version.
**Fix:** For each JS action, inspect its `action.yml` and bump to the first major that declares `node24` (verify the exact version before pinning; do not guess). Interim: set `FORCE_JAVASCRIPT_ACTIONS_TO_NODE24: true` at workflow level. Separately decide whether `frontend-checks` should move `node-version` from 22 to 24 after confirming Vite/Vitest support.

### W22-X-06 - MEDIUM - Example verifier accepts 18-22 tools and does not exercise the shipped launcher command

**Location:** `examples/claude_code/verify_claude_code.py:56-58` (`MIN_TOOLS, MAX_TOOLS = 18, 22`), `:137-154` (spawns `sys.executable` on `launch_mcp.py` with `--no-build`, not the configured `uv run python ...` command).

**Impact:** The check passes if four tools regress away, and it never tests the real cold-start path (`uv run`, cargo build, plugin cwd) because it spawns the launcher directly with `--no-build`. `MCP_INTEGRATION.md:159` repeats the stale tolerance.
**Fix:** Assert exactly 22 tools when the Rust backend is used (18 only for the Python fallback, determined by `init.server_info.name`), and run the actual configured command (with a short build timeout or a prebuilt binary) at least once in a dedicated test.

### W22-X-07 - MEDIUM - CI hardening gaps (permissions, action pinning, timeouts, concurrency)

**Location:** `.github/workflows/ci.yml` (whole file).

**Impact:** No `permissions:` block (default token scope), all actions pinned by mutable tag rather than commit SHA, no `timeout-minutes` on jobs (a hung Lean/Lake build can run for GitHub's 6 h default), no `concurrency` group with cancel-in-progress (superseded runs keep burning minutes).
**Fix:** Add `permissions: contents: read`, pin actions to SHAs (or at least verify tags), set `timeout-minutes` (e.g. 30 for rust/frontend, 90 for lean), and a `concurrency: {group: ${{ github.workflow }}-${{ github.ref }}, cancel-in-progress: true}`.

### W22-X-08 - MEDIUM - Carried open High `C6-R-H-02`: non-deterministic cancellation test

**Location:** `tests/regression/test_wave2_repairs.py` (`test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks`), documented at `LIMITATIONS.md:81`.

**Evidence:** The full suite passed in this audit (173 passed), but the race (0.3 s timer vs Lean startup, shared `lean_workspace/.tmp_checks`) remains by design. The repository's own ledger carries it as an open High.
**Impact:** A red CI run can appear at random, and the shared temp directory is exactly what made the live Lean tests flaky.
**Fix:** Give each verification run a unique temp directory (e.g. `.tmp_checks/<token>/`), inject the cancellation delay/timer for the test, and wait on a deterministic signal (artifact/error) instead of sleeping.

---

## 4. LOW

### W22-O-13 - LOW - `discover_invariants` input adaptation never forwards `modulus`
**Location:** `rust/crates/mathmind-orchestrator/src/engine.rs:1403-1449`. The `DiscoverInvariantsInput.modulus` field (`schemas.rs:409-411`) is never populated, so modular invariant discovery advertised by the operator is unreachable through orchestration. **Fix:** parse `problem["modulus"]` (u32, 2..=10007) and set it, with a limitation on invalid values.

### W22-O-14 - LOW - `attack_conjecture` input filter uses the substring `const`
**Location:** `engine.rs:1503-1512`. `target.contains("const")` silently disables the operator for legitimate conjectures mentioning "constant", "constraint" or "construct". **Fix:** match whole tokens (`const `, `Invariant under`, ...) or use the Lean/expression parser to decide whether the target is a proposition.

### W22-O-15 - LOW - Topological lemma sort keeps cyclic dependency edges
**Location:** `rust/crates/mathmind-orchestrator/src/operators.rs:2124-2175`. In `visit`, a dependency already on the stack is skipped by the recursive call but still pushed into `valid_dependencies` (:2151-2152), so a 2-cycle yields an order where a lemma precedes its dependency. Not reachable from the current internal generators, but the function is public and accepts arbitrary drafts. **Fix:** only push a dependency after a successful (non-cycle) visit, and record/reject detected cycles.

### W22-O-16 - LOW - `has_indexed_call` matches ordinary function calls
**Location:** `rust/crates/mathmind-orchestrator/src/classifier.rs:174-231`; consumed by `operators.rs:2421` to choose recurrence decomposition. `sin(x)` matches, so `generate_intermediate_lemmas(target="sin(x) = 0")` takes the recurrence branch. The test at `classifier.rs:579` documents the broadness. **Fix:** exclude elementary function names (there is already an `ELEMENTARY_FUNCTION_NAMES` list in `mathmind-engines`) and require a consistent index variable across calls.

### W22-O-17 - LOW - Telemetry row cap truncates silently
**Location:** `rust/crates/mathmind-orchestrator/src/learning.rs:26` (`MAX_TELEMETRY_ROWS`), `:321-331`. `total_executions` reports the truncated count as if it were the total, and the constant is not re-exported in `lib.rs:30-34`. **Fix:** report the cap and truncation in the telemetry DTO, and aggregate in SQL instead of loading rows (see W22-O-04).

### W22-O-18 - LOW - Exploration constant is duplicated
**Location:** `operators.rs:3407-3408` hard-codes `0.25 * sqrt(...)` while `LearningLayer` uses `exploration_c` (default 0.35) in `learning.rs:390-394`. **Fix:** pass the learning layer's constant into `score_single_path`.

### W22-O-19 - LOW - `persist_findings` failure aborts an otherwise successful orchestration
**Location:** `engine.rs:625-627`, `:676-726`. One candidate that cannot be stored (e.g. a duplicate-policy error) turns a completed run into `Err` and discards the response. **Fix:** collect per-candidate warnings into the response/reproducibility and keep the successful steps.

### W22-O-20 - LOW - Execution environment metadata is hard-coded and becomes false after Lean verification
**Location:** `operators.rs:551-563` (`sandboxed: true`, `lean_version: None`, `mathlib_available: false`); `engine.rs:608` reuses it for orchestration reproducibility; `verify_result_candidates` never updates it. **Fix:** populate Lean version/Mathlib availability from the verifier config, and set `sandboxed` honestly (the Rust expression engine is a closed AST, but Lean execution is not sandboxed).

### W22-C-05 - LOW - `parse_decimal_rational` scale overflow with `i64::MIN` exponent
**Location:** `rust/crates/mathmind-engines/src/support.rs:308`. Text `1e-9223372036854775808` parses the exponent as `i64::MIN`; `0 - i64::MIN` overflows (debug panic; release wrap then rejects via the 4096 pow10 bound). **Fix:** `checked_sub` and return `None`.

### W22-C-06 - LOW - AST depth/node limits are only enforced by explicit `validate_*` calls
**Location:** `rust/crates/mathmind-core/src/expr.rs:2075-2103` (`validate_ast`/`validate_level1`/`validate_level2`); `parse_expression` (:790) does not apply them, and the engines call it directly. Parser depth is capped at 256 (:43) but the sandbox limits (32 depth / 256 nodes) are not. **Fix:** provide `parse_bounded` that applies `SandboxLimits::LEVEL1` and use it in engine entry points that accept free text.

### W22-C-07 - LOW - `split_equation` treats `=>` as an equation separator
**Location:** `expr.rs:830-835`: the '=' in `a => b` has previous `' '` and next `'>'`, so it is not skipped and splits into `("a", Some("> b"))`. Later parsing fails with a confusing error instead of an implication error. **Fix:** skip '=' when the next char is `>` as well as `=`.

### W22-K-09 - LOW - Promotion copies a stale fingerprint and an inconsistent reproducibility status
**Location:** `rust/crates/mathmind-knowledge/src/repository.rs:1053-1163`: canonical is re-derived (:1067) but `structural_fingerprint` is copied from the candidate source (:1098) and `reproducibility.verification_status` is copied unchanged (:1100, :1146-1162). **Impact:** the verified item's fingerprint can describe a different canonical form, and its reproducibility record can say CANDIDATE/ERROR while the item is VERIFIED. The artifact also stays bound to the parent item because the rebinding `UPDATE` skips an already-bound row (:1139-1143). **Fix:** recompute the fingerprint from the verified statement/domain, rewrite `reproducibility.verification_status`, and rebind the artifact to the new item (or require an unbound artifact).

### W22-K-10 - LOW - No explicit WAL checkpoint policy
**Location:** `rust/crates/mathmind-knowledge/src/db.rs:35-42` sets only `journal_mode=WAL`, `foreign_keys`, `busy_timeout`. **Impact:** Clean shutdown checkpoints (live runs left no `-wal`/`-shm`), but a killed long-lived server leaves a WAL that grows until restart, and there is no `wal_autocheckpoint`/`synchronous` tuning. **Fix:** document the policy, expose a `checkpoint()` called on graceful shutdown, and consider `synchronous=NORMAL` for WAL.

### W22-K-11 - LOW - Import aborts on a Lean verifier error instead of downgrading
**Location:** `repository.rs:1624` (`verifier.verify(&request)?`). The documented behaviour is to downgrade when re-verification fails or is unavailable; an `Err` (e.g. Lean workspace missing) aborts the whole import transaction. **Fix:** catch the error, record a warning and downgrade that item, continuing with the rest.

### W22-L-06 - LOW - Three Lean stages each get the full timeout
**Location:** `mathmind-lean/src/verify.rs` at HEAD: probe (:399-405), audit (:453-459) and clean check (:510-516) each pass `timeout`. **Impact:** the effective worst case is 3 x `timeout_s`, compounding W22-O-01. **Fix:** compute one deadline and pass the remaining time to each stage.

---

## 5. Packaging and documentation LOWs

### W22-X-09 - LOW - Plugin manifest advertises the stale 18-tool surface
**Location:** `.claude-plugin/plugin.json:4` says "18 tools", while the launcher prefers the 22-tool Rust server (`scripts/launch_mcp.py:107-118`, `mathmind-mcp health` reports 22). **Fix:** state "22 tools on the native Rust server, 18 on the Python fallback", matching `SKILL.md`.

### W22-X-10 - LOW - Plugin validation warning: missing icon
**Evidence:** `claude plugin validate .` -> `Validation passed` with one warning (`ICON_MISSING`), plus advice to add a marketplace install line. **Fix:** add `.claude-plugin/icon.png` (512-2048 px, <2 MB) or explicitly accept the warning; add a `marketplace.json` if marketplace distribution is intended.

### W22-X-11 - LOW - Redundant MCP declaration and non-standard skills location
**Location:** `.claude-plugin/plugin.json:20-23`. Claude Code already loads `.mcp.json` from the plugin root by default, so declaring `"mcpServers": "./.mcp.json"` is redundant (harmless merge-by-name). The skills directory lives under `.claude-plugin/`, while the official reference says component files belong at the plugin root. **Fix:** drop the redundant `mcpServers` key and move skills to `skills/mathmind/SKILL.md` (adjusting `examples/claude_code/verify_claude_code.py:132`).

### W22-X-12 - LOW - `MATHMIND_LOG_LEVEL` is a no-op for the Rust server
**Location:** `.mcp.json:8`, `examples/claude_code/.mcp.json:8`, `examples/opencode/opencode.json:16`. A grep of `rust/` finds the variable only in a test. **Fix:** read it in the Rust server (or drop it from configs) so operators are not misled.

### W22-X-13 - LOW - Stale documentation claims
**Location:** `FINAL_REPORT.md:93` and `:424` (MCP "18 tools ... 3 transports" without the 22-tool Rust surface), `MCP_INTEGRATION.md:159` ("accepting 18 to 22 tools as the Rust surface lands" - it has landed), `docs/DEVELOPMENT_LOG.md` and `docs/ISSUE_LEDGER.md` stop at Wave 15 while `LIMITATIONS.md:81` cites Wave 21. **Fix:** one documentation-sync wave updating the counts, the verifier tolerance and the missing Wave 16-22 entries.

### W22-X-14 - LOW - No Wave 20-22 review documents are committed
**Location:** `docs/reviews/` contains only Wave 1 and Cycle 2-6 reviews. **Impact:** the S+ audit trail is missing exactly for the waves that introduced the Rust workspace. **Fix:** commit each wave's review reports (including this one) and link them from `docs/DEVELOPMENT_LOG.md`.

### W22-X-15 - LOW - Release binary is built but never smoke-tested in CI
**Location:** `.github/workflows/ci.yml:163-164` (`cargo build --release -p mathmind-mcp`). **Fix:** run `mathmind-mcp health --db-path <temp>` and a one-request stdio JSON-RPC roundtrip against the release binary; this audit did exactly that manually (`status=ok tools=22 operators=11 prompts=4 resources=2 knowledge=True lean_configured=True`).

---

## 6. Areas audited and found sound (explicitly)

- **No SQL injection** in `mathmind-knowledge`: every user value is bound (`params!`, `params_from_iter`); the only interpolated SQL fragments are constant column lists and generated `?` placeholder runs (`repository.rs:1488-1497`, `:1513-1518`).
- **No path traversal** from MCP input: the SQLite path is resolved only from the CLI/`MATHMIND_DB_PATH` (`runtime.rs:74-80`); Lean temp files are `<workspace>/.tmp_checks/<random token>.lean`; bundles are in-memory JSON.
- **No `unwrap`/`expect`/`panic!` in non-test code** of the three assigned crates (the only `expect`s are the bounded literal-scale conversions in `expr.rs:567-568`), and every mutex uses `PoisonError::into_inner` rather than `unwrap`.
- **No deadlock found** in the lock order: `ServerRuntime` repository mutex -> repository methods; `JobTracker` mutex is never held while work runs; no tool holds the repository lock while joining a job. `Mutex` poisoning is recovered.
- **UCB1 labels are grounded:** telemetry comes from real `operator_executions` rows; `get_telemetry(None)` returns empty rather than invented priors; `verified_yield` is only set for a VERIFIED output; Refuted counts as a successful *outcome* by documented contract. Residuals are performance/consistency (W22-O-04, O-17, O-18), not fabricated statistics.
- **Anti-conflation holds at the repository**: a live `knowledge_store` of `VERIFIED_KNOWLEDGE`/`VERIFIED` without an artifact is rejected with `TIER_PROMOTION_ERROR`; the tier/status matrix is exhaustively tested (`enums.rs:276-313`); verified items derive their canonical form from the statement and re-check the artifact's Lean backend, statement binding and axiom set (`repository.rs:608-684`).
- **Lean import/export**: bundle checksums are verified, bundle-supplied artifacts are discarded, and VERIFIED items are downgraded unless locally re-verified with Lean (`repository.rs:1543-1811`). The remaining hole is dependency-edge injection (W22-K-01).
- **Lean audit design** (apart from W22-L-01/-02/-04/-05): theorem-name validation, provenance probe, sentinel-delimited axiom parsing with exact names, `pp.explicit/universe/proofs` hardening, forbidden-construct scanner, statement comparison in a clean imports-only context, bounded concurrency, process-tree termination and output caps are all present and thoughtfully documented.
- **Core expression engine** is a closed algebraic AST with no code execution; evaluation is exact over `BigRational`; factorial/binomial/exponent magnitudes are bounded; expansion is node-budgeted; polynomial conversion rejects non-polynomials and caps terms/powers. The resource-amplification gap is W22-C-01.
- **Plugin manifest is valid**: `claude plugin validate .` -> `Validation passed` (one icon warning); the `.mcp.json` shape is accepted.
- **Python suite is currently green**: Ruff clean, 173 tests collected, 173 passed in 404.62 s (this audit's independent run).

---

## 7. Wave 23 backlog (recommended order)

| # | ID | Severity | Item | Why first |
| :-- | :--- | :--- | :--- | :--- |
| 1 | W22-L-01 | CRITICAL | Close the Lean `#eval` adjacency escape; reject any raw `#`; add regressions | Arbitrary code execution + forged VERIFIED artifacts |
| 2 | W22-L-02 | HIGH | Make Lean workspace paths absolute before running Lean | Default `verify_lean` is broken |
| 3 | W22-X-01 | HIGH | Run the real-Lean Rust `mathmind-lean` tests in the `lean-verification` job | Prevents regressions 1-2 |
| 4 | W22-O-01 | HIGH | Deadline-based Lean verification across candidates | Budget guarantee |
| 5 | W22-O-02 | HIGH | Enforce the full `ResourceBudget` (preemption, cumulative iterations, output, memory) | DoS + false contract |
| 6 | W22-C-01 | HIGH | Bound nested-power result size before evaluation | OOM from a 25-char input |
| 7 | W22-C-02 | HIGH | Side conditions for simplification; include 0/poles in equivalence trials | Unsound "confirmed" equivalence |
| 8 | W22-O-03 | HIGH | Never use rejected-tier knowledge as a lemma premise | Epistemic inversion |
| 9 | W22-K-01 | HIGH | Import only dependency edges whose endpoints were imported | Untrusted provenance rewrite |
| 10 | W22-X-02 | HIGH | Mathlib cache (`lake exe cache get`) + `.lake` cache + job timeout | CI feasibility |
| 11 | W22-X-03 | HIGH | Cold-start build timeout / no-build default / stale-binary check | Plugin usability |
| 12 | W22-L-03, L-04, L-05 | MEDIUM | Lean memory containment, UTF-8-safe truncation, attribute allowlist | Hardening |
| 13 | W22-O-04..O-12 | MEDIUM | Telemetry aggregation, dedup keys, central VERIFIED invariant, artifact re-check, DTO validation, parameter drops, evidence flags, MCP orchestration wiring, cancellation plumbing | Orchestrator S+ |
| 14 | W22-K-02..K-08 | MEDIUM | Artifact validation, verify outside the transaction, migration race, dedup-index check, bounded search, retention, fingerprint integrity | Knowledge S+ |
| 15 | W22-C-03..C-07 | MEDIUM/LOW | Adjacent numbers, scale overflow, bounded parse, `=>` split | Parser robustness |
| 16 | W22-X-04..X-08 | MEDIUM | Cargo cache, action runtimes, example verifier, CI hardening, flaky test | CI hygiene |
| 17 | All remaining LOWs | LOW | Documentation sync, plugin metadata, WAL policy, parser nits | Polish |

**Exit criteria for Wave 23:** the Lean escape regression test fails on the pre-fix tree and passes after; `verify_lean` works with a relative workspace; `cargo test -p mathmind-lean` runs (not skips) in CI; the Rust and Python suites are green; and no finding above is closed by documentation alone.
