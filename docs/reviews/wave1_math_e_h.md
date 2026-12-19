# Wave 1 Mathematical Review - Modules E-H and the Lean 4 Backend

**Reviewer role:** Mathematical researcher (Modules E-H and Lean 4)
**Repository:** `C:\Users\davea\OneDrive\Desktop\MathMind`
**Date:** 2026-12-19
**Files under review:**
- `backend/mathmind/engines/recursion.py` (Module E, 1237 lines)
- `backend/mathmind/engines/counterexample.py` (Module F, 1362 lines)
- `backend/mathmind/engines/abstraction.py` (Module G, 1526 lines)
- `backend/mathmind/engines/experiment.py` (Module H, 653 lines)
- `backend/mathmind/verification/lean_backend.py` (Lean 4 backend, 488 lines)

**Out of scope (read for context only):** `backend/mathmind/core/sandbox.py`,
`backend/mathmind/core/schemas.py`, `backend/mathmind/core/enums.py`,
`backend/mathmind/core/reproducibility.py`, tests.

**Constraint honoured:** no source file was modified. All probe scripts and
throwaway Lean files were written under
`C:\Users\davea\AppData\Local\Temp\opencode`.

---

## 1. Executive summary

The five files are substantial and mostly careful about *labelling* (nothing in
Modules E-H claims `VERIFIED`; the Lean backend requires exit code 0, an axiom
audit, and a statement match). However, the review found **36 issues**, of which
**2 Critical** and **6 High**. The most serious ones are in the Lean backend:

1. **Confirmed arbitrary code execution during verification** (`LEAN-1`).
   `#eval` is not forbidden, and the Lean subprocess is unsandboxed. A source
   containing `#eval IO.FS.writeFile ...` executed the write *and* returned
   `verified=True`.
2. **Confirmed full soundness bypass of the Lean audit** (`LEAN-3` combined
   with `LEAN-6`). A source that declares `axiom bad : False` (hidden from the
   lexical scan by guillemet identifiers `«/-»`/`«-/»`), prints
   `#print axioms t` for an unrelated clean theorem whose short name collides
   with the target, and then proves `Foo.t : False` from `bad`, was accepted by
   `verify_lean_code` with `verified=True`, `axioms_used=[]`, `has_sorry=False`.

A second independent bypass was confirmed using a newline-split import plus
`run_cmd` (`LEAN-2`). Every finding below has a concrete reproduction and a
concrete fix.

### Findings at a glance

| ID | Severity | Location | Finding |
|----|----------|----------|---------|
| LEAN-1 | **Critical** | `lean_backend.py:29-45,417-425` | `#eval`/`run_cmd`/`initialize` execute arbitrary code during verification; unsandboxed; artifact can still be `verified` |
| LEAN-2 | **High** | `lean_backend.py:144-153` | Import allowlist bypassed by `import` on one line and the module on the next |
| LEAN-3 | **Critical** | `lean_backend.py:192-210,443-448` | Axiom audit matches the *short* name; a source-supplied `#print axioms <short>` masks the real axioms (and `sorryAx`) |
| LEAN-4 | **High** | `lean_backend.py:289-290,395-399,442-466` | `theorem_name` may resolve to an imported theorem; submitted source need not contain the theorem |
| LEAN-5 | Medium | `lean_backend.py:159-189,450-457` | Statement check is string equality on pretty-printed output, not elaborated-term equality |
| LEAN-6 | Medium | `lean_backend.py:69-127,130-156` | Guillemet identifiers containing `/-` desynchronize the comment stripper and hide forbidden keywords |
| LEAN-7 | Low | `lean_backend.py:29-45,135-138` | Keyword scan produces false positives (string literals, over-broad `local`/`scoped`/`notation`) |
| REC-1 | **High** | `recursion.py:596-600` | Any recursive argument containing `floor` is treated as decreasing, even `floor(n/2) + n` |
| REC-2 | Medium | `recursion.py:323-356,1016` | High-order recurrences accepted on short sequences (overfit); order not trimmed; `base_cases_verified` set optimistically |
| REC-3 | Medium | `recursion.py:603-615` | Sequence terms are used as base cases without checking they satisfy the recurrence |
| REC-4 | Low | `recursion.py:723-748` | Unsatisfiable fixed-point equation `x = x + c` reported as "circular" |
| REC-5 | Low | `recursion.py:1215-1221` | One circular expression forces the whole result to `REFUTED`, discarding valid sequence analysis |
| REC-6 | Low | `recursion.py:261,527,677,778` | Unbounded `sp.solve`/`rsolve` calls with no timeout or budget |
| CEX-1 | **High** | `counterexample.py:959-969,1278-1292` | Premises never hold, yet exhaustive flag yields `CANDIDATE` with 0 tested instances |
| CEX-2 | Medium | `counterexample.py:176-183` | Equality decided by 1e-12 float tolerance even for exact rationals; misses genuine counterexamples |
| CEX-3 | Medium | `counterexample.py:736-747,1231-1243` | "Minimal" counterexample is only the smallest *observed*; no shrinking/re-testing |
| CEX-4 | Medium | `counterexample.py:819-863` | `verified_on_restricted_sample` is hardcoded `True`; restricted conjecture is never re-run |
| CEX-5 | Medium | `counterexample.py:1183-1202` | `symbolic_identity` declared without proving denominators nonzero |
| CEX-6 | Low | `counterexample.py:187-203` | Ordering comparisons via float with ±1e-12 slack can both accept false and reject true relations |
| CEX-7 | Low | `counterexample.py:270-278` | Undefined/singular evaluations are counted as refutations |
| CEX-8 | Low | `counterexample.py:820-836,1249-1253` | Restriction analysis sees only the unsorted first 25 witnesses; counts are inconsistent |
| ABS-1 | **High** | `abstraction.py:1332-1336` | Unrecognized transferred statement is declared valid whenever the abstraction holds (`"1 = 2"` -> valid) |
| ABS-2 | **High** | `abstraction.py:1338-1358` | Metric/relation/topology transfer ignores the statement; validity is an unrelated axiom flag |
| ABS-3 | Medium | `abstraction.py:1116-1124` | `preserved_properties` lists guarantees of an abstract structure that is not satisfied |
| ABS-4 | Medium | `abstraction.py:914-953` | `VectorSpace` axioms marked satisfied without checking closure/subspace axioms; empty vector list rubber-stamped |
| ABS-5 | Medium | `abstraction.py:1486-1496` | `counterexample_eliminated` is set algebra, not a check that the witness is eliminated |
| ABS-6 | Low | `abstraction.py:720-781` | Metric axioms decided in floating point with 1e-9 tolerance |
| ABS-7 | Low | `abstraction.py:852-911` | `UndirectedGraph` classification advertises `symmetric_edges` but never checks it |
| ABS-8 | Low | `abstraction.py:229-381,643-652` | No size caps on carrier/relation inputs; cubic-and-worse checks can be a denial of service |
| EXP-1 | Medium | `experiment.py:337-353,450-451,552-555` | Predicate marked `CANDIDATE` as "exhaustive" although failed-evaluation rows were never tested |
| EXP-2 | Medium | `experiment.py:420-422` | Equation-holding tolerance applied to exact values |
| EXP-3 | Low | `experiment.py:519-520` | `EXPERIMENTAL` status with zero evaluations and no explanation for empty grids |
| EXP-4 | Low | `experiment.py:297,461` | `budget_cap` is dead code; predicate always runs on all rows |
| EXP-5 | Low | `experiment.py:130-139` | Float grid epsilon and 10-digit rounding can duplicate or drop endpoints |
| EXP-6 | Low | `experiment.py:168-169` | Undecided Boolean relations serialized as `False` |
| EXP-7 | Low | `experiment.py:414-416` | Only `zoo`/`nan` treated as failures; `oo` counted successful and serialized as a string |

