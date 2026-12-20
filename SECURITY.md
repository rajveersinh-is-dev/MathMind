# MathMind Security Model

MathMind processes untrusted mathematical expressions, experiment predicates, knowledge import bundles, and Lean 4 code. This document describes the controls that are actually implemented, the trust boundaries they provide, and the residual risks. It is deliberately written as a description of the code, not as an aspiration.

---

## 0. Trust Model and Scope

MathMind is a **local-first research service**. Both interfaces (REST and MCP HTTP/SSE) bind to loopback (`127.0.0.1`) by default. Network exposure is **fail-closed**: a non-loopback bind is refused unless `MATHMIND_API_TOKEN` is configured or `MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1` is explicitly set (a logged, deliberate override). When a token is configured, all REST HTTP routes except `/api/v1/health` and CORS preflight (including root `/health`, `/docs`, `/openapi.json` and `/redoc`) and MCP HTTP/SSE require `Authorization: Bearer <token>`; MCP `stdio` is local trust (child process, same OS user, no network listener) and needs no token. Anyone who can reach an unauthenticated port can invoke operators, run experiments, write knowledge tiers, and submit Lean code, so the loopback bind remains the default access-control boundary. CORS is configured with an explicit origin allowlist for the REST API, which protects browsers but not non-browser clients. A loopback `Host`/`Origin` validation middleware rejects cross-site requests (the `Host` header must name a loopback host, and an `Origin`, when present, must be loopback or an allowed CORS origin); this mitigates DNS-rebinding/CSRF from browsers but is not authentication, because non-browser clients can set headers freely.

The sandboxes below are **defence-in-depth layers**, not operating-system security boundaries: untrusted children run with the privileges of the host user. Treat MathMind as you would a local compiler or interpreter.

MathMind is distributed as a local MCP server. The shipped Claude Code plugin (`.claude-plugin/`, `.mcp.json`) and OpenCode skill (`.opencode/skills/mathmind/`) both launch it over stdio, which is local trust, and neither requires an external API key.

---

## 1. Level 1 — Expression & Equation AST Sandbox (`core/sandbox.py`)

All symbolic inputs pass through `parse_safe_expression` / `parse_safe_equation` — **never** Python `eval()` or unrestricted `sympy.sympify()`:

1. **Character & Length Guards**:
   - Maximum input length: `4096` characters (`MAX_INPUT_LENGTH`).
   - Rejects control characters (tab is normalized/allowed as whitespace), assignment `:=`, `&&`/`||`, `==` equation ambiguity, multiple top-level `=`, unsupported Unicode notation (`∫`, `∑`, `∀`, `∈`, …) and unsupported symbols.
2. **Python AST Inspection (`_inspect_python_ast`)**:
   - Parses via `ast.parse(..., mode="eval")`.
   - Enforces `MAX_AST_DEPTH = 32` and `MAX_AST_NODES = 256`.
   - Rejects the forbidden AST node types (`Attribute`, `Lambda`, `ListComp`, `SetComp`, `DictComp`, `GeneratorExp`, `Import`, `ImportFrom`, `Global`, `Nonlocal`, `Yield`, `YieldFrom`, `Await`, `Subscript`, `Slice`, `Starred`, `NamedExpr`, `JoinedStr`, `FormattedValue`, `Dict`, `Set`, `List`).
   - Rejects private/dunder identifiers (`_...`, `__...`) and `_FORBIDDEN_NAMES` (`eval`, `exec`, `compile`, `open`, `os`, `sys`, `subprocess`, `socket`, `importlib`, `__import__`, …).
   - Allows calls only to whitelisted SymPy functions or symbolic function heads (`f`, `g`, `h`, …), with zero keyword arguments.
   - Inspects **both** `ast.Pow` and `ast.BitXor` (since `^` parses as `BitXor` before `convert_xor`) and caps constant exponent magnitudes at `MAX_EXPONENT_MAGNITUDE = 1000`.
3. **Post-Parse SymPy Structural Guard (`_validate_sympy_expr`)**:
   - Parses with `global_dict={"__builtins__": {}, ...}` and `evaluate=False`.
   - Enforces `MAX_SYMPY_DEPTH = 32`, `sp.count_ops(expr) <= 512`, and post-parse real numeric `sp.Pow` exponent magnitude `<= 1000` to prevent exponential blowup during `simplify`/`expand`.

**Residual gap**: a symbolic exponent such as `x**(10**9)` is not a real numeric exponent and is not rejected by the post-parse guard; the worker wall-clock/memory budget is the mitigation.

---

