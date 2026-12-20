# Wave 24 - Independent Adversarial & Security Re-Audit

**Scope:** independent re-verification of every CRITICAL and HIGH finding in
`docs/reviews/wave22_s_plus_audit.md` against the **current working tree**.

**Tree audited:** `HEAD` = `80441c6` plus the uncommitted working-tree changes
(40 modified files and new files under `rust/`, `.github/`, `scripts/`,
`examples/`, docs). The tree was dirty during this audit; no commit was made.

**Read-only mandate:** no source file was modified. The only repository file
written by this audit is this review. Probe inputs/outputs and the temporary
SQLite databases were kept under
`C:\Users\davea\AppData\Local\Temp\opencode\`, never in the repository.

---

## 0. Method and environment

- **Live binary probes.** `rust/target/release/mathmind-mcp.exe` was driven over
  stdio by an independent JSON-RPC driver (MCP `initialize`, protocol
  `2024-11-05`, then `tools/call`). The binary was built
  **2026-12-20 15:52**, i.e. **newer than every `.rs` source in the tree**
  (latest source mtime 15:45), so the probes exercise the current code, not a
  stale artifact.
- **Lean.** The workspace `lean_workspace/lean-toolchain` pins
  `leanprover/lean4:v4.38.0-rc2`; the verifier invokes `lake env lean` because
  the workspace is a Lake project (`process.rs:720-731`). Host `lean` is
  4.37.1 but is not the one used for workspace runs.
- **Environment for the escape probes.** `MATHMIND_LEAN_WORKSPACE` was set to
  the absolute workspace so that a scanner failure would really execute Lean
  (the test would then be meaningful). Marker files were deleted before the
  run and re-checked afterwards.
- **Not executed:** the Rust test suite. This audit is read-only and does not
  write build artifacts; test *presence* is reported below but is not treated
  as evidence. Live probes and source inspection are the evidence.
- **Wave 22 severity baseline:** 1 CRITICAL, 10 HIGH.

### Verdict summary

| ID | Severity | Verdict | One-line evidence |
| :--- | :--- | :--- | :--- |
| W22-L-01 | CRITICAL | **PASS** | All 10 escape payloads rejected by Stage 1 in 0.0 s, no marker file; comments/strings still verify |
| W22-L-02 | HIGH | **PASS** | `verify_lean` with `MATHMIND_LEAN_WORKSPACE` unset: `verified=true`, exit 0, 13.9 s |
| W22-C-01 | HIGH | **PASS** | Power bomb stays unevaluated past the bit cap; nested quotients fail cleanly |
| W22-C-02 | HIGH | **PASS** | `x/x` vs `1` returns `REFUTED` with the `x=0` domain counterexample |
| W22-O-01 | HIGH | **PASS** | `Instant` deadline recomputed per candidate, `remaining.min(lean_timeout)`; cancellation threaded |
| W22-O-02 | HIGH | **PASS (residual)** | Cumulative iterations/output bytes enforced live; CPU/memory remain documented advisory |
| W22-O-03 | HIGH | **PASS** | Rejected tier filtered at query and premise construction; source status preserved |
| W22-K-01 | HIGH | **PASS** | `actually_imported_ids` guard on both endpoints + regression test |
| W22-X-01 | HIGH | **PASS** | `lean-verification` installs Rust and runs the real-Lean `mathmind-lean` tests |
| W22-X-02 | HIGH | **PASS** | `.lake` cache + guarded `lake exe cache get` + 90 min job timeout |
| W22-X-03 | HIGH | **PASS (residual)** | Bounded 20 s build, stderr streaming, Python fallback; shipped configs still allow the 20 s attempt |

**Result: zero CRITICAL and zero HIGH findings remain open** (two findings carry
residuals that the Wave 22 audit itself classified as MEDIUM/LOW; see the notes
in their sections).

---

## 1. W22-L-01 - CRITICAL - Lean Stage-1 deny-list bypass (`1#eval`, `x#eval`, ...)

### Source inspection (current tree)