**Counts:** Critical 2, High 6, Medium 13, Low 15.

**Status of the project's own tests:** `tests/mathematical/test_engines_e_to_h.py`
passes (4 passed in 2.34 s on 2026-12-19). The findings below are gaps that
coexist with green tests, not test failures.

---

## 2. What is mathematically sound

Worth preserving while fixing:

- **Exact arithmetic in Module E.** Berlekamp-Massey over `QQ`
  (`recursion.py:129-168`), exact Hankel/RREF solving with consistency check
  (`:177-207`), generating-function construction with Taylor-series
  re-verification (`:210-244`), and `rsolve` solutions re-checked against every
  term (`:247-274`) are all correct implementations. Closed forms are never
  returned unverified.
- **Circular guards reject the common cases.** `a(n) = a(n)`, `a(n) = a(n-1)+...`
  without bases, and `a(n) = a(n) + 1` are all correctly rejected
  (`recursion.py:580-651`); `x = x` and `x = x + c` are rejected as fixed
  points (`:723-772`).
- **Module F is honest about bounded search in the ordinary case**: sampled
  evidence yields `EXPERIMENTAL`, never `VERIFIED`; `REFUTED` requires an
  explicit witness (`counterexample.py:1255-1305`).
- **Module G checks axioms explicitly** for Cayley tables (`:229-381`),
  relations/lattices (`:618-717`), topologies (`:795-849`), and metric axioms
  (`:720-792`) rather than asserting them from the structure name.
- **Lean Stage 1 is comment-aware and nested-comment-aware**
  (`lean_backend.py:69-127`), the standard axiom set is explicit
  (`:23-25`), `#print axioms` is appended unconditionally (`:395-399`), the
  trivial `True` proof is explicitly rejected (`:456`), and `verified` requires
  `axiom_resolved` and an empty unintended-axiom list (`:459-466`).

---

## 3. Lean 4 backend

### LEAN-1 - Arbitrary code execution during verification; unsandboxed; artifact can still be `verified`

- **Severity:** Critical (security and trust)
- **Location:** `backend/mathmind/verification/lean_backend.py:29-45`
  (forbidden keyword list), `:417-425` (subprocess invocation)
- **Category:** Metaprogramming bypass / host execution

**Description.** `FORBIDDEN_KEYWORDS` does not include `#eval`, `run_cmd`,
`initialize`, `builtin_initialize`, `#reduce`, or `#compile`. Lean executes
`#eval` and `initialize` at elaboration time with full `IO`. The verification
subprocess is a plain `subprocess.run` with the inherited environment and the
Lean workspace as cwd - there is no filesystem restriction, no network
restriction and no job-object sandbox (unlike the Python Level-2 sandbox in
`core/sandbox.py`, which does use `Win32JobObject`).

**Reproduction.** Through the real backend:

```python
import sys; sys.path.insert(0, "backend")
from mathmind.core.schemas import LeanVerifyRequest
from mathmind.verification.lean_backend import verify_lean_code
src = (
    '#eval IO.FS.writeFile "C:/Users/davea/AppData/Local/Temp/opencode/verified_rce.txt" "x"\n'
    "theorem ok_probe (n : Nat) : n + 0 = n := Nat.add_zero n\n"
)
art = verify_lean_code(LeanVerifyRequest(
    lean_source=src, theorem_name="ok_probe",
    expected_statement="forall (n : Nat), n + 0 = n"))
print(art.verified, art.forbidden_constructs)
```

Observed:

```
verified= True
exit= 0
forbidden= []
file_written= True
```

A bare Lean file also confirmed `#eval IO.println "PWNED: ..."` prints during
elaboration. Because cwd is the Lean workspace, the payload can modify
`lakefile.toml`, `.olean` files or `MathMindLean/*.lean`, persistently
compromising later verifications.

**Concrete fix.**
1. Reject execution-capable commands structurally (not by substring):
   `#eval`, `#reduce`, `#compile`, `run_cmd`, `initialize`,
   `builtin_initialize`, and `attribute [...]` forms that install code. If Lean
   is available in-process, parse commands with `Lean.Parser.parseCommand` and
   allowlist declaration commands.
2. Run `lean`/`lake` inside the same isolation used for Level-2 Python: a
   `Win32JobObject` with memory cap, a restricted token/AppContainer or at
   minimum a locked-down scratch directory, no network, and
   `_terminate_process_tree` on timeout (note that `subprocess.run(timeout=...)`
   on Windows kills only the direct process; children spawned by `#eval` can
   survive).
3. Verify a copy of the workspace in a temp directory, never the live
   workspace.

---

### LEAN-2 - Import allowlist bypassed by a newline-split import