## 2. Level 2 — Untrusted Predicate Subprocess Sandbox (`run_sandboxed_predicate`)

User-supplied numerical predicates (`ExperimentInput.predicate`) execute out-of-process under a capability allowlist:

1. **Pre-Validation (`_validate_level2_predicate`)**:
   - Input length `<= 4096`, AST depth `<= 32`, node count `<= 256`.
   - Forbidden constructs: `Import`, `ImportFrom`, `Lambda`, `Global`, `Nonlocal`, `Yield`, `YieldFrom`, `Await`, `NamedExpr`.
   - **Attribute access is rejected outright** (`a.b`, including “public” attributes). No legitimate predicate needs one, and public attributes are how the previous escape (`fractions.sys.modules["builtins"]`) was reached.
   - **Call targets must be bare whitelisted names** (`abs`, `sum`, `range`, `sqrt`, `gcd`, `Fraction`, `Decimal`, …); calls on attribute chains, subscripts or other expressions are rejected.
   - Keyword arguments whose name contains `_` are rejected.
   - Private/dunder identifiers are rejected.
   - String literals are scanned for `str.format` fields: any field containing `.`, `[` or `]` (for example `"{0.__class__}"`) is rejected, because the AST never sees those attribute accesses.
   - Constant `**`/`^` exponent magnitude capped at `1000`.
2. **Namespace Without Module Objects**: the child receives only an explicit allowlist of pure builtins, `math` functions/constants, `Fraction` and `Decimal`. No module objects are injected, so there is no public attribute chain leading to `sys`, `builtins` or `importlib`.
3. **Isolated Python Runtime**: `[sys.executable, "-I", "-S", "-c", ...]` (isolated mode, no site-packages, no user site) inside a fresh empty temporary working directory (`mathmind_l2_*`). On Windows the real base interpreter is preferred so that a venv launcher cannot spawn a second process inside a one-process job object.
4. **Scrubbed Environment**: only `PYTHONNOUSERSITE=1`, `PYTHONDONTWRITEBYTECODE=1`, `PYTHONIOENCODING=utf-8` (plus `SYSTEMROOT`/`WINDIR` on Windows).
5. **Stripped `__builtins__`**: a minimal safe dict with **no** `open`, `__import__`, `eval`, `exec`, `compile`, `os`, `sys`, `subprocess` or `socket`.
6. **Resource & Output Caps**: on Windows, a `Win32JobObject` enforces a memory cap (`256 MB` default) and `ActiveProcessLimit = 1`; a 50 ms poll loop enforces the wall-time timeout (`5.0 s` default) and cooperative cancellation; concurrent pipe draining (`_PipeDrainer`) enforces an output byte cap (`262144` bytes by default) without deadlocking on >4 KB of output.

**Residual risk**: on Linux/macOS the Win32 Job Object is inactive, so only the Python allowlist, process isolation, timeout and output caps apply. On every platform the child still runs as the host user; this design does not use a restricted token or AppContainer.

---

## 3. Worker Subprocess & Win32 Job Object Containment (`core/worker_runner.py`)

Because Windows lacks `SIGALRM` and `resource.setrlimit`, and blocking SymPy/SciPy calls do not inspect Python async tokens:

- Every operator runs by default in a dedicated worker subprocess (`execution_mode="subprocess"`). `in_process` mode is intended for tests and is **not a security boundary**: a timed-out thread cannot be stopped.
- On Windows, `Win32JobObject` enforces `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and `ProcessMemoryLimit` (`max_memory_mb`, default `1024 MB`, hard-capped at `2048 MB` in `ResourceBudget`).
- A 50 ms polling loop enforces `max_wall_time_s` (hard-capped at `120.0 s`) and `CancellationToken` via `TerminateJobObject`, killing the entire worker process tree cleanly.
- stdout/stderr are drained concurrently with a hard byte cap (`max_output_bytes`), so a chatty worker cannot deadlock the parent or exhaust its memory.

---

## 4. Lean 4 Verification Containment & Audit (`verification/lean_backend.py`)

Lean source is **untrusted code, not data**. The verifier applies:

1. **Lexical pre-check (`scan_forbidden_constructs`)**: comment-, string-, raw-string-, character- and guillemet-aware masking, then rejection of execution-capable and metaprogramming constructs (`#eval`, `#reduce`, `#check`, `#print`, `#compile`, `run_cmd`, `run_tac`, `initialize`, `builtin_initialize`, `macro`, `elab`, `syntax`, `notation`, `notation3`, `infix`, `infixl`, `infixr`, `prefix`, `postfix`, …), unsound declarations (`sorry`, `admit`, `axiom`, `constant`, `opaque`, `unsafe`, `partial`, `native_decide`), forbidden dotted identifiers (`Lean.ofReduceBool`, `Lean.trustCompiler`, `Lean.addDecl`), imports outside `Init`, `Std`, `MathMindLean` and the pure Mathlib roots `Mathlib.Data`/`Mathlib.Algebra`/`Mathlib.NumberTheory`/`Mathlib.Logic` (the Mathlib roots are accepted only while Mathlib is available; `Mathlib.Tactic`, `Mathlib.Meta` and every other Mathlib root are rejected by this lexical import filter), including newline-split `import` forms, and attribute registrations that could install parsers, pretty-printers or elaborators (`pp_*`, `app_unexpander`, `delab`, `*_elab`, `*parser`).
2. **`theorem_name` validation**: a strict Lean-name regex (letters, digits, `_`, primes and `.` separators), maximum 512 characters, before any interpolation into the audit file. Anonymous `example` is rejected.
3. **Provenance (Lean-authoritative)**: a fast declared-name pre-check, followed by a Lean probe of `#check_failure @_root_.<theorem_name>` against the source's own imports. If the name already exists in the imported environment, verification is rejected: the submitted source must declare the theorem itself.
4. **Sentinel-separated audit epilogue**: the audit file appends `#check ("<per-run marker>" : _root_.String)`, then `#print axioms _root_.<name>` and `#check @_root_.<name>`. Only output **after** the marker is parsed, so source-printed text cannot forge audit output, and the axiom parser matches only the exact fully-qualified name (no short-name fallback).
5. **Clean-context statement elaboration**: `expected_statement` is elaborated in a separate file containing only the source's *imports* (never the source itself), with `pp.notation false`; its core-syntax print is compared with the core-syntax print of the audited `#check @_root_.<name>` type. A source-declared notation, unexpander or delaborator therefore cannot influence how the expected statement is read or printed. A notation-enabled comparison remains only as a fallback for statements that elaborate solely against source-declared names.
6. **Verdict**: `verified` requires exit code 0, no `sorry`, no forbidden constructs, a resolved axiom list, zero axioms outside `{propext, Classical.choice, Quot.sound}`, and a matched elaborated signature.
7. **Containment and admission control (`_run_lean_process`)**: on Windows a `Win32JobObject` (2048 MB), concurrent pipe draining with a `262144`-byte output cap, a request-level wall timeout, and process-tree termination. Lean runs are admission-controlled by a process-wide `BoundedSemaphore` (`MATHMIND_MAX_CONCURRENT_LEAN`, default 4), and a `CancellationToken` is polled every 50 ms both while waiting for a slot and while Lean runs; cancellation terminates the process tree. The synchronous REST and MCP verify paths now construct a request-scoped token, so a client disconnect or server shutdown aborts the Lean run within one poll tick.

**Residual limits**: statement matching still compares normalized pretty-printed text (core syntax first, with a notation-enabled fallback) rather than elaborated `Expr` equality; the lexical filter is a deny-list over Lean syntax and is defence-in-depth, not a proof that a source cannot execute code. Mathlib is installed, and only the pure mathematical roots `Mathlib.Data`/`Algebra`/`NumberTheory`/`Logic` are accepted as direct imports (`Mathlib.Tactic`/`Meta` remain rejected). That import policy is a **lexical filter over the source's `import` lines, not a tactic-closure boundary**: permitted Mathlib modules can transitively provide tactics (`omega`, `decide +native`, `native_decide`), so blocking `Mathlib.Tactic` does not by itself prevent tactic use. The named enforcement boundary is the Stage-1 deny-list (which rejects `native_decide`, `set_option`, `Lean.ofReduceBool` and the other listed constructs) together with the axiom audit against `{propext, Classical.choice, Quot.sound}`; the import filter only limits which modules the source may name directly.

### 4.1 Native Rust Lean backend (`rust/crates/mathmind-lean`) - memory containment (W22-L-03, mitigated)

The native Rust MCP server runs the same 4-stage Lean audit, and its containment is documented honestly rather than hidden:

- **Implemented:** a request-level wall timeout, process-tree termination (`taskkill /T /F` on Windows, `SIGKILL` to the process group on Unix), concurrent pipe draining with a byte cap on captured output, bounded concurrency (`MATHMIND_MAX_CONCURRENT_LEAN`, default 4), and cooperative cancellation polled during the run.
- **Memory caps (W22-L-03 mitigation):** every Lean invocation carries Lean's native `-M <mb>` flag (default `2048` MiB from `LeanConfig::max_memory_mb`, matching the `2048 MB` ceiling of `ResourceBudget::max_memory_mb`). On Unix the Lean process is additionally wrapped as `sh -c 'ulimit -v <KiB> 2>/dev/null; exec "$@"'` for a hard address-space backstop; when the command is `lake env lean`, only the Lean suffix is wrapped because Lake itself reserves a large virtual address space. On Windows, `-M` is the only memory cap: the Rust backend still creates no Win32 Job Object, because the workspace forbids `unsafe`.
- **Residual:** `-M` is Lean's own allocator limit, not an OS-enforced kill, and the Rust orchestrator still treats `max_memory_mb` as advisory. For hostile Lean source, run the Rust server under an external OS limit as well (container/cgroup or a Job Object wrapper); the Python backend's 2048 MB Job Object remains the stronger containment.

---

## 5. Epistemic Integrity & Knowledge Import (`knowledge/repository.py`)

- The tier/status matrix is enforced centrally on create and promotion; `VERIFIED_KNOWLEDGE` requires a verification artifact.
- An artifact may certify `VERIFIED_KNOWLEDGE` only if it has `verified=true`, `has_sorry=false`, no unintended axioms, no forbidden constructs, `statement_matched=true`, `exit_code=0`, axioms ⊆ `{propext, Classical.choice, Quot.sound}`, is not bound to a different knowledge item, and its `expected_statement` matches the claim being stored.
- **Bundle checksums are integrity-only; signatures add authenticity**: anyone can compute `checksum_sha256` for a crafted bundle, so the checksum detects accidental corruption but does not establish trust. A bundle may additionally carry `signature_hmac_sha256` over the domain-separated message `mathmind-knowledge-bundle-hmac-sha256-v1\n<bundle_version>\n<checksum>`; `import_bundle_verified` verifies it with constant-time comparison before any write and rejects an empty signing key. Without a shared key, the signature is no stronger than the checksum.
- **FTS5 query escaping**: knowledge search pushes free text into SQLite FTS5 only when the module and index are available. The query is split into alphanumeric terms, each double-quoted and joined with `OR`, so user input cannot inject FTS5 operators (`NEAR`, `*`, column filters, parentheses). Without FTS5 the in-memory hybrid scorer is used.
- `POST /api/v1/knowledge/import` **never trusts bundle-supplied artifacts**. They are discarded with a warning, and items claiming `VERIFIED_KNOWLEDGE` are re-verified locally by Lean against their own statement; if local verification fails or is unavailable, the item is downgraded to `CANDIDATE_KNOWLEDGE` (`downgraded_ids`).

---

## 6. API Surface Limits (`api/app.py`)

- **Request body cap**: an ASGI middleware rejects bodies larger than `MAX_REQUEST_BODY_BYTES = 2 MiB` (`2 * 1024 * 1024`) with HTTP `413` and error code `PAYLOAD_TOO_LARGE`, before the application parses or writes them. Both declared `Content-Length` and streamed/chunked bodies are counted.
- **Validation error envelope**: Pydantic error input/context values are stripped and the message list is capped, so invalid large payloads are not echoed back.
- **Fail-closed network bind**: REST and MCP HTTP/SSE refuse a non-loopback bind unless `MATHMIND_API_TOKEN` is set or `MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1` is explicitly set (logged override). See §0.
- **Bearer authentication**: when `MATHMIND_API_TOKEN` is set, every REST HTTP route except `/api/v1/health` and CORS preflight (including root `/health`, `/docs`, `/openapi.json`, `/redoc`) and MCP HTTP/SSE require `Authorization: Bearer <token>` with constant-time comparison; MCP `stdio` is local trust.
- **Host/Origin validation**: on loopback binds, `HostOriginValidationMiddleware` requires a loopback `Host` and rejects a non-loopback `Origin` (HTTP 400/403), mitigating DNS rebinding and browser CSRF. It is not an authentication mechanism.
- **CORS**: explicit origin allowlist (no `*` with credentials).

---

## 7. Reporting Security Issues

If you discover a sandbox bypass, Lean 4 audit gap, or anti-conflation flaw, log it in `docs/ISSUE_LEDGER.md` as **Critical** severity with a minimal reproduction, and do not disclose it publicly until a fix is available. The project is published at `https://github.com/rajveersinh-is-dev/MathMind`; please avoid opening a public issue there for an unfixed vulnerability. Known residual risks are tracked in `LIMITATIONS.md`.