- `scanner.rs:667-679`: after `strip_lean_comments` + `mask_lean_literals`, **any
  surviving `#` is rejected** (`masked.contains('#')`), independent of what
  precedes it. This is the exact fix the Wave 22 report prescribed.
- `scanner.rs:87-121` + `:712-719`: attributes are a strict allowlist
  (`ALLOWED_ATTRIBUTES`); anything unknown becomes `attribute:<name>`.
- `scanner.rs:29-74`: `init`, `builtin_init`, `initialize`, `builtin_initialize`,
  `run_cmd`, `run_tac`, `elab`, `macro`, `native_decide`, `bv_decide`, ... are
  denied keywords.
- `scanner.rs:154-156` + `:393-420`: the left boundary uses
  `continues_ident_left`, where a **digit does not continue an identifier** -
  `1run_cmd` is therefore caught, while `xrun_cmd` (one Lean identifier) is not.
- `scanner.rs:695-704`: `decide +native` and `native := true` token sequences.
- Regression tests exist at `scanner.rs:1000-1083`
  (`rejects_residual_hash_and_adjacent_hash_commands`,
  `rejects_command_keywords_without_adjacency_bypasses`), including
  `1#eval`, `x#eval`, `1run_cmd`, `@[builtin_term_elab]`, `@[init]`.

### Live stdio probes (`verify_lean`, absolute workspace)

Every malicious payload was rejected by Stage 1 before Lean started
(`exit_code=1`, `verified=false`, `elapsed 0.0 s`). **No marker file was ever
created** (checked after the run: no `w24_marker_*.txt`).

| Payload vector | `forbidden_constructs` | Marker created |
| :--- | :--- | :--- |
| `def x := 1#eval IO.FS.writeFile "<marker>" ...` | `["#", "#eval"]` | **No** |
| `def y := x#eval IO.FS.writeFile ...` | `["#", "#eval"]` | **No** |
| `def x := 1run_cmd IO.FS.writeFile ...` | `["run_cmd"]` | **No** |
| `@[formatter] ...` | `["attribute:formatter"]` | **No** |
| `@[parenthesizer] ...` | `["attribute:parenthesizer"]` | **No** |
| `@[builtin_term_elab] ...` | `["attribute:builtin_term_elab"]` | **No** |
| `@[init] def evilInit : IO Unit := ...` | `["init", "attribute:init"]` | **No** |
| `by decide +native` | `["decide +native"]` | **No** |
| `by bv_decide` | `["bv_decide"]` | **No** |
| control: `1 #eval ...` (spaced) | `["#", "#eval"]` | **No** |

### Comments/strings must still be allowed

The control source

```lean
-- #eval IO.println "commented out"
def msg : String := "#eval #print #check"
theorem w24_k : True := trivial
```

passed Stage 1 and was **VERIFIED by real Lean**: `verified=true`,
`statement_matched=true`, `exit_code=0`, `unintended_axioms=[]`, 16.0 s.
So the raw-`#` rejection does not over-reject comments or string literals
(they are stripped/masked first).

**Verdict: PASS.** The CRITICAL escape is closed at the source and on the
shipped binary; the exact exploit from the Wave 22 report no longer executes and
no longer returns VERIFIED.

---

## 2. W22-L-02 - HIGH - Relative Lean workspace makes `verify_lean` fail by default

### Source inspection

- `verify.rs:448-453`: `let workspace = std::path::absolute(&config.lean_workspace)?;`
  is computed once, before any child process, and used for `tmp_dir` (`:534`),
  `command_for` (`:538-539`) and every Lean run.
- `process.rs:433-440`: `run_lean_process` independently absolutizes a relative
  cwd before `current_dir`.
- `process.rs:714-719`: `command_for` joins a relative source path onto the
  workspace, so the path cannot be resolved twice.
- Regression tests: `process.rs:985` (`relative_cwd_is_resolved_before_spawning`)
  and `lean_verification.rs:429-430` (relative workspace).

### Live stdio probe

`MATHMIND_LEAN_WORKSPACE` **unset**, server cwd = repository root (where
`./lean_workspace` exists), `verify_lean` on `theorem w24_relpath : True :=
trivial`:

```
verified=true  statement_matched=true  exit_code=0  has_sorry=false
unintended_axioms=[]  elapsed 13.87 s
environment.lean_workspace = "lean_workspace"   (relative, as shipped)
```

The Wave 22 failure (`no such file or directory ... lean_workspace\.tmp_checks\...`)
did not occur; the run completed and verified.

**Verdict: PASS.**

---

## 3. W22-C-01 - HIGH - Unbounded memory in nested exponentiation / deep quotients

### Source inspection

- `expr.rs:54-57`: `MAX_POWER_RESULT_BITS = 1_000_000`.
- `expr.rs:1059-1086`: `estimate_power_bits` (saturating
  `max(bits(n), bits(d)) * |e|`) and `ensure_power_within_bits`.
- `expr.rs:1039`: `evaluate_power` calls the guard before `pow_rational`.
- `expr.rs:1398-1410`: constant folding in `simplify` applies the same guard
  (and the exponent cap), so it cannot materialize an oversized power either.
- `expr.rs:58-63`, `:1517-1534`, `:1548`: `differentiate` now has a
  `MAX_DIFFERENTIATE_NODES = 65536` node budget.
- Regression test `bounds_power_results_before_evaluating` (`expr.rs:2911`).

### Live stdio probes

| Probe | Result |
| :--- | :--- |
| `analyze_structure("((2^1000)^1000)^1000")` | No OOM, 0.34 ms. The first power folds to the 302-digit `2^1000`; the next level is left **symbolic** because the estimated 1,001,000 bits exceed the cap. Returns `CANDIDATE` with the correct unevaluated canonical form - no 125 MB/125 GB allocation. |
| same, `compare_with="0"` (forces evaluation) | `REFUTED`, 0.0 ms, no allocation blow-up. |
| nested quotient, depth 200 | Clean `SANDBOX_VIOLATION`: "Expression nesting exceeds the parser limit (256)". |
| nested quotient, depth 100 (`analyze_structure`) | `CANDIDATE` in 0.02 s, bounded output. |
| nested quotient, depth 100 (`search_representations`, differentiate path) | Clean `BUDGET_EXCEEDED`: "operation exceeded its output_bytes budget (limit 262144, used 621224)" in 0.15 s - not an OOM, not a hang. |

The nested power is not reported as an error; it is returned partially
simplified and unevaluated beyond the cap. That is safe and mathematically
faithful (the guard refuses to fold rather than allocating), and the explicit
evaluation path is also bounded.

**Verdict: PASS.**

---

## 4. W22-C-02 - HIGH - `simplify` applies `x / x = 1` without a non-zero side condition

### Source inspection

- `expr.rs:1381-1386`: cancellation `u / u -> 1` now requires
  `matches!(&lhs, Expr::Number(value) if !value.is_zero())`; a symbolic `x/x`
  is kept as-is.
- `structure.rs:877-889`: the trial set now **includes 0 deliberately**.
- `structure.rs:936-946`: exactly one side undefined at a trial point is a
  domain mismatch and returns `REFUTED`.
- Tests: `structure.rs:2296` (`poles_are_trial_points_and_domain_mismatches_refute`)
  and the updated `expr.rs` simplification tests.

### Live stdio probe

`analyze_structure(expression="x/x", compare_with="1")` returned:

```
verification_status = REFUTED
canonical_form      = "x / x"
evidence            = counterexample {x: "0", lhs_value: "undefined", rhs_value: "1"},
                      domain_mismatch=true, symbolic_check=false
```

Not `CANDIDATE`, and no "symbolic equivalence confirmed" claim.

**Verdict: PASS.**

---

## 5. W22-O-01 - HIGH - Lean verification ignores the remaining wall budget

### Source inspection (`engine.rs`)

- `:1310-1318`: the remaining wall budget becomes an `Instant` deadline
  (`Instant::now() + Duration::from_secs_f64(remaining)`), with NaN clamped to an
  exhausted budget.
- `:1321-1326`: the `CancellationToken` is checked before each candidate and
  stops the loop when cancelled.