- **Severity:** High (policy bypass; enabling step for LEAN-1's `run_cmd`)
- **Location:** `backend/mathmind/verification/lean_backend.py:144-153`
- **Category:** Lexical audit bypass

**Description.** The import check is applied line by line with
`re.match(r"^\s*import\s+([A-Za-z0-9_.]+)", line)`. Lean 4.37 accepts the module
name on the following line, so `import\nMathlib.Tactic` is legal Lean but no
line matches the regex. The module root is then never checked against
`ALLOWED_IMPORT_ROOTS`.

**Reproduction.**

```python
from mathmind.verification.lean_backend import scan_forbidden_constructs
print(scan_forbidden_constructs("import\nMathlib.Tactic\n"))   # -> (False, [])
```

and the file

```lean
import
Init

theorem newline_import : 1 + 1 = 2 := rfl
```

compiles with `lean` (exit 0), proving the newline form is accepted by the
toolchain. (Multiple modules on one line, `import Init Std`, is *not* legal in
4.37 and need not be handled.)

**Concrete fix.** Tokenize the stripped source for `import` commands across
newlines (or normalize all whitespace before applying the regex), collect every
module name, and reject any root not in `ALLOWED_IMPORT_ROOTS`. Add a regression
test for `import\nMathlib.Tactic`.

---

### LEAN-3 - Axiom audit can be spoofed by a source-supplied `#print axioms` line (full soundness bypass)

- **Severity:** Critical (the audit can certify `False`)
- **Location:** `backend/mathmind/verification/lean_backend.py:192-210`
  (`_parse_axioms_output`, short-name fallback at `:194-199`), consumed at
  `:443-448`
- **Category:** Axiom/sorry audit bypass

**Description.** `_parse_axioms_output` accepts a match of either the full
theorem name or its **short name**:

```python
short_name = theorem_name.split(".")[-1]
no_axioms_pat = re.compile(
    rf"'(?:{re.escape(theorem_name)}|{re.escape(short_name)})' does not depend on any axioms")
...
dep_pat = re.compile(rf"'(?:{re.escape(theorem_name)}|{re.escape(short_name)})' depends on axioms:\s*\[([^\]]*)\]", re.DOTALL)
m = dep_pat.search(stdout)
```

The submitted `lean_source` is free to contain its own `#print axioms` command.
If it prints a clean theorem whose short name equals the target's short name
*earlier* in stdout than the appended audit line, the parser returns
`(True, [])` and never sees the real axioms. `has_sorry` is then also left
`False`, because it is only set from the parsed list (`:447-448`).

**Reproduction (end-to-end, no imports beyond the workspace).**

```python
import sys; sys.path.insert(0, "backend")
from mathmind.core.schemas import LeanVerifyRequest
from mathmind.verification.lean_backend import verify_lean_code, scan_forbidden_constructs
src = (
    "def «/-» : Nat := 0\n"          # opens a fake block comment for the scanner
    "axiom bad : False\n"            # hidden from Stage 1
    "def «-/» : Nat := 1\n"          # closes it
    "theorem t : True := trivial\n"
    "#print axioms t\n"             # spoof: 't' is short name of 'Foo.t'
    "namespace Foo\n"
    "theorem t : False := bad\n"
    "end Foo\n"
)
print(scan_forbidden_constructs(src))  # -> (False, [])
art = verify_lean_code(LeanVerifyRequest(
    lean_source=src, theorem_name="Foo.t", expected_statement="False"))
print(art.verified, art.axioms_used, art.unintended_axioms, art.has_sorry)
```

Observed:

```
stage1 scan: (False, [])
verified= True exit= 0 axioms_used= [] unintended= [] statement_matched= True has_sorry= False
```

The same spoof was also demonstrated with a hidden axiom added by `run_cmd`
(`Lean.Elab.Command.liftCoreM <| Lean.addDecl (.axiomDecl ...)`) after the
newline import of `Lean` from LEAN-2, i.e. there are at least two independent
routes.

**Concrete fix.**
1. Match only the **full** name in the axioms output; drop the short-name
   fallback.
2. Strip or reject `#print`/`#check`/`#eval` commands from submitted source
   before appending the audit commands, or append a unique sentinel
   (`#check __audit_marker`) and parse only the output *after* it.
3. Prefer a programmatic audit: a small Lean driver that looks up the target
   constant in the environment and calls `Lean.collectAxioms`, emitting JSON.
   That removes text parsing entirely.

---

### LEAN-4 - The theorem need not be declared in the submitted source

- **Severity:** High (verification artifact misrepresents what was proved)
- **Location:** `backend/mathmind/verification/lean_backend.py:289-290`
  (`theorem_name` validation), `:395-399` (append audit commands),
  `:442-466` (verdict)
- **Category:** Audit integrity

**Description.** `theorem_name` is resolved against the whole elaboration
environment. If it names a theorem from an allowed import (e.g. the project's
own `MathMindLean`), the audit passes even though `lean_source` contains no
proof at all.

**Reproduction.**

```python
art = verify_lean_code(LeanVerifyRequest(
    lean_source="import MathMindLean",
    theorem_name="MathMindLean.add_zero_right",
    expected_statement="forall (n : Nat), n + 0 = n"))
print(art.verified, art.statement_matched, art.axioms_used)
```

Observed:

```
imported-theorem verified= True statement_matched= True exit= 0 axioms= []
```

**Concrete fix.** Require that `theorem_name` is declared in `lean_source`:
parse the source's declaration names (or check the declaration's `SourceInfo`
points into the generated temp file) and reject otherwise. A cheap regex over
`theorem|lemma|def` is better than nothing; a parser is better.

---

### LEAN-5 - Statement verification compares pretty-printed strings, not elaborated terms

- **Severity:** Medium (brittle, false negatives; theoretical false positives via printer ambiguity)
- **Location:** `backend/mathmind/verification/lean_backend.py:159-189`
  (`normalize_lean_statement`), `:450-457` (`_parse_check_signature` and match)
- **Category:** Mathematical correctness of the audit

**Description.** `expected_statement` and the `#check @name` output are
normalized by unicode replacement, whitespace folding and punctuation spacing,
then compared as strings. This is sensitive to pretty-printer choices
(`pp.universes`, `pp.all`, notation, implicit binders, alpha-equivalence,
`fun x => ...` vs `forall x, ...`). The special case `norm_elab != "True"`
(`:456`) shows the check is ad hoc. Different types that print identically
would pass.

**Reproduction (false negative).** A theorem stated with an explicit `∀` and a
different but alpha-equivalent binder name than the expected statement is
rejected even though the types are equal; likewise universe-polymorphic
statements whose `#check` output includes `u_1`.

**Concrete fix.** Elaborate `expected_statement` in the same environment and
compare `Expr`s up to alpha-equivalence (`Lean.Expr.equal` after
`instantiateMVars`, or `isDefEq` in both directions), or generate
`example : <expected> := <theorem_name>` and check it typechecks *and* that
`#check @<theorem_name>` has no extra hypotheses. At minimum compare with
`pp.all = true` on both sides.

---

### LEAN-6 - Comment stripper can be desynchronized by guillemet identifiers

- **Severity:** Medium (Stage-1 bypass; enabling step for LEAN-3)
- **Location:** `backend/mathmind/verification/lean_backend.py:69-127`
  (`strip_lean_comments`), `:130-156` (`scan_forbidden_constructs`)
- **Category:** Lexical audit bypass

**Description.** The stripper understands strings and nested `/- -/` but not
Lean's quoted identifiers `«...»`. An identifier such as `«/-»` makes the
stripper open a block comment that Lean never sees; the matching `«-/»` closes
it. Everything between is invisible to the keyword and dotted-identifier scans.

**Reproduction.**

```python
src = (
    "def «/-» : Nat := 0\n"
    "axiom bad : False\n"
    "def «-/» : Nat := 1\n"
    "theorem use_bad : False := bad\n"
)
print(scan_forbidden_constructs(src))
```

Observed: `(False, [])`, while the same file compiles with `lean` (exit 0).
This is the Stage-1 half of the LEAN-3 bypass.

**Concrete fix.** Tokenize with Lean's own lexer/parser instead of a hand-written
scanner (or at minimum handle `«...»`, char literals `'x'`, and escaped
characters in the scanner). A command-level allowlist over parsed syntax is the
robust solution and also addresses LEAN-1 and LEAN-7.

---

### LEAN-7 - Keyword scan false positives

- **Severity:** Low (usability)
- **Location:** `backend/mathmind/verification/lean_backend.py:29-45`, `:135-138`
- **Category:** Audit ergonomics

**Description.** The scan runs over string-literal contents (strings are
preserved by the stripper) and over broad keywords. `def label := "sorry"` is
rejected; `local`, `scoped`, `notation`, `macro` are rejected even in harmless
forms. Conversely the list omits execution-capable commands (LEAN-1), so the
scan is simultaneously too strict and too weak.

**Concrete fix.** Do the scan on parsed commands, not raw text; check only
command kinds and declaration kinds that matter (axiom/opaque/unsafe/partial/
metaprogramming commands/execution commands).

---

## 4. Module E - `backend/mathmind/engines/recursion.py`

### REC-1 - Any recursive argument containing `floor` is treated as decreasing

- **Severity:** High (circular-reasoning guard false negative)
- **Location:** `backend/mathmind/engines/recursion.py:596-600`
- **Category:** Circular reasoning guard

**Description.** When `arg_sym - call.args[0]` is not an integer, the code
accepts the call as decreasing whenever the argument contains `sp.floor` and
the index symbol:

```python
if call.args[0].has(sp.floor) and arg_sym in call.args[0].free_symbols:
    shifts.append(1)
else:
    unstructured_arg = True
```

`floor(n/2)` decreases, but `floor(n/2) + n` increases for `n > 0`. The
argument is accepted as decreasing, `max_step = 1`, base case `a(0)` is deemed
sufficient, and the recursion is reported well-founded.

**Reproduction.**

```python
from mathmind.engines.recursion import find_recursive_structure
r = find_recursive_structure(sequence=[1], expression="a(n) = a(floor(n/2) + n) + 1")
print(r.well_founded, r.circular_detected, r.base_cases_verified)
```

Observed: `well_founded= True circular= False base_ok= True`.

**Concrete fix.** Only treat a floor argument as decreasing when it is
syntactically `floor(arg_sym / k)` with `k > 1`, or `arg_sym % k` /
`arg_sym // k`, or when `arg_sym - call.args[0]` can be proved positive for
`arg_sym >= 0` (e.g. via `sp.solve_univariate_inequality` / assumptions on a
nonnegative integer symbol). Anything else must set `unstructured_arg = True`.
Add regression cases `a(floor(n/2) + n)` (must be circular) and
`a(floor(n/2))` (must be well-founded).

---

### REC-2 - High-order recurrences accepted on short sequences; order not trimmed; `base_cases_verified` set optimistically

- **Severity:** Medium (overfit inference presented as discovered structure)
- **Location:** `backend/mathmind/engines/recursion.py:323-339` (strict-threshold
  guard), `:342-356` (Berlekamp-Massey fallback), `:361-396` (result),
  `:1016` (`base_cases_verified = True`)
- **Category:** Algorithmic weakness / mathematical correctness

**Description.** When `n_len < 2*order`, an order is accepted if BM happens to
return the same length (`:331-334`), and the BM fallback accepts when
`n_len >= max(2*k_bm, k_bm+1)` (`:345`). For `n_len = 2k` the recurrence is
unique but for `k < n_len < 2k` it is not, and the RREF picks free variables =
0. Trailing zero coefficients are never trimmed, so the reported `order` can be
larger than the effective one. In `find_recursive_structure`, any detected
recurrence sets `base_cases_verified = True`.

**Reproduction.**

```python
from mathmind.engines.recursion import detect_linear_recurrence as d
r = d([1, 2, 4, 8, 15])
print(r.order, r.coefficients)   # -> 4 ['15/8', '0', '0', '0']
r = d([1, 2, 3])
print(r.order, r.coefficients)   # -> 2 ['3/2', '0']
```

`[1,2,4,8,15]` is fitted by an order-4 recurrence from a single verification
equation, and the true effective order is 1 (`a_n = 15/8 a_{n-1}` fits only by
construction).

**Concrete fix.**
- Require `n_len >= 2*order + 1` for automatic acceptance (or hold out at least
  two terms: fit on the first `n_len - 2` and verify the held-out ones).
- After solving, trim trailing zero coefficients and recompute `order`,
  `characteristic_polynomial`, and `base_cases`.
- Do not set `base_cases_verified` in `find_recursive_structure` unless the
  recurrence is minimal and validated on held-out terms.

---

### REC-3 - Sequence terms used as base cases without validating the recurrence

- **Severity:** Medium (ungrounded recursion can be reported well-founded)
- **Location:** `backend/mathmind/engines/recursion.py:603-615` (provided bases),
  `:652-671` (well-founded verdict)
- **Category:** Circular reasoning guard

**Description.** Any supplied sequence supplies `provided_bases[idx]` for
`idx = 0..len(sequence)-1`. The base cases are never checked against the
recurrence, so an unrelated sequence silently grounds a recursion.

**Reproduction.**

```python
r = find_recursive_structure(sequence=[1, 1], expression="a(n) = a(n - 1) + a(n - 2)")
print(r.circular_detected, r.well_founded, r.base_cases_verified)
```

Observed: `circular= False wf= True base= True`, although `[1,1]` does not
satisfy Fibonacci from `a(2)` onward (it does for the first 2 terms, but no
check is made).

**Concrete fix.** Use sequence terms as bases only after forward-evaluating the
recurrence and confirming equality; otherwise report missing base cases. Keep
explicit `a(0) = ...` clauses as first-class bases.

---

### REC-4 - Unsatisfiable fixed-point equation reported as "circular"

- **Severity:** Low (semantics/labelling)
- **Location:** `backend/mathmind/engines/recursion.py:723-748`
- **Category:** Mathematical correctness of classification

**Description.** For `x = x + c` (`c != 0`) the equation simply has no
solution. The code sets `circular_detected = True` and
`well_founded = False`, conflating unsatisfiability with circularity. The
result is `REFUTED`, which is right, but the explanation says "Inconsistent
self-referential equation", while `circular_detected` will be surfaced to users
as a circularity finding.

**Reproduction.** `find_recursive_structure(expression="x = x + 1")` ->
`circular_detected=True`.

**Concrete fix.** Add a separate `unsatisfiable` flag (or set
`circular_detected=False` for this case) and keep the `REFUTED` status with an
accurate explanation.

---

### REC-5 - One circular expression forces the whole result to `REFUTED`

- **Severity:** Low (loses valid partial results)
- **Location:** `backend/mathmind/engines/recursion.py:1215-1221`
- **Category:** Algorithmic weakness