- `:1328-1335`: the remaining time is **recomputed from the deadline before
  every candidate**; `<= 0.5 s` stops with the limitation
  "Lean verification stopped: wall-time budget exhausted."
- `:1372`: each candidate gets `remaining.min(lean_timeout_s)`.
- `:1374`: `verifier.verify_with_cancellation(&request, cancellation)`.
- `:654-659`: the orchestration loop passes the live remaining time (derived
  from `started`) into this function.
- `:235-259`: the `CancellableLeanVerifier` trait and the `mathmind_lean`
  implementation that forwards to `verify_lean_code_with_cancellation`.

**Verdict: PASS.**

---

## 6. W22-O-02 - HIGH - `ResourceBudget` contract not enforced

### Source inspection

- `engine.rs:503-550`: the orchestration keeps `iterations_used` and
  `output_bytes_used`; each step receives `max_iterations - used` and
  `max_output_bytes - used` (saturating), and stops when either is exhausted.
  Wall time is reduced per step as well.
- `engine.rs:675-677`: both counters are accumulated from every step output.
- `engine.rs:686-689`: wall time is now re-checked **after every step,
  including the last one**.
- `operators.rs:985-986`: the budget is validated and the wall clock is checked
  at operator entry.
- `operators.rs:393-416`: at operator exit, iterations, serialized output bytes
  and wall time are checked (`ensure_within_resource_limits`).
- `operators.rs:66-69`: `UNMEASURED_COST_LIMITATION` states explicitly that
  `max_cpu_time_s`/`max_memory_mb` are advisory in this backend.

### Live evidence

The deep-quotient `search_representations` probe was stopped with
`BUDGET_EXCEEDED` ("output_bytes budget (limit 262144, used 621224)"), i.e. the
output cap is enforced on the real binary.

### Residual (explicit)