**Description.** If a sequence yields a valid linear recurrence and a
closed form, and an unrelated expression clause is circular, the overall status
becomes `REFUTED` and the valid candidates are still returned but under a
refuted status. Downstream consumers may discard them.

**Concrete fix.** Report per-component statuses (the result already has fields
for each), and use a status that reflects partial success (e.g. `REFUTED` only
if no component is valid; otherwise `INCONCLUSIVE`/`CANDIDATE` with a
`circular_detected` flag).

---

### REC-6 - Unbounded `solve`/`rsolve` calls

- **Severity:** Low (robustness / denial of service)
- **Location:** `backend/mathmind/engines/recursion.py:261` (`rsolve`),
  `:527-537` (`solve` in fixed-point case), `:677` (`rsolve`), `:778` (`solve`)
- **Category:** Algorithmic weakness

**Description.** SymPy's `solve`/`rsolve` can take extremely long on adversarial
input; there is no timeout, iteration budget or cancellation check around them.
`FindRecursiveStructureInput` (`core/schemas.py:171-175`) does not bound sequence
length or matrix size.

**Concrete fix.** Run the whole engine under a wall-clock budget (the platform
already has `BudgetExceededError`), check the cancellation token between heavy
steps, and cap input sizes (sequence length, matrix dimension) at the schema.

---

## 5. Module F - `backend/mathmind/engines/counterexample.py`

### CEX-1 - Vacuous `CANDIDATE`: premises never hold but the exhaustive flag grants support

- **Severity:** High (zero-evidence claim presented as supported)
- **Location:** `backend/mathmind/engines/counterexample.py:959-969`
  (`exhaustive_checked`), `:1278-1292` (`CANDIDATE` branch)
- **Category:** Mathematical correctness of epistemic status

**Description.** `exhaustive_checked` is set from the atlas index count alone.
The classification `elif symbolic_identity or exhaustive_checked: status =
CANDIDATE` does not require that a single instance satisfied the premises.
`_test_graph` increments `tested_instances` only after premises pass, so a
conjecture with impossible premises yields 0 tested instances and still
`CANDIDATE` with the explanation "No counterexamples found across 0 tested
instances".

**Reproduction.**

```python
from mathmind.engines.counterexample import attack_conjecture
g = attack_conjecture(conjecture="n > 100 => bipartite", domain="graph", trials=20)
print(g.verification_status, g.tested_instances, g.exhaustive_checked)
```

Observed: `CANDIDATE 0 True`.

**Concrete fix.** Require `tested_instances > 0` (ideally
`valid_instances > 0`) for `CANDIDATE`; otherwise `INCONCLUSIVE` with a
"premises never satisfied" limitation. Consider treating the result as
vacuously true only if the user explicitly asks for vacuous semantics.

---

### CEX-2 - Equality decided by 1e-12 float tolerance even for exact rationals

- **Severity:** Medium (missed counterexamples)
- **Location:** `backend/mathmind/engines/counterexample.py:176-183`
- **Category:** Mathematical correctness

**Description.**

```python
diff = sp.simplify(lhs_val - rhs_val)
if op == "==":
    if diff == 0:
        return True
    if diff.is_number:
        return abs(complex(sp.N(diff))) < 1e-12
```

Any exact nonzero numeric difference smaller than `1e-12` is reported as
equality. For an equation with a constant nonzero offset this makes every
instance "valid", so the conjecture is never refuted.

**Reproduction.**

```python
r = attack_conjecture(conjecture="x = x + 1/10000000000000", domain="integers")
print(r.verification_status, r.refuted, r.counterexamples_found)
```

Observed: `EXPERIMENTAL False 0` - but the equation is unsatisfiable and should
be `REFUTED`.

**Concrete fix.** If `diff` is exact (`Rational`/`Integer`, no `Float` atoms),
compare `diff == 0` exactly. Apply the tolerance only when `diff.has(sp.Float)`.

---

### CEX-3 - "Minimal" counterexample is only the smallest observed; no shrinking

- **Severity:** Medium (overclaim in output field `minimal_counterexample`)
- **Location:** `backend/mathmind/engines/counterexample.py:736-747`
  (`_scalar_minimality_key`), `:1231-1243` (selection)
- **Category:** Counterexample minimization

**Description.** The code sorts collected witnesses by a heuristic key and
returns the first. No smaller candidate is re-tested, so a smaller true
counterexample that was never sampled is missed while the returned witness is
labelled minimal.

**Reproduction.**

```python
r = attack_conjecture(conjecture="x > 6 => x^2 > 2000", domain="integers",
                      search_bound=5, trials=0)
print(r.minimal_counterexample.assignment)
```

Observed: `{'x': 40}`, although `x = 7` already violates the conjecture
(`49 < 2000`); 7 is outside the bound and not sampled, 40 comes from the
boundary list.

**Concrete fix.** Implement an actual shrink loop over the witness (for scalars,
coordinate-wise move toward 0 halving the magnitude; for graphs, delete edges/
vertices; for matrices, reduce entries/dimension), re-evaluating the conjecture
after each step and keeping the last true witness. If only selection is done,
rename the field to `smallest_observed_counterexample` and say so in the
docstring.

---

### CEX-4 - `verified_on_restricted_sample` is hardcoded `True`; the restriction is never re-run

- **Severity:** Medium (unsupported evidence claim)
- **Location:** `backend/mathmind/engines/counterexample.py:819-863`
  (field at `:857`)
- **Category:** Evidence integrity

**Description.** Every suggested condition gets `verified_on_restricted_sample
= True`, but the restricted conjecture is never evaluated. `retention_ratio`
counts already-valid samples satisfying the condition, and
`eliminated_counterexamples` counts how many observed witnesses violate it.
No sample satisfying `premise + condition` but not previously tested is ever
checked, and no witness is re-tested against the restricted statement.

**Concrete fix.** Either re-run the search (bounded) for each suggested
restriction and set the flag from the result, or rename the field to something
honest like `consistent_with_observed_sample` and set it from an explicit
consistency check.

---

### CEX-5 - `symbolic_identity` declared without proving denominators are nonzero

- **Severity:** Medium (identity may fail on the domain)
- **Location:** `backend/mathmind/engines/counterexample.py:1183-1202`
- **Category:** Mathematical correctness

**Description.** After `diff = simplify(lhs - rhs)`, if `diff == 0` and no
counterexample was collected, the conjecture is declared a symbolic identity.
Denominator roots are probed only where `sp.solve` finds them (and at most four
roots). If the denominator's zeros are not found by `solve`, poles are silently
excluded from the domain and the identity is claimed globally. Example family:
`(x^5 - x - 1)/(x^5 - x - 1) = 1` - the denominator has a real root that `solve`
may not return in closed form.

**Concrete fix.** When `diff == 0`, require each denominator `d` to be proven
nonzero (or add the pole conditions to `holding_conditions` and refuse to set
`symbolic_identity` if poles exist in the domain). Use
`sp.solve(den, sym, domain=sp.S.Reals)` plus numeric root finding
(`sp.nroots`) as a fallback, and test each root.

---

### CEX-6 - Ordering comparisons via float with ±1e-12 slack

- **Severity:** Low (edge misclassification)
- **Location:** `backend/mathmind/engines/counterexample.py:187-203`
- **Category:** Mathematical correctness

**Description.** `<`, `<=`, `>`, `>=` are evaluated after conversion to double
with a fixed 1e-12 slack. For exact rational values that differ by less than
the slack, a true strict relation is reported false (spurious counterexample)
and a false non-strict relation is reported true (missed counterexample).

**Concrete fix.** Compare exact SymPy values directly when both are exact
(`l_val.is_number and not l_val.has(sp.Float)`), using `sp.Lt`/`sp.Le`
evaluation; only convert to float for `Float`/transcendental values, and
document the tolerance.

---

### CEX-7 - Undefined/singular evaluations counted as refutations

- **Severity:** Low (semantics)
- **Location:** `backend/mathmind/engines/counterexample.py:270-278`
- **Category:** Mathematical correctness

**Description.** If either side is `zoo`, `nan`, or infinite, or a
`ZeroDivisionError` occurs, the clause returns `False`, i.e. a counterexample.
For `1/x > 0` at `x = 0` the engine records a witness at the singularity. That
is defensible under a literal reading but differs from the usual convention
that the statement is only asserted where both sides are defined.

**Concrete fix.** Return a distinct "undefined" state and either skip it or
report it separately (with an explicit `x != 0` domain premise when the user
intends the punctured domain).

---

### CEX-8 - Restriction analysis uses the unsorted first 25 witnesses; counts are inconsistent

- **Severity:** Low (efficiency/consistency)
- **Location:** `backend/mathmind/engines/counterexample.py:820-836`,
  `:1245-1253`, `:1353`
- **Category:** Algorithmic weakness

**Description.** `counterexamples_found` is the full count, but
`_suggest_weakest_restrictions` receives `collected_ces[:25]` in *collection*
order (duplicates included), while the minimal witness is selected after
sorting. A distinct witness can be excluded from restriction analysis because
earlier duplicates filled the window; `total_counterexamples` inside the
suggestions is then 25, not the real count.

**Concrete fix.** Deduplicate witnesses (by assignment), sort by the minimality
key, and pass a principled subset; report the subset size explicitly.

---

## 6. Module G - `backend/mathmind/engines/abstraction.py`

### ABS-1 - Unrecognized transferred statement is declared valid

- **Severity:** High (false mathematical claim)
- **Location:** `backend/mathmind/engines/abstraction.py:1332-1336`
- **Category:** Mathematical correctness / statement integrity

**Description.** The fallback for any statement not matching a known pattern:

```python
else:
    valid = abstraction_holds
    checked = n
    explanations.append("Validated via structural axiom compliance.")
```

The abstract structure's validity says nothing about an arbitrary statement.

**Reproduction.**

```python
from mathmind.engines.abstraction import transfer_verified_result
x = transfer_verified_result(abstract_statement="1 = 2",
                             concrete_problem={"modulus": 5},
                             abstraction_name="Field")
print(x.valid_in_concrete, x.verification_status)
```

Observed: `True CANDIDATE`.

**Concrete fix.** Unrecognized statements must produce `INCONCLUSIVE` (or raise
`UnsupportedNotationError`), never `valid=True`. The result status should
distinguish "not checked" from "checked and valid".

---

### ABS-2 - Metric/relation/topology transfer ignores the statement

- **Severity:** High (statement not checked; validity tied to an unrelated axiom)
- **Location:** `backend/mathmind/engines/abstraction.py:1338-1358`
- **Category:** Mathematical correctness / statement integrity

**Description.** For `metric`, `valid = bool(tri_ax and tri_ax.satisfied)`; for
`relation` and `topology`, `valid = abstraction_holds`. The actual transferred
statement is never parsed or tested. E.g. `"d(x,y) <= 0"` is reported valid for
any genuine metric space because the triangle inequality holds, although the
statement is false for distinct points.

**Concrete fix.** Parse the statement and check it against the concrete
structure, or refuse to transfer statements outside the supported pattern set
(return `INCONCLUSIVE` with an explanation). Never substitute a different
axiom's truth value for the statement.

---

### ABS-3 - `preserved_properties` lists guarantees of an unsatisfied abstraction

- **Severity:** Medium (misleading mathematical claim)
- **Location:** `backend/mathmind/engines/abstraction.py:1116-1124`
- **Category:** Mathematical correctness

**Description.** `preserved = chosen_cls.guaranteed_properties` regardless of
`chosen_cls.satisfied`. Since the default choice can be an unsatisfied
classification (when nothing is satisfied, `classifications[0]`) and explicit
targets can be unsatisfied, the output can claim `Field` properties such as
`multiplicative_inverses` and `zero_divisor_free` for `Z/6Z`.

**Reproduction.**

```python
a = abstract_problem(problem={"modulus": 6}, target_structures=["Field"])
print(a.chosen_abstraction, a.verification_status, a.preserved_properties)
```

Observed: `Field REFUTED ['additive_abelian_group', 'multiplicative_abelian_group_nonzero',
'distributivity', 'zero_divisor_free', 'multiplicative_inverses']`.

**Concrete fix.** `preserved_properties` should be exactly the axioms verified
satisfied (`[ax.axiom for ax in chosen_cls.axioms if ax.satisfied]`), and
everything else should appear as missing/lost. If the structure is unsatisfied,
say so prominently.

---

### ABS-4 - `VectorSpace` axioms marked satisfied without checking them

- **Severity:** Medium (unjustified classification)
- **Location:** `backend/mathmind/engines/abstraction.py:914-953`
- **Category:** Mathematical correctness

**Description.** With no vectors (`:918-932`), the function returns
`VectorSpace` satisfied with "Declared vector space structure", "Scalar closure
over field", "Vector/scalar distributivity" all `True`. With vectors and no
modulus (`:946-953`), `additive_abelian_group`, `scalar_identity` and
`distributivity` are set `satisfied=same_dim` - i.e. they are claimed true iff
the vectors have equal length. Closure of the supplied set under addition and
scalar multiplication is never checked (e.g. `[[1,0],[0,1]]` is not closed
under addition as a set, yet is classified a vector space).

**Concrete fix.** Either (a) explicitly classify the *ambient* space and say so
("vectors are elements of Q^n / GF(p)^n"), checking only what is checked, or
(b) verify the actual subspace axioms: zero in the set, closure under addition,
closure under scalar multiplication, for the provided finite set (treating it
as a generating set if that is the intent). Do not set
`satisfied=True` without a check. For `modulus`, also reduce entries mod p.

---

### ABS-5 - `counterexample_eliminated` is set algebra, not a check