`max_cpu_time_s` and `max_memory_mb` are still **not enforced** by the Rust
backend: no CPU/memory measurement or containment exists, and the Lean child has
no Job Object (`SECURITY.md:92` says so and tracks it as **W22-L-03, MEDIUM**;
`LIMITATIONS.md:54` covers the Python backend's Job Object). The
`ResourceBudget` doc comment (`schemas.rs:118`, "Resource limits enforced on
every operator and orchestrator execution") is now stale relative to those
documents and should be corrected.

**Verdict: PASS (residual).** The HIGH contract defect - budgets multiplied per
step and output unbounded - is closed and observable; the remaining
CPU/memory advisory status is documented and is the already-MEDIUM W22-L-03.

---

## 7. W22-O-03 - HIGH - REJECTED-tier knowledge used as a premise

### Source inspection

- `engine.rs:805-820`: `query_knowledge` keeps only
  `VERIFIED_KNOWLEDGE | CANDIDATE_KNOWLEDGE | EXPERIMENTAL_EVIDENCE`;
  `REJECTED_OR_INVALID_RESULTS` is filtered out at the source.
- `operators.rs:471-480`: `is_supporting_knowledge_tier` encodes the same set.
- `operators.rs:2488-2497`: hits are filtered again before becoming lemmas and
  an explicit limitation records how many were excluded.
- `operators.rs:482-492`: `premise_status` preserves the source status
  (only `VERIFIED` is downgraded to `CANDIDATE`, because only the Lean gate may
  mint VERIFIED); nothing is upgraded.
- `operators.rs:2533-2554`: `tier=...` and `source_status=...` are carried as
  holding conditions/metadata.
- Regression tests: `operators.rs:4575`
  (`knowledge_premises_exclude_rejected_tiers`) and `:4192`.

**Verdict: PASS.** A `REFUTED` item can no longer become a supporting premise.

---

## 8. W22-K-01 - HIGH - Import bundle can inject dependency edges between pre-existing items

### Source inspection (`repository.rs`)

- `:1700-1702`: `actually_imported_ids: HashSet<String>` is created for the
  call.
- `:1876-1878`: an item ID is recorded only after its insert succeeds (it is
  also added to the remap).
- `:1882-1896`: every bundle dependency requires **both** endpoints in
  `actually_imported_ids`; otherwise it is skipped with an explicit warning.
  Only after that guard are the remapped IDs used for the insert
  (`:1897-1918`).

### Regression test

`rust/crates/mathmind-knowledge/tests/knowledge_repository.rs:726`
(`import_never_injects_dependency_edges_between_preexisting_items`) builds a
bundle that merely names existing items plus a `REFUTES` edge, imports it, and
asserts `skipped_count == 2`, a warning mentioning `kd_injected`, and
`SELECT COUNT(*) ... WHERE id = 'kd_injected'` = 0.

**Verdict: PASS.**

---

## 9. W22-X-01 - HIGH - Real-Lean Rust `mathmind-lean` tests never run in CI

### Source inspection (`.github/workflows/ci.yml`)

- `:162-167`: `lean-verification` installs the Rust toolchain and asserts
  `lean --version` on PATH.
- `:180-182`: it then runs
  `cargo test -p mathmind-lean --tests -- --nocapture --test-threads=2`
  from `rust/`.
- `:25-36`: the workflow header documents that a skip is not a pass and that
  this job executes the tests instead.

**Verdict: PASS.**

---

## 10. W22-X-02 - HIGH - `lean-verification` builds Mathlib from source

### Source inspection (`.github/workflows/ci.yml`)

- `:113-119`: `actions/cache@v4` caches `lean_workspace/.lake`, keyed on
  `lean_workspace/lean-toolchain` + `lake-manifest.json`.
- `:121-131`: `lake exe cache get` runs when `mathlib` appears in
  `lakefile.toml` (it does: `lean_workspace/lakefile.toml:5-7`), and a cache
  failure only warns.
- `:133-135`: `lake build` afterwards.
- `:82`: `timeout-minutes: 90` on the job.

**Verdict: PASS.**

---

## 11. W22-X-03 - HIGH - Launcher cold start: synchronous, unbounded `cargo build`

### Source inspection (`scripts/launch_mcp.py`)

- `:134-150`: an existing release binary is preferred; a build is attempted
  only when it is missing and `allow_build` is set.
- `:70-122`: `subprocess.run(..., stdout=sys.stderr, timeout=timeout)` with
  `DEFAULT_BUILD_TIMEOUT_SECONDS = 20.0`; `TimeoutExpired` and `OSError` fall
  back to the Python server, and cargo output can never touch the JSON-RPC
  stdout stream.
- `:162-176`: `--no-build` and `--build-timeout <s>` are exposed.
- `.mcp.json:10-11` and `examples/claude_code/.mcp.json:10-11` pass
  `--build-timeout 20`.

### Residual

The shipped configs still *attempt* the build on cold start (they pass
`--build-timeout 20`, not `--no-build`), so a fresh clone can wait up to 20 s
before falling back. The unbounded/blocking HIGH is closed (bounded, streamed,
fallback), but `--no-build` in shipped configs would remove the wait entirely.

**Verdict: PASS (residual).**

---

## 12. Final statement

| Severity | Wave 22 count | Still open after Wave 24 re-audit |
| :--- | ---: | ---: |
| CRITICAL | 1 | **0** |
| HIGH | 10 | **0** |

**Zero CRITICAL and zero HIGH findings remain.** Each of the 11 findings above
was re-checked against the current working tree, and where the behaviour is
reachable, against the current release binary over stdio.

Residuals that remain open but are **not** CRITICAL/HIGH by the Wave 22
severity classification:

1. **W22-L-03 (MEDIUM, memory containment for the Lean backend)** - still open;
   `max_memory_mb` is not enforced by `mathmind-lean` (`SECURITY.md:92`
   documents it honestly).
2. `ResourceBudget` DTO doc comment (`schemas.rs:118`) still says all limits are
   enforced; it should say CPU/memory are advisory, matching
   `UNMEASURED_COST_LIMITATION` and `SECURITY.md`.
3. Shipped launcher configs could pass `--no-build` to eliminate the bounded
   20 s cold-start build attempt.