- **Severity:** Medium (unsupported claim)
- **Location:** `backend/mathmind/engines/abstraction.py:1486-1496`
- **Category:** Evidence integrity

**Description.**

```python
counterexample_eliminated = bool(
    counterexample is not None and (set(missing_axioms) & refined_props or bool(added_axioms)))
```

This says only that the refined structure has some property related to the missing list;
it never tests the witness against the refined structure. Any counterexample plus any
added axiom yields `True`.

**Concrete fix.** Re-classify the counterexample under the refined structure (or
re-evaluate the specific failing axiom on the witness) and set the flag from that result;
otherwise report it as a heuristic annotation, not a boolean fact.

---

### ABS-6 - Metric axioms decided in floating point

- **Severity:** Low
- **Location:** `backend/mathmind/engines/abstraction.py:720-781` (conversion
  `:728`, tolerance `:729`)
- **Category:** Mathematical correctness

**Description.** A rational distance matrix is converted to `float` with
`tol = 1e-9`. A matrix violating the triangle inequality by less than `1e-9`
is classified as `MetricSpace`. Conversely exact equalities within tolerance are
treated as equal.

**Concrete fix.** Keep exact SymPy values for exact inputs and compare exactly;
use the tolerance only when the input contains floats, and record it in the output.

---

### ABS-7 - `UndirectedGraph` classification does not check what it advertises

- **Severity:** Low
- **Location:** `backend/mathmind/engines/abstraction.py:852-911` (checks
  `:873-876`, satisfied `:899`, `:906`)
- **Category:** Mathematical correctness

**Description.** `_STRUCTURE_PROPERTIES["UndirectedGraph"]` lists
`finite_vertices`, `symmetric_edges`, `irreflexive_simple_edges`, but
`ug_checks` only contains `finite_vertices` and `irreflexive_simple_edges`.
`symmetric_edges` is implicitly guaranteed by using `nx.Graph`; the axiom list is
incomplete. Empty-graph connectedness is reported `True` while
`number_connected_components` is 0 elsewhere in the codebase.

**Concrete fix.** Add an explicit `symmetric_edges` check (or remove it from the
declared properties), and decide/document the empty-graph convention.

---

### ABS-8 - No size caps on carrier/relation inputs

- **Severity:** Low (denial of service)
- **Location:** `backend/mathmind/engines/abstraction.py:229-381` (associativity
  is O(n^3), two-op checks O(n^3)), `:643-652` (transitivity is O(|R|^2),
  O(n^4) for the full relation)
- **Category:** Algorithmic weakness

**Description.** `AbstractProblemInput` (`core/schemas.py:189-192`) accepts an
arbitrary problem dict; a Cayley table of size n costs n^3 and a dense relation
n^4. A 2000-element table would hang the engine.

**Concrete fix.** Enforce a carrier-size cap (e.g. 64 for tables, 256 for
relations) in the engine or the schema and return `UnsupportedNotationError`
beyond it.

---

## 7. Module H - `backend/mathmind/engines/experiment.py`

### EXP-1 - Predicate labelled `CANDIDATE` as "exhaustive" although failed rows were never tested

- **Severity:** Medium (overstated evidence)
- **Location:** `backend/mathmind/engines/experiment.py:337-353`
  (`exhaustive_completed`), `:450-451` (failed evaluations skipped),
  `:552-555` (predicate `CANDIDATE`)
- **Category:** Mathematical correctness of epistemic status

**Description.** `exhaustive_completed` refers to the *parameter grid*, but
predicates are evaluated only on rows whose expression evaluation succeeded
(`predicate_bindings`). Rows that raised are silently absent, yet
`pred_fail == 0 and experiment_type == "bounded_exhaustive" and
exhaustive_completed` yields `CANDIDATE` with
`exhaustive_python_checked=True`.

**Reproduction.**

```python
e2 = run_experiment(experiment_type="bounded_exhaustive", expression="1/x",
                    parameters={"x": {"min": -3, "max": 3, "step": 1, "type": "int"}},
                    predicate="x != 0")
print(e2.summary.exhaustive_completed, e2.summary.failed_evaluations,
      e2.summary.predicate_pass_count, e2.verification_status)
```

Observed: `True 1 6 CANDIDATE` - `x = 0` was never tested against `x != 0`.

**Concrete fix.** Evaluate the predicate on the raw binding grid independently of expression
success, or track skipped rows and refuse the "exhaustive" label (and `CANDIDATE`) when any
grid point was not tested.

---

### EXP-2 - Equation-holding tolerance applied to exact values

- **Severity:** Medium (missed violations)
- **Location:** `backend/mathmind/engines/experiment.py:420-422`
- **Category:** Mathematical correctness

**Description.** `if raw_val == 0 or (isinstance(json_val, float) and
abs(json_val) < 1e-11): eq_hold_count += 1`. An exact residual `1e-12` is
counted as holding.

**Concrete fix.** Count as holding only `raw_val == 0` when the substituted value is exact;
use the tolerance only when `raw_val.has(sp.Float)`.

---

### EXP-3 - `EXPERIMENTAL` status with zero evaluations

- **Severity:** Low
- **Location:** `backend/mathmind/engines/experiment.py:519-520` (default status)
- **Category:** Epistemic labelling

**Description.** An empty parameter grid (`min > max`) produces zero bindings; the result is
`EXPERIMENTAL` with no explanation and no evidence of anything.

**Reproduction.**

```python
e = run_experiment(experiment_type="symbolic_sweep", expression="n = n",
                   parameters={"n": {"min": 5, "max": 1, "type": "int"}})
print(e.summary.total_evaluations, e.verification_status)  # -> 0 EXPERIMENTAL
```

**Concrete fix.** If no binding could be evaluated, return `INCONCLUSIVE` and add a
limitation ("empty parameter grid").

---

### EXP-4 - `budget_cap` is dead code

- **Severity:** Low
- **Location:** `backend/mathmind/engines/experiment.py:297`, `:461`
- **Category:** Code correctness

**Description.** `eval_rows = predicate_bindings[: max(budget_cap, len(predicate_bindings))]`
always equals `predicate_bindings`, so the cap never applies.

**Concrete fix.** Use `min(budget_cap, len(predicate_bindings))` if a cap is intended, or delete
the variable and the comment.

---

### EXP-5 - Float grid generation can duplicate or drop endpoints

- **Severity:** Low
- **Location:** `backend/mathmind/engines/experiment.py:130-139`
- **Category:** Reproducibility

**Description.** `np.arange(low, high + 1e-12, step)` is not guaranteed to include `high`
(or may include values just past it), and 10-digit rounding can collapse distinct points.
`np.linspace(low, high, max(2, count))` returns duplicates when `low == high`.

**Concrete fix.** Build grids with `np.linspace`-based arithmetic or explicitly append the
endpoint if `math.isclose(vals[-1], high)` fails; deduplicate.

---

### EXP-6 - Undecided Boolean relations serialized as `False`

- **Severity:** Low
- **Location:** `backend/mathmind/engines/experiment.py:168-169`
- **Category:** Mathematical correctness

**Description.** For a `sp.Basic` Boolean, `bool(val == sp.true)` returns `False` for an
undecided relational (e.g. `x >= 0` with `x` unsubstituted), silently reporting "false"
instead of "unknown".

**Concrete fix.** Map `sp.true` -> True, `sp.false` -> False, anything else -> `str(val)` or None.

---

### EXP-7 - Infinite values counted as successes

- **Severity:** Low
- **Location:** `backend/mathmind/engines/experiment.py:414-416`
- **Category:** Mathematical correctness

**Description.** Only `zoo`/`nan` are treated as failures. `oo` is counted successful,
serialized to the string `"oo"`, and excluded from numeric statistics without a record.

**Concrete fix.** Treat `oo`/`-oo` as failed or record them explicitly in the summary.

---

## 8. Cross-cutting observations

1. **String-level auditing is the common root of the Lean issues.** LEAN-1,
   LEAN-2, LEAN-3, LEAN-6 and LEAN-7 all stem from deciding properties of Lean
   code by regex/substring over text. Moving to Lean's own parser and
   environment API would eliminate five findings at once.
2. **Optimistic booleans.** Several output fields are set from intent rather
   than from the check they name: `verified_on_restricted_sample` (CEX-4),
   `counterexample_eliminated` (ABS-5), `preserved_properties` (ABS-3),
   `base_cases_verified` (REC-2), `exhaustive` predicate support (EXP-1),
   `minimal_counterexample` (CEX-3). A useful invariant: *a flag may only be
   computed by the same code path that performs the corresponding check*.
3. **Tolerances leaking into exact domains.** CEX-2, CEX-6, ABS-6 and EXP-2 all
   convert exact SymPy values to floats before comparison. Exact inputs should
   be compared exactly; the tolerance should be an explicitly-labelled
   fallback for float inputs.
4. **Finite evidence presented as structure.** REC-2/REC-3 (recurrence from a
   short prefix), CEX-1 (vacuous CANDIDATE), EXP-1 (exhaustive claim) are all
   the same pattern: a bounded observation upgraded to a structural claim.
5. **Verification backend is the trust anchor and the weakest link.** Modules
   E-H only ever emit `CANDIDATE`/`EXPERIMENTAL`, so the Lean backend is what
   upgrades anything to `VERIFIED`. The confirmed `verified=True` on a proof
   of `False` (LEAN-3 + LEAN-6) must be treated as release-blocking.

## 9. Suggested remediation order

1. **LEAN-3** (exact-name axiom matching, parse only after a sentinel) and
   **LEAN-6** (parser-based Stage 1) - closes the demonstrated false verification.
2. **LEAN-1** (forbid execution commands; sandbox the Lean worker) - closes
   host code execution.
3. **LEAN-2** (`import` across newlines) and **LEAN-4** (theorem must be
   declared in source).
4. **REC-1** (floor guard) - the only High in Modules E-H.
5. **ABS-1/ABS-2** (never transfer an unchecked statement as valid), **CEX-1**
   (no CANDIDATE on zero tested instances).
6. All Medium findings, then the Low ones.

---

## Appendix A - Probe evidence

All probes were run on 2026-12-19 with
`.venv\Scripts\python.exe` (repo root) and `lean`/`lake` from
`C:\Users\davea\.elan\bin` (Lean 4.37.0). Scripts live under
`C:\Users\davea\AppData\Local\Temp\opencode`.

| Probe | Input | Observed |
|-------|-------|----------|
| REC-1 | `find_recursive_structure(sequence=[1], expression="a(n) = a(floor(n/2) + n) + 1")` | `well_founded=True circular=False base_ok=True` |
| REC-2 | `detect_linear_recurrence([1,2,4,8,15])` | `order=4 coefficients=['15/8','0','0','0']` |
| REC-2 | `detect_linear_recurrence([1,2,3])` | `order=2 coefficients=['3/2','0']` |
| REC-3 | `find_recursive_structure(sequence=[1,1], expression="a(n) = a(n-1) + a(n-2)")` | `circular=False wf=True base=True` |
| CEX-1 | `attack_conjecture("n > 100 => bipartite", domain="graph", trials=20)` | `CANDIDATE tested=0 exhaustive=True` |
| CEX-2 | `attack_conjecture("x = x + 1/10000000000000", domain="integers")` | `EXPERIMENTAL refuted=False ces=0` |
| CEX-3 | `attack_conjecture("x > 6 => x^2 > 2000", domain="integers", search_bound=5, trials=0)` | `minimal={'x': 40}` (x=7 is smaller and violates) |
| ABS-1 | `transfer_verified_result("1 = 2", {"modulus": 5}, abstraction_name="Field")` | `valid=True CANDIDATE checked=5` |
| ABS-3 | `abstract_problem({"modulus": 6}, target_structures=["Field"])` | `Field REFUTED preserved=[... 'zero_divisor_free', 'multiplicative_inverses']` |
| EXP-1 | `run_experiment("bounded_exhaustive", "1/x", x in -3..3, predicate="x != 0")` | `exhaustive=True failed=1 pred_pass=6 CANDIDATE` |
| EXP-3 | `run_experiment("symbolic_sweep", "n = n", n in 5..1)` | `total=0 EXPERIMENTAL` |
| LEAN-1 | `#eval IO.FS.writeFile ...` + valid theorem through `verify_lean_code` | `verified=True`, file written |
| LEAN-2 | `scan_forbidden_constructs("import\nMathlib.Tactic\n")` | `(False, [])`; `import\nInit` compiles (exit 0) |
| LEAN-3/6 | hidden `axiom bad : False` via `«/-»`/`«-/»` + `#print axioms t` spoof + `Foo.t : False` | Stage 1 `(False, [])`; `verify_lean_code` -> `verified=True axioms=[] has_sorry=False` |
| LEAN-3 alt | newline `import Lean` + `run_cmd ... addDecl axiomDecl` + same spoof | `verified=True` |
| LEAN-4 | `lean_source="import MathMindLean"`, `theorem_name="MathMindLean.add_zero_right"` | `verified=True statement_matched=True axioms=[]` |

## Appendix B - Test status at review time

```
.venv\Scripts\python.exe -m pytest tests\mathematical\test_engines_e_to_h.py -q
4 passed in 2.34s
```

The four E-H tests pass, including the existing circular-decomposition checks
(`a(n) = a(n) + 1`, ungrounded Fibonacci) that REC-1's `floor` variant evades.
No existing test covers the `floor` argument, short-sequence recurrence
overfitting, vacuous graph premises, transfer fallback statements, or any of
the Lean audit bypasses above; regression tests for each are recommended with
the fixes.
