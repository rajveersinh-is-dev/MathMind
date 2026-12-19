# Wave 1 Mathematical Review — Modules A–D

**Reviewer role:** Mathematical researcher (Modules A–D)
**Scope:** `backend/mathmind/engines/structure.py`, `representation.py`, `invariant.py`, `analogy.py`, and `MATHEMATICAL_METHODS.md` (§1–§4).
**Environment:** Windows, Python 3.15.2, SymPy 1.14.0, project venv `.venv`. All probes below were executed against the real code in that environment.
**Method:** Full static read of the four engines plus the sandbox/fingerprint helpers they depend on, followed by executed probes for every claim marked “verified”.
**Source changes:** None. This document is the only artifact written.

---

## Severity legend

| Severity | Meaning in this review |
|---|---|
| **Critical** | A strong verdict is *mathematically false* (e.g. `EXACT_ISOMORPHISM` or `REFUTED` where the truth is the opposite), or untrusted input can execute arbitrary code. |
| **High** | A computed value/invariant is wrong, or an input is silently misclassified in a way that changes downstream results. |
| **Medium** | A heuristic is presented as a verified fact, a relation label is mathematically inappropriate, or a real edge case produces wrong output. |
| **Low** | Reporting/naming/metadata inaccuracy, performance weakness, or an under-claim with no wrong output. |

## Summary

| File | Critical | High | Medium | Low | Total |
|---|---:|---:|---:|---:|---:|
| `structure.py` | 1 | 2 | 5 | 4 | 12 |
| `representation.py` | 1 | 3 | 8 | 5 | 17 |
| `invariant.py` | 0 | 2 | 8 | 4 | 14 |
| `analogy.py` | 1 | 3 | 7 | 4 | 15 |
| **Total** | **3** | **10** | **28** | **17** | **58** |

The three most important findings:

1. **ANA-01** (`analogy.py:862–867`): equal (rounded) eigenvalue signatures are classified as `EXACT_ISOMORPHISM`. Equal spectra do **not** imply similarity; a verified counterexample is given below.
2. **STR-01** (`structure.py:502–532`): a non-zero `sympy.simplify` result is treated as a proof of non-equivalence and the pair is labelled `REFUTED`, with a “counterexample” that is never evaluated.
3. **REP-01** (`representation.py:349–353`): user-supplied strings are passed to `sp.sympify`, bypassing `core/sandbox.py`; this executes arbitrary Python (verified).

---

# 1. `backend/mathmind/engines/structure.py`

## STR-01 — Critical — `check_symbolic_equivalence` turns “simplify did not prove zero” into `REFUTED`

**Location:** `structure.py:502–532` (witness construction `516–519`); docstring claim `443–448`.

**Claim in code:** after the numerical pre-check,
```python
simplified = sp.simplify(diff)
if simplified == 0 or getattr(simplified, "equals", lambda x: False)(0):
    return CANDIDATE, ...
...
return REFUTED, EvidenceItem(kind="counterexample", ...)
```
The `REFUTED` branch is taken whenever `simplify` returns a non-zero expression and `equals(0)` returns `None`/`False`. A non-zero normal form is **not** a proof of non-equivalence: `simplify` is a rewriting heuristic, not a decision procedure.

**Counterexample (verified):** `asin(x) + acos(x)` vs `π/2`.

```
>>> check_symbolic_equivalence(asin(x)+acos(x), pi/2)
status:  VerificationStatus.REFUTED
desc:    Expressions are not symbolically equivalent: simplify(lhs - rhs) = acos(x) + asin(x) - pi/2
counterexample: {'simplified_diff': 'acos(x) + asin(x) - pi/2', 'x': '2'}
numerical_trials: 8
```
But `asin(x) + acos(x) - π/2` is identically `0` on the principal branch: the eight numerical test points all evaluate to `~1e-125` (machine zero), and `simplify` merely fails to reduce it. The reported witness `x = 2` is not a counterexample at all (`asin(2)+acos(2) = π/2`).

The evidence is worse than the status: the “counterexample” is fabricated from `_TEST_PRIMES` (`516–519`) without evaluating the difference at those values. Any consumer that trusts `counterexample` receives a false witness.

**Fix:**
- Only return `REFUTED` when the difference is *proved* non-zero: a non-zero numeric constant, a verified numerical witness (evaluate `diff` at the witness with high precision and require a mismatch far above the error bound), or a symbolic proof (e.g. `sp.solve(diff, *symbols)` producing a non-empty solution set that excludes identity, or a factor that is a non-zero constant).
- Otherwise return `INCONCLUSIVE`.
- Never attach `witness_subs` as `counterexample` unless it was evaluated and shown to mismatch.
- `equals(0) == True` is itself a numeric heuristic in SymPy; use it only to upgrade to `CANDIDATE`, never as the sole basis for `REFUTED`.

## STR-02 — High — Numerical pre-check is floating-point based and silently assumes the complex principal branch

**Location:** `structure.py:472–500`; `_TEST_PRIMES` `63–72`.

Two distinct problems:

1. **Float soundness.** `lhs_expr.evalf(subs=subs)` is evaluated in double precision and compared with a relative tolerance of `1e-7` (`485`). For expressions with catastrophic cancellation (e.g. high-degree polynomials or differences of nearly equal large terms), a true identity can exceed that tolerance and be returned as `REFUTED`. The check is advertised as a “sound refutation filter” in `MATHEMATICAL_METHODS.md:16`, but double-precision evaluation is not sound.
   *Fix:* evaluate with `sp.N(..., 50)` (or exact `subs` + `doit` for rational functions) and require a mismatch of many orders of magnitude before refuting.
2. **No domain/assumptions.** Symbols are created with default (complex, commutative) assumptions. Branch-dependent identities (`log(x*y)` vs `log(x)+log(y)`, `sqrt(x**2)` vs `x`) are refuted at negative test points even when the intended domain is `x, y > 0`. This is mathematically defensible over ℂ but the engine never records the intended domain, so the `REFUTED` verdict is ambiguous.
   *Fix:* add an assumptions/domain parameter; report the evaluated domain in the evidence; for positive-domain identities use `sp.Symbol(..., positive=True)`.

## STR-03 — High — Equations containing any function call are misclassified as recurrences

**Location:** `structure.py:265–269`; regex at `62`.

`_RECURRENCE_CALL_RE = r"\b([A-Za-z][A-Za-z0-9_]*)\s*\(\s*([A-Za-z]\w*)\s*(?:[+-]\s*\d+)?\s*\)"` matches *any* `f(x)`-shaped call. Therefore `detect_domain` classifies:

```
'y = sin(x)'        -> recurrence      (verified)
'f(x) = x**2 + 1'   -> recurrence      (verified)
'a(n+1) = a(n) + 1' -> recurrence      (correct)
'x = y + 1'        -> equation        (correct)
```

For `y = sin(x)` the recurrence branch then records `recurrence_calls = [{'func': 'sin', 'index_var': 'x'}]` (`793–794`), which is mathematically meaningless, and downstream recurrence consumers receive a non-recurrence object.

**Fix:** require evidence of a recurrence: at least two distinct shift offsets of the *same* function (`a(n)` and `a(n+1)`), or explicit `coefficients`/`initial_conditions`. A single call should stay in the `equation` domain. Do not treat named elementary functions (`sin`, `log`, …) as recurrence kernels.

## STR-04 — Medium — Undirected adjacency matrices are read only from the upper triangle

**Location:** `structure.py:598–611` (condition `if directed or i <= j:` at `609`).

For an undirected graph the loop discards every edge with `i > j`, so a lower-triangular adjacency silently loses edges (verified):

```
_parse_graph({'adjacency': [[0,0],[1,0]]}) -> []
_parse_graph({'adjacency': [[0,1],[0,0]]}) -> [(0,1)]
```

**Fix:** for undirected input either require symmetry (`adj == adj.T`, raising otherwise) or add the edge when `adj[i][j] != adj[j][i] != 0`, e.g. `if adj[i][j] or (not directed and adj[j][i])` with `i <= j`.

## STR-05 — Medium — `symmetry_group_generators` is not a generating set

**Location:** `structure.py:376–433` (transpositions `405–411`, single cyclic shift `413–422`, single permutation `424–431`).

The function returns some invariant permutations, not generators of the stabilizer:
- transpositions that happen to be in the stabilizer are collected, but products such as `(x z)(y w)` are never added;
- if no transposition is found, at most **one** cyclic shift or one permutation is returned.

**Counterexample (verified):** the Vandermonde product
`Δ = (x1-x2)(x1-x3)(x1-x4)(x2-x3)(x2-x4)(x3-x4)` is invariant exactly under `A4` (order 12). The function returns `[{x1:x3, x2:x4, x3:x1, x4:x2}]`, which generates a group of order **2**, not `A4`.

`MATHEMATICAL_METHODS.md:15` advertises “symmetry group generators”, and `invariant.py:878` consumes this for its algebraic-invariant candidates.

**Fix:** compute the stabilizer by orbit/closure over the checked permutations (or use a proper group algorithm), and return a verified generating set plus the generated group order. If only examples are computed, rename the field `symmetry_examples` and document the bound.

## STR-06 — Medium — `is_symmetric` collapses “unknown” to `False`

**Location:** `structure.py:864`.

`bool(mat.equals(mat.T))`: `Expr.equals` returns `None` when it cannot decide, and `bool(None) == False`. A symbolic matrix whose symmetry is undecidable is reported as non-symmetric. `mat.equals` is also a numerical heuristic in the undecidable case.

**Fix:** use a tri-state (`True/False/None`) and prefer the structural test `mat == mat.T` (exact) before any heuristic.

## STR-07 — Medium — “Canonical form” is a heuristic normal form; equal expressions can get different fingerprints

**Location:** `structure.py:360–373` (`_safe_canonical_sympy`), used at `686–695`; fingerprint at `1008`.

`_safe_canonical_sympy` expands only when every `Pow` exponent is ≤ 25 and `count_ops ≤ 120`, and keeps the expanded form only if it stays ≤ 512 ops. Two mathematically equal expressions on opposite sides of those thresholds get different canonical strings and thus different SHA-256 fingerprints. Trig identities, rational-function normalization and factor/expand variants are not reconciled at all. Since fingerprints are the cycle-avoidance key in `representation.py` and the exact-match key in retrieval (`knowledge/similarity.py:35–40`), “canonical” overstates what this is.

**Fix:** document the fingerprint as *syntactic after bounded expansion* rather than canonical; for dedup/equivalence use `check_symbolic_equivalence` on collisions, not the fingerprint alone.

## STR-08 — Medium — `compare_with` is silently ignored for most domains

**Location:** `structure.py:980–998`.

For matrix/graph/sequence/recurrence/set_relation inputs, `compare_with` only appends a `known_limitations` string (`982–984`); the candidate is still emitted with `score = 1.0` and status `CANDIDATE`. The caller asked for an equivalence check and got a success-looking result without any check.

**Fix:** either reject unsupported `compare_with` combinations, or return `INCONCLUSIVE` for the candidate; do not leave `score = 1.0`.

## STR-09 — Low — Candidate score is `1.0` for `INCONCLUSIVE`

**Location:** `structure.py:1031`.

`score=1.0 if status != VerificationStatus.REFUTED else 0.0` gives a perfect score to an undecided comparison.

**Fix:** map `CANDIDATE → 1.0`, `INCONCLUSIVE → 0.5` (or `None`), `REFUTED → 0.0`.

## STR-10 — Low — Combinatorics rewriting over-matches `C(...)`/`P(...)`

**Location:** `structure.py:187–231`.

Any `C(...)`/`P(...)` is treated as binomial/permutation notation: `C(x)` raises `UnsupportedNotationError` (one argument), and a product such as `C*(x+1)` written as `C (x+1)` is rewritten. This silently reinterprets ordinary function names. `_SYMBOLIC_FUNCTION_NAMES` in the sandbox even includes `P` and `Q`.

**Fix:** only rewrite when the call has exactly two top-level arguments and appears in the combinatorics domain; otherwise leave it untouched.

## STR-11 — Low — Dependency-DAG depth lookup is quadratic

**Location:** `structure.py:296–340`.

`existing_depth = next((n["depth"] for n in nodes if n["id"] == existing_id), 1)` scans the node list on every cache hit. This is `O(n²)` for large expressions (bounded by the sandbox to ~512 ops, so not severe).

**Fix:** maintain `depths: dict[str, int]`.

## STR-12 — Low — Float edge cases in `_parse_scalar_entry`

**Location:** `structure.py:545–554`.

`val.is_integer()` on `inf`/`nan` is `False`, so `sp.Float(inf)` = `oo` enters matrices and later arithmetic can produce `zoo`/`nan` without a clear error. Booleans are correctly rejected before the `int` branch.

**Fix:** reject non-finite floats explicitly.

---

# 2. `backend/mathmind/engines/representation.py`

## REP-01 — Critical — `sp.sympify` on user strings bypasses the sandbox (arbitrary code execution)

**Location:** `representation.py:349–353`.

```python
if "coefficients" in payload and isinstance(payload["coefficients"], list):
    coeffs = [sp.sympify(c) for c in payload["coefficients"]]
    inits_raw = payload.get("initial_conditions")
    inits = [sp.sympify(v) for v in inits_raw] if isinstance(inits_raw, list) else None
```

`payload` is arbitrary user JSON (`SearchRepresentationsInput.payload: dict[str, Any]`), and `sp.sympify` on a string uses `eval`-style parsing with no restriction on dunder names or imports.

**Reproduction (verified, harmless payloads):**
```python
import sympy as sp
sp.sympify("__import__('sys').version_info")
# -> sys.version_info(major=3, minor=15, micro=2, ...)
sp.sympify("open('probe_out.txt','w')")
# -> <_io.TextIOWrapper name='probe_out.txt' mode='w' ...>
```
Both statements executed real Python. Every other engine routes strings through `core.sandbox.parse_safe_expression`; this path does not.

**Fix:** `coeffs = [parse_safe_expression(c) if isinstance(c, str) else sp.sympify(c) ...]` and likewise for initial conditions. Never call `sympify` on a string.

## REP-02 — High — Weighted graphs are truncated to `int` in the adjacency and Laplacian representations

**Location:** `representation.py:926–930` (`nx.to_numpy_array(..., dtype=int)`), `954–961` (`int(lap_mat[i, j])`).

Edge weights are accepted by Module A (`structure.py:590–591`), but Module B casts them to integers. Verified with a single edge of weight `0.5`:

```
discover_representations(domain='graph', payload={'edges': [[0,1,0.5]], 'nodes': [0,1]})
original_graph              {"directed": false, "nodes": ["0","1"], "edges": [["0","1"]]}
graph_adjacency_matrix      [[0, 0], [0, 0]]          <-- edge erased
graph_complement            ...
```

The Laplacian node is not even present: its truncated matrix `[[0,0],[0,0]]` has the same fingerprint as the truncated adjacency, so `graph.add_node(lap_node)` returns `False` and the Laplacian silently disappears (`977–984`). For weight `2.7` the adjacency becomes `2`, i.e. a different graph.

**Fix:** build exact matrices (`sp.Matrix` from the payload weights, `nx.to_numpy_array(..., dtype=object)`), never `int(...)`; use weighted degrees for the directed Laplacian. If weights are unsupported, reject weighted graphs explicitly instead of corrupting them.

## REP-03 — High — Graph complement is labelled `EQUIVALENT`

**Location:** `representation.py:1013–1019` (relation at `1016`).

The complement `G^c` is a different graph: it has different connectivity, bipartiteness, spectrum and degree sequence (e.g. `K_n` vs the empty graph). It is an involution determined by `G`, but it is not an equivalent representation in the sense used for adjacency/Laplacian. `MATHEMATICAL_METHODS.md:22` says edges are typed provenance among `EQUIVALENT`, `IMPLIES`, `APPROXIMATION`; complement fits none of the three as an equivalence.

**Fix:** introduce a relation such as `DERIVED`/`DUAL`/`INVOLUTION`, or label the edge `IMPLIES` with an explicit holding condition `G^c = complement(G)`. Do not present `G^c` as an equivalent form of `G`.

## REP-04 — High — Log-transform holding conditions are insufficient for negative bases

**Location:** `representation.py:618–633` (condition `not expr.is_Add and expr.is_Mul or expr.is_Pow` at `619`, holding conditions at `629`).

`sp.expand_log(..., force=True)` ignores branch conditions, and the engine only records `x > 0` for each symbol. For a power whose base can be negative this is not enough.

**Counterexample (verified):** `expr = (x - y)**2`, `x = 1, y = 2` (both satisfy the stated `x > 0, y > 0`):
```
expand_log(log((x-y)**2), force=True) = 2*log(x - y)
LHS at (1,2) = log(1) = 0
RHS at (1,2) = 2*log(-1) = 2*I*pi
```
So the emitted `IMPLIES` claim is false under its own holding conditions.

**Fix:** require positivity of the *base* of each power (and of each multiplicative factor), not just of the symbols; emit `APPROXIMATION` when only branch-conditional linearization is possible. Parenthesize the precedence expression for clarity (it is currently equivalent only because `Add`, `Mul`, `Pow` are mutually exclusive).

## REP-05 — Medium — `EQUIVALENT` edges point to expressions in fresh variables

**Location:** `representation.py:553–568` (quadratic diagonal), `572–594` (linear centering), `596–616` (sum-product).

The child expressions live in `y_1..y_n` or `u`/`u,v`, while the edge says `EQUIVALENT` to the parent in `x`. The substitution exists only in prose (`holding_conditions`) and partially in metadata.

**Verified example:** `x*y` gets the child `-y_1**2/2 + y_2**2/2` with `y = P^T x`. Evaluated naively at `x=1, y=2` the child gives `-0.5*y1^2+...` in unrelated variables, not `x*y`. A BFS consumer that treats the child’s `expression` as a function of the original variables computes a different function.

**Fix:** store the machine-readable inverse substitution (or the matrices `P`/`L`) in the node, and either (a) rename the relation to `EQUIVALENT_UNDER_SUBSTITUTION`, or (b) emit the representation as an inert object `QuadraticForm(Q, vars)` rather than a bare expression.

## REP-06 — Medium — Variable-coefficient recurrences are accepted as constant-coefficient ones

**Location:** `representation.py:343–443` (coefficient extraction `424–427`), OGF `874–902`.

The docstring says “constant linear recurrence coefficients”, but the code never checks that the coefficients are free of the index symbol. Verified with `a(n+1) = n*a(n)`:

```
recurrence_companion_matrix  [["n"]]
generating_function_rational -a_0/(n*x - 1)
```

The OGF formula `P(x)/Q(x)` with `Q = 1 - Σ c_j x^j` is only valid for constant `c_j`. Here the denominator depends on `n` and the claimed generating function is meaningless.

**Fix:** after extracting coefficients, require `all(c.free_symbols.isdisjoint({idx_sym}))`; otherwise return `None` or emit a *variable-coefficient* operator (e.g. a matrix with `n`-dependent entries) and **no** OGF.

## REP-07 — Medium — Initial-condition extraction ignores the recurrence window offset

**Location:** `representation.py:429–441`.

State indices are always taken from `0..order-1` (`f"{func_name}({k})"`, `str(k)`), but `order = max_off - min_off` (`384–388`) and the state window starts at `min_off`. For a recurrence written from `a(n+1)`, the window begins at index 1, so `a(0)` is looked up and the user’s actual initial values are silently dropped (or shifted). The OGF numerator is then wrong.

**Fix:** look up `f"{func_name}({min_off + k})"` for `k in range(order)`, and reject ambiguous dictionaries.

## REP-08 — Medium — Unbounded `expand`/`factor`/`apart` on sandboxed-but-large expressions

**Location:** `representation.py:495` (`sp.expand`), `503` (`sp.factor`), `523` (`sp.apart`).

The sandbox caps the *input* at 512 ops, but expansion can blow up combinatorially before the post-hoc `count_ops(expanded) <= 512` guard at `496`. `sp.factor` and `sp.apart` have no guard at all. This is a denial-of-service weakness for adversarial inputs like `(x1+...+x10)**10`.

**Fix:** pre-check degree/exponent budgets (as `_safe_canonical_sympy` in `structure.py:360–373` does) or run these transforms under a timeout/subprocess budget.

## REP-09 — Medium — Every representation node is emitted as `CANDIDATE`, including approximations

**Location:** `representation.py:1130` (`verification_status=VerificationStatus.CANDIDATE`), `1199` (overall status).

A Taylor polynomial is emitted with relation `APPROXIMATION` (`685–692`) yet its candidate has status `CANDIDATE` and the overall result is `CANDIDATE` even when the graph contains only the root and an approximation. An approximation is not a candidate equivalent representation.

**Fix:** derive the status from the relation: `EQUIVALENT → CANDIDATE`, `IMPLIES → CANDIDATE` (with holding conditions), `APPROXIMATION → EXPERIMENTAL`; overall status should be `INCONCLUSIVE` if only approximations were found.

## REP-10 — Medium — `RepresentationSearchResult.root_fingerprint` does not identify the root node

**Location:** `representation.py:1193` vs root construction `724–731`.

`root_fingerprint` is `base.structural_fingerprint`, computed in Module A from the *canonical* form (expanded when eligible), while the root node fingerprint is computed from `str(root_expr)`, the unexpanded parse. Verified for `x*(x+1)`:

```
result.root_fingerprint: d793b265a5e85084   (== fingerprint of "x**2 + x")
root node "original":    76ef17a516c83dc3   (== fingerprint of "x*(x + 1)")
```

**Fix:** set `root_fingerprint = root_node.fingerprint` (or build the root node from `base.canonical_form`).

## REP-11 — Medium — `target_forms` silently falls back to all nodes

**Location:** `representation.py:1107–1115`.

If no node matches the requested targets, `selected_nodes = all_nodes`. The caller asked for `["laplacian"]` and receives everything, with no note in `known_limitations`.

**Fix:** return an empty candidate list (or the root only) and record “no representation matched target_forms”.

## REP-12 — Low — Log-transform guard precedence is fragile

**Location:** `representation.py:619`.

`not expr.is_Add and expr.is_Mul or expr.is_Pow` parses as `(not Add and Mul) or Pow`. It happens to equal the intended `not Add and (Mul or Pow)` because `Add`, `Mul`, `Pow` are mutually exclusive, but the intent is not evident and a future change to the predicate can silently flip it.

**Fix:** add parentheses.

## REP-13 — Low — Edge bookkeeping can create edges between existing nodes, and the first relation wins

**Location:** `representation.py:99–117` (`add_edge` returns if the edge exists), `482–491` (edge added even when `added` is `False`).

If a child fingerprint already exists, the edge from the current parent to that existing node is still added; the same node can therefore be reached by edges whose relation differs from the one that created it. `add_edge` also never upgrades an existing `IMPLIES` edge to `EQUIVALENT` or vice versa.

**Fix:** attach edges only when the node is new, or store a set of provenance edges per pair.

## REP-14 — Medium — Plain sequences get no companion matrix or generating function despite the documentation

**Location:** `representation.py:792–903`; `MATHEMATICAL_METHODS.md:27`.

`_parse_linear_recurrence_spec` returns `None` for a plain sequence (`355–356`: only recurrence/equation domains or payload coefficients). A sequence such as `[1,1,2,3,5,8]` therefore only gets the root node, while the methods document advertises “Recurrences & Sequences: Companion matrix construction and rational generating functions”.

**Fix:** run Module E’s Hankel/Berlekamp–Massey detection for sequence input (or correct the documentation).

## REP-15 — Low — Hessian definiteness uses absolute numeric tolerance on rounded eigenvalues

**Location:** `representation.py:258–280`.

Exact eigenvalues are converted to `complex(ev.evalf())` and compared to `1e-9` absolute. For badly scaled or near-singular Hessians this can classify PSD as indefinite or vice versa. The classification also ignores imaginary parts.

**Fix:** use exact sign tests on the LDL pivots or `hessian.is_positive_definite`-style SymPy predicates when the matrix is numeric; otherwise report `unclassified`.

## REP-16 — Low — `RREF` is labelled `IMPLIES` although row equivalence is symmetric

**Location:** `representation.py:1056–1063`.

RREF preserves row space and kernel, so the two matrices are row-equivalent (`EQUIVALENT` in that invariant set), not one-directional.

**Fix:** use `EQUIVALENT` with the invariant named in the description.

## REP-17 — Low — Gradient node’s queued expression is the original expression

**Location:** `representation.py:662–663`.

`discovered.append((grad_node, expr, ...))` pairs the gradient node with the original expression. It is currently harmless because `IMPLIES` children are never queued (`744–749`), but it is a latent bug.

**Fix:** store the gradient-system expression (or drop the tuple element).

---

# 3. `backend/mathmind/engines/invariant.py`

## INV-01 — High — Multi-branch recurrences silently pick `solutions[0]`

**Location:** `invariant.py:184–192`.

```python
solutions = sp.solve(poly_res, lead_sym)
if not solutions:
    raise UnsupportedNotationError(...)
next_expr = solutions[0]
```
For non-linear recurrences `solve` returns several branches. Picking the first silently changes the dynamical system.

**Counterexample (verified):** `a(n+1)^2 = a(n)` with `a(0) = 1`:
```
transitions: {'a_0': '-sqrt(a_0)'}
init:        {'a_0': 1}
```
The recurrence allows `a(1) = ±1`; the engine commits to the negative branch (`-1`). Any invariant discovered afterwards is about a different system than the user’s recurrence.

**Fix:** accept only a single solution, or represent the system as non-deterministic (branch set) and require all branches to preserve a candidate invariant; at minimum record the chosen branch as a holding condition and verify it against the recurrence.

## INV-02 — High — Initial-state mapping ignores the recurrence window and fabricates defaults

**Location:** `invariant.py:194–204`.

The mapping always looks up `a(0), ..., a(order-1)` (`f"{func_name}({k})"`, `str(k)`), although the state window starts at `min_off` (`157–159`). Missing values default to `0`/`1` (`203`) with no warning.

**Counterexample (verified):** `a(n+2) = a(n+1) + a(n)` with `initial_conditions {'a(1)': 1, 'a(2)': 1}`:
```
init: {'a_0': 0, 'a_1': 1}      # actual Fibonacci window is (1, 1)
```
The user’s `a(2)` is ignored and the trajectory is shifted.

**Fix:** use `f"{func_name}({min_off + k})"`; if any initial value is missing, raise (or record an explicit `initial_state_incomplete` limitation) instead of inventing values.

## INV-03 — Medium — Modular basis is sample-dependent; true invariants can be missed while junk vectors are reported

**Location:** `invariant.py:584–649` (`_gf_p_nullspace` basis `601–616`, `basis_vecs[:3]` at `618`, symbolic gate `624–635`).

The nullspace is computed from *sampled* integer trajectories. The returned basis is the free-column basis of the sampled matrix, and only the first three basis vectors are tested. A vector in the nullspace span that is the true invariant is never tried unless it happens to be one of those basis vectors.

**Verified example:** swap system `x' = y, y' = x`, `modulus=3`. The true invariant `x + y (mod 3)` is missed, while `x mod 3` and `y mod 3` are emitted as `EXPERIMENTAL`:
```
[('Modular congruence invariant (mod 3) #1', '(x) mod 3 = const', 'EXPERIMENTAL'),
 ('Modular congruence invariant (mod 3) #2', '(y) mod 3 = const', 'EXPERIMENTAL')]
```
(The seeded probe values happened to give differences divisible by 3, so the sampled matrix was zero mod 3 and the standard basis was returned.)

**Fix:** when the transition deltas are polynomial with integer coefficients, build the coefficient matrix of `Σ c_j Δ_j` symbolically and compute its nullspace over `F_p` directly; do not derive the modular basis from sampled rows. If sampling is kept, test the whole nullspace span (or its reduced basis) and drop vacuous zero rows.

## INV-04 — Medium — “Frobenius norm squared” is `Σ a_ij²`, not `Σ |a_ij|²`

**Location:** `invariant.py:719–725`.

For complex entries this is not a norm: `A = [[i]]` gives `-1` instead of `1`. It is only invariant under the orthogonal group (as the metadata says), not under unitary similarity.

**Fix:** `sum(mat[i, j] * sp.conjugate(mat[i, j]) ...)`; label it “orthogonal invariant” explicitly.

## INV-05 — Medium — Numerically computed eigenvalues are emitted with `symbolic_check=True`

**Location:** `invariant.py:761–773`, evidence at `775–781`.

`np.linalg.eigvals` is a floating-point computation, and the strings are rounded to 6 significant digits. The evidence claims a symbolic check. For large integer matrices the reported spectrum can be wrong in the last digits and for defective matrices can be badly conditioned.

**Fix:** use `mat.eigenvals()` for exact/numeric-symbolic input, or set `symbolic_check=False` and tag the spectrum `NUMERICAL`.

## INV-06 — Medium — `rank(A)` is reported as a fixed value although it is parameter-dependent

**Location:** `invariant.py:726–732`.

For `A = [[x, 0], [0, 1]]` the engine reports `rank(A) = 2`, which is false at `x = 0`. SymPy computes the generic rank over the rational function field.

**Fix:** report the generic rank with an explicit holding condition (`x != 0` from pivot denominators), or compute the rank for each specialization when parameters are present.

## INV-07 — Medium — Directed graph input is silently symmetrized

**Location:** `invariant.py:789–794`.

`nx.Graph()` is used regardless of direction, so every directed edge becomes undirected. `bipartite`, `components`, cyclomatic number and the Fiedler value then describe a different object than the input.

**Fix:** build `nx.DiGraph` when the input is directed, use weakly connected components and directed analogues, or reject directed edges explicitly.

## INV-08 — Medium — Lean skeletons are not valid Lean 4

**Location:** `invariant.py:244–259` (invariant statements), `741` (trace), `750` (det), `812` (handshaking).

Examples of emitted text:
```
theorem mat_trace_similarity_inv (A P : Matrix) : trace (P⁻¹ * A * P) = trace A
theorem mat_det_similarity_inv (A P : Matrix) : det (P⁻¹ * A * P) = det A
theorem graph_handshaking_parity : (sum_degrees % 2) = 0
theorem inv_linear_0 (x : Int) (y : Int) : (y) = (x + y)
```
`Matrix` is a type constructor requiring index types and an entry type; `P⁻¹` requires a square matrix with an inverse instance; `trace`/`det` need imports and implicit arguments; `sum_degrees` is undefined. None of these elaborate in Lean. `MATHEMATICAL_METHODS.md:40` calls them “Lean-4-ready statement skeletons”.

**Fix:** either generate fully elaborated, import-complete statements and validate them with the Lean backend, or rename the field to `lean_statement_sketch` and state that it is not checkable.

## INV-09 — Medium — Polynomial ansatz is sample-dependent and misnamed “Vandermonde”

**Location:** `invariant.py:478–582` (matrix construction `483–521`, acceptance `525–582`).

The matrix rows are monomial differences `m(x_{t+1}) - m(x_t)` along sampled trajectories; this is a monomial-coefficient ansatz matrix, not a Vandermonde matrix (`MATHEMATICAL_METHODS.md:37` repeats the name). Its nullspace depends on which trajectories were sampled. Candidates are gated by the symbolic check, so no false `CANDIDATE` is produced, but true invariants can be missed, and when `is_sym` is false but no probe counterexample is found (`538–560`) the invariant is kept as `EXPERIMENTAL` based only on absence of a counterexample at the probes.

**Fix:** rename to `monomial_ansatz_nullspace`; use the exact coefficient matrix of `P(f(x)) - P(x)` for the ansatz (linear in the coefficients), so the nullspace is computed once and exactly instead of from trajectories. Keep `EXPERIMENTAL` only with an explicit “not refuted on N probes” note.

## INV-10 — Medium — Unbounded exact trajectory growth during simulation

**Location:** `invariant.py:262–284`.

Only `sp.Float` values are capped (`277–278`). Exact rationals can grow without bound (e.g. `x ↦ x^2 + 1` from `x = 3`), and `sp.simplify` is applied each step. Twelve steps times four probe states is bounded in this call, but transitions with many variables or denominators can still hang.

**Fix:** cap `sp.count_ops`/`max(denom, num)` digits per state and stop the trajectory with a recorded limitation.

## INV-11 — Low — Holding conditions are incomplete

**Location:** `invariant.py:221–241`.

Only denominators are inspected. Missing conditions include: `sqrt`/`log` domains, branch conditions, integrality for modular claims (hardcoded elsewhere at `644`), and non-vanishing of transition denominators at the states where the invariant is claimed.

**Fix:** walk the expression for `log`, `sqrt`, `Pow` with non-integer exponents (and `Mod`) and emit domain conditions, or state “no domain conditions inferred” explicitly.

## INV-12 — Low — Monomial basis is silently capped at 64

**Location:** `invariant.py:207–218`.

The cap changes the ansatz space without any record in `metadata`/`known_limitations`.

**Fix:** record the truncation and the omitted degree.

## INV-13 — Low — Algebraic permutation invariants inherit the incomplete generator search

**Location:** `invariant.py:865–897` → `structure.py:376–433`.

See STR-05: for e.g. the Vandermonde product, only a subgroup of the true stabilizer is reported.

## INV-14 — Low — Homogeneity and translation checks are incomplete and unqualified

**Location:** `invariant.py:899–944`.

- Homogeneity `scaled/expr` can fail to simplify to a pure power, missing true homogeneous cases (under-claim).
- Translation invariance only tests the simultaneous shift `x_i + c, x_j + c` (`grads[i] + grads[j] == 0`), not the standard diagonal action `x_i + c, x_j - c` (`grads[i] - grads[j] == 0`), and records no holding conditions.
- No single-variable translation check.

**Fix:** use the polynomial identity test `sp.expand(scaled - t**d * expr) == 0` over candidate integer `d` (degrees of terms), add the difference-direction check, and record conditions.

---

# 4. `backend/mathmind/engines/analogy.py`

## ANA-01 — Critical — Equal eigenvalue signatures are classified as `EXACT_ISOMORPHISM`

**Location:** `analogy.py:849–867` (the claim is at `862–867`).

```python
if sig_src.eigenvalue_signature and sig_src.eigenvalue_signature == sig_tgt.eigenvalue_signature:
    ...
    return CLASS_EXACT_ISOMORPHISM, 0.96, mapping, notes
```
Equal spectra are necessary but **not sufficient** for similarity: two matrices are similar iff they have the same Jordan canonical form (equivalently the same rational canonical form). `x²` vs `x · x` is the standard trap. The signatures are also *rounded to 6 decimals* (`182–198`), so even the characteristic polynomial is not compared exactly. The returned `mapping` (`eig_i ↦ value`) is not a map between the objects at all.

**Counterexample (verified):** source `J3` (one Jordan block of size 3), target `J2 ⊕ J1`:
```python
transfer_analogy({
  'source': {'domain': 'companion_operator', 'matrix': [[1,1,0],[0,1,1],[0,0,1]]},
  'target': {'domain': 'matrix',             'matrix': [[1,1,0],[0,1,0],[0,0,1]]},
})
# classification: EXACT_ISOMORPHISM | sim: 0.96
# mapping: {'eig_0': '1', 'eig_1': '1', 'eig_2': '1'}
# both signatures: ['1', '1', '1']; np.allclose -> False
```
The two matrices have different Jordan forms (one block of size 3 vs blocks 2+1), hence are not similar.

**Fix:** at most classify as `PARTIAL_CORRESPONDENCE` on the spectrum. For `EXACT_ISOMORPHISM`, compare characteristic **and** minimal polynomials (or Jordan/rational canonical forms) exactly, or solve `A P = P B` for an invertible `P`. Compare exact eigenvalues (`eigenvals()`), not rounded floats.

## ANA-02 — High — Graph ↔ matrix “isomorphism” only compares the sparsity support, ignoring weights

**Location:** `analogy.py:793–810` (VF2 branch), matrix bundle at `432–495` (support graph built at `457–466`).

For a matrix object the graph used for alignment is the graph of non-zero entries; entries are discarded. The result is then reported as an exact isomorphism between the graph and the matrix.

**Verified example:**
```python
transfer_analogy({'source': {'domain':'graph','edges':[[0,1]],'nodes':[0,1]},
                  'target': {'domain':'matrix','matrix':[[0,7.5],[7.5,0]]}})
# classification: EXACT_ISOMORPHISM | mapping: {'0': '0', '1': '1'}
```
`[[0,7.5],[7.5,0]]` is a weighted adjacency matrix, not the unweighted 2-path. Two matrices with the same zero pattern but arbitrary weights are all “exactly isomorphic” to the same graph.

**Fix:** restrict the exact claim to 0/1 adjacency matrices (and validate entries are in `{0,1}`), or include weights in the matching and call the result `PARTIAL_CORRESPONDENCE` when only the support matches. Name the mapping as a support/nonzero-pattern correspondence.

## ANA-03 — High — Claim keywords are substring-matched, ignoring negation and prefixes

**Location:** `analogy.py:941–1052` (`commutativ` `943`, `symmetric` `969`, `associativ` `983`, `bipartite` `1006`, `connected` `1018`, `invertible` `1026`).

`"disconnected"` contains `"connected"`, `"noncommutative"` contains `"commutative"`, `"antisymmetric"` contains `"symmetric"`, `"non-bipartite"` contains `"bipartite"`, `"non-associative"` contains `"associative"`.

**Verified:**
```python
_evaluate_claim_in_domain('disconnected', sig, data)   # connected 2-node graph
# -> (True, 'Graph is connected.', None)     <-- reports the OPPOSITE claim as true
_evaluate_claim_in_domain('not commutative', sig_S3, data_S3)
# -> (False, 'Commutativity REFUTED in group.', ...)   <-- the claim is true for S3
```

**Fix:** tokenize the claim and handle negation explicitly (`not`, `non-`, `dis-`, `anti-`), or require exact predicate phrases. Never substring-match a predicate name.

## ANA-04 — High — Claim transfer does not require source validity or an actual correspondence

**Location:** `analogy.py:1126–1143` (branching `1130–1132`), overall status `1092–1097`, holding condition `1180`.

`src_holds` is computed (`1127`) but never used to decide the transfer: if the claim holds in the target, `claim_status = CANDIDATE`. This also happens when `classification` is `SUPERFICIAL_RESEMBLANCE` and `mapping` is empty, i.e. when nothing was translated.

**Verified example:** source = directed graph (non-commutative under the engine’s own semantics), target = `Z_3`, claim `"commutative"`:
```
classification: SUPERFICIAL_RESEMBLANCE
claim_status:   CANDIDATE
explanations:   [... "Transferred claim 'commutative' independently validated in target ..."]
candidate holding_conditions: ["Validated in target domain 'group'"]
```
The claim is false in the source and no correspondence exists.

**Fix:** require `src_holds is True` and a non-empty correspondence (`EXACT_ISOMORPHISM`/`HOMOMORPHISM`) before marking a transfer `CANDIDATE`; otherwise report `INCONCLUSIVE` with the source/target truth values. Set holding conditions conditionally (a `REFUTED` claim currently also says “Validated in target domain”, `1180`).

## ANA-05 — Medium — Bipartiteness refutation witness may be an even cycle

**Location:** `analogy.py:1012–1016`.

`nx.find_cycle` returns *some* cycle. **Verified:** the graph with a square `0-1-2-3-0` and a triangle `0-1-4-0` is returned as:
```
(False, 'Graph is NOT bipartite (contains odd cycle).', {'cycle': [[0,1],[1,2],[2,3],[3,0]]})
```
The witness is the even 4-cycle, which does not prove non-bipartiteness.

**Fix:** derive an odd cycle from the 2-coloring conflict (BFS tree edge plus parent path), or use `nx.odd_cycle`/a manual search and return that cycle.

## ANA-06 — Medium — Subgraph embedding is labelled `HOMOMORPHISM` with a big→small mapping

**Location:** `analogy.py:812–823`.

`gm_sub.mapping` maps nodes of the larger graph to the smaller one, while the group and algebraic mappings are source→target. A subgraph embedding is also a partial map, not a homomorphism of the whole source object.

**Fix:** orient the map source→target (`{v: k}`) and classify as `MONOMORPHISM`/`EMBEDDING` (or only call it a homomorphism when a total edge-preserving map is found).

## ANA-07 — Medium — `np.allclose` is reported as `EXACT_ISOMORPHISM`

**Location:** `analogy.py:855–861`.

`np.allclose(m1, m2, atol=1e-8)` uses the default `rtol=1e-5`; for entries of magnitude `1e6` a difference of ~10 passes as “exact”. The matrices are also floats derived from `parse_safe_expression(...).evalf()` (`432–439`), so exact inputs can be perturbed.

**Fix:** compare exactly (SymPy `==`/`simplify(m1 - m2) == 0`) and call tolerance-based matches `NUMERICAL_CORRESPONDENCE`.

## ANA-08 — Medium — “Commutativity” of a matrix means symmetry; a matrix is not a binary operation

**Location:** `analogy.py:451` (`sym_comm`), `478–481` (`commutativity=sym_comm`), and claim handling `943–981`.

For a matrix object, `commutativity` is set from `A == A.T`, and the claim `"abelian"` is answered `True` for a symmetric matrix. Matrix symmetry is not commutativity of any operation (the binary operation would be matrix multiplication, which is non-commutative for `n ≥ 2`). The same field is also used for graphs (meaning undirected) and groups (meaning abelian), so one predicate name means three different things across domains.

**Fix:** separate the properties (`is_symmetric`, `is_undirected`, `is_abelian`) per domain and dispatch the claim on the domain-specific name instead of a single `commutativity` slot.

## ANA-09 — Medium — Symbolic matrix input raises a raw `TypeError`

**Location:** `analogy.py:432–439` (line `435`: `float(parse_safe_expression(c).evalf())`).

**Verified:**
```python
transfer_analogy({'source': {'domain':'matrix','matrix':[['x',0],[0,1]]}, 'target': ...})
# raised: TypeError Cannot convert expression to float
```
`transfer_analogy` only wraps input validation (`1060–1069`), so the error escapes as a non-MathMind exception.

**Fix:** catch conversion failures and either keep symbolic entries (`sp.sympify` via the sandbox) or raise `UnsupportedNotationError`.

## ANA-10 — Medium — WL-1 hash and rounded spectra are heuristics carrying exact-looking weight

**Location:** `analogy.py:885–929` (weights `898–917`), signature functions `151–198`.

`_compute_wl1` with 3 rounds is a color-refinement heuristic: it cannot distinguish e.g. pairs of regular graphs or many pairs of non-isomorphic trees, and equal hashes add `2/2` to the score. Rounded eigenvalues add another `2/2`. Together they can push a non-isomorphic pair to `PARTIAL_CORRESPONDENCE` (`≥ 0.72`). The `size` check adds `0.5/1`, an asymmetric weight. The labels `PARTIAL_CORRESPONDENCE` and especially `HOMOMORPHISM`/`EXACT_ISOMORPHISM` should be backed by a verified map.

**Fix:** rename WL matches as “WL-equivalent (necessary, not sufficient)”; reserve `PARTIAL_CORRESPONDENCE` for an explicitly verified partial map, and otherwise use `HEURISTIC_ANALOGY`.

## ANA-11 — Medium — Order pruning in group isomorphism is unsound for non-associative Cayley tables

**Location:** `analogy.py:672–686` (`_orders`), used in `_backtrack` at `716`.

The order of an element is computed by iterating `cur = cur * a` (right-associated powers). For a non-associative magma, an isomorphism need not preserve these sequences, so a genuine isomorphism can be pruned. `_normalize_group_object` accepts arbitrary square tables and associativity is computed but not required by `_find_group_isomorphism`.

**Fix:** apply order pruning only when both tables are associative (and then the “order” is well-defined), or drop the pruning.

## ANA-12 — Low — “Stable” is ambiguous between discrete and continuous dynamics

**Location:** `analogy.py:1032–1038`.

`ρ(A) < 1` is asymptotic stability only for the discrete-time map `x_{k+1} = A x_k`; for continuous time `x' = A x` the criterion is `Re λ < 0`. The claim keyword does not say which.

**Fix:** split into `stable_discrete` / `stable_continuous` and use the corresponding criterion.

## ANA-13 — Low — `REFUTED` transferred claims still carry a “Validated” holding condition

**Location:** `analogy.py:1180`.

`holding_conditions=[f"Validated in target domain '{sig_tgt.domain}'"]` is added regardless of `claim_status`.

**Fix:** make it conditional, and put the refutation reason in the metadata.

## ANA-14 — Low — Connectivity claims on the empty graph can raise

**Location:** `analogy.py:1018–1024`.

`nx.is_connected` (and `is_weakly_connected`) raise `NetworkXPointlessConcept` for the null graph; this is not caught.

**Fix:** handle `n == 0` explicitly (conventionally disconnected).

## ANA-15 — Low — Documented group-isomorphism bound does not match all code paths

**Location:** `analogy.py:665` (`n > 16` returns `None`), `740–742` (homomorphism `> 12`), limitation text `1193–1196`.

The limitation says “exact up to order 16”, which is true for the isomorphism search but not for the homomorphism search. Also a `None` return is indistinguishable from “not isomorphic” at the call site (`836–846`), so the classification may fall back to a heuristic despite the pairs being isomorphic.

**Fix:** return a tri-state (`found`/`none`/`budget_exceeded`) or record the budget in `notes`.

---

# 5. Cross-cutting issues

## X-01 — The `EQUIVALENT` / `IMPLIES` / `APPROXIMATION` taxonomy is applied inconsistently

- `graph_complement` is `EQUIVALENT` although it changes the object (`representation.py:1016`).
- `matrix_rref` is `IMPLIES` although row equivalence is symmetric (`representation.py:1061`).
- Log linearization is `IMPLIES` with insufficient conditions (`representation.py:626–631`).
- Coordinate changes are `EQUIVALENT` although the expression lives in new variables (`representation.py:562`, `587`, `609`).

**Fix:** define the semantics precisely (e.g. `EQUIVALENT` = same object up to a documented bijective relabeling; `IMPLIES` = derived statement true under explicit conditions; `DERIVED` = deterministic transform that changes the object) and add a test per transform asserting the relation and the stored substitution.

## X-02 — Epistemic labels are stronger than the computations behind them

Examples: `symbolic_check=True` for numerically computed spectra (`invariant.py:779`), `CANDIDATE` for approximations (`representation.py:1130`), `EXACT_ISOMORPHISM` from `np.allclose` and from spectra (`analogy.py:855`, `862`), `REFUTED` from a failed `simplify` (`structure.py:520`).

**Fix:** derive each status from the actual method used, and add a small vocabulary (`SYMBOLIC`, `NUMERICAL`, `HEURISTIC`, `SAMPLED`) in metadata.

## X-03 — No assumption/domain tracking

All symbols are complex commutative by default. Positivity, integrality and branch domains appear only in prose or are assumed implicitly. This affects `log` transforms, `sqrt`, modular invariants, and claim evaluation.

**Fix:** carry an explicit assumption environment through Module A and every consumer, and include it in fingerprints/evidence.

## X-04 — Sampling-based discovery is not basis-invariant

The polynomial ansatz (`invariant.py:478–582`), the modular congruences (`584–649`) and the symmetry search (`structure.py:376–433`) all depend on a handful of sampled points. Symbolic gates prevent most false `CANDIDATE`s, but true results are missed and arbitrary basis vectors can be reported. See INV-03, INV-09, STR-05.

**Fix:** whenever the transition map is polynomial, build the exact coefficient matrix of the ansatz condition and compute a single exact nullspace.

## X-05 — Formalizable Lean output is not machine-checkable

`invariant.py` and `representation.py` attach Lean statements that do not elaborate (INV-08). Since the project’s whole trust model culminates in Lean verification, a field named `formalizable_lean` containing invalid Lean is a false assurance.

**Fix:** validate every generated statement through the existing Lean backend in CI, or rename the field and mark it as a sketch.

---

# 6. Accuracy of `MATHEMATICAL_METHODS.md` (§1–§4)

| Doc line | Claim | Verdict |
|---|---|---|
| `15` | “symmetry group generators” | **Overstated** — not a generating set (STR-05). |
| `16` | numerical test points “first as a fast sound refutation filter” | **Partially wrong** — float evaluation is not sound, and a failed `simplify` is treated as refutation, not a filter (STR-01, STR-02). “Test primes” is also a misnomer for `11/3` and `-3/2`. |
| `22` | “labeling edges as `EQUIVALENT`, `IMPLIES`, or `APPROXIMATION`” | **Inconsistent** — complement is labelled `EQUIVALENT` (REP-03), RREF as `IMPLIES` (REP-16). |
| `24` | `symmetric_elementary_basis` via `symmetrize` | **Accurate** for the implemented call (SymPy 1.14 returns a list of `(formal_symbol, original)` pairs, which the code iterates correctly). |
| `25` | “multiplicative-to-additive log transforms” | **Conditions incomplete** (REP-04). |
| `26` | “Hessian definiteness classification (`IMPLIES` stationary conditions)” | **Conceptually mixed** — `∇f = 0` is the stationary condition; definiteness classifies the stationary point (second-order sufficient conditions), it is not implied by stationarity. Also numeric tolerance (REP-15). |
| `27` | “Recurrences & Sequences: companion matrix construction and rational generating functions” | **Wrong for plain sequences** (REP-14) and **wrong for variable-coefficient recurrences** (REP-06). |
| `37` | “solves the Vandermonde nullspace” | **Misnomer** — the matrix is a monomial-difference ansatz matrix (INV-09). |
| `38` | “Checks invariant residues modulo modulus (or small primes)” | **Accurate in spirit**, but the basis is sample-dependent (INV-03) and only the first three nullspace vectors are tested. |
| `40` | “Emits Lean-4-ready statement skeletons” | **False** — the statements do not elaborate (INV-08). |
| `46` | “1-WL color refinement histogram & hash” | **Accurate** as a heuristic; the hash is not a proof of isomorphism (ANA-10). |
| `48` | “`EXACT_ISOMORPHISM` (verified bijection)” | **False in two code paths** — eigenvalue equality (ANA-01) and support-only graph↔matrix (ANA-02); also `np.allclose` (ANA-07). |
| `49` | “Translates `source_claim` through the discovered correspondence and tests validity independently” | **Overstated** — no translation is performed; with an empty mapping the claim is re-evaluated textually, and source validity is unused (ANA-04, ANA-03). |

---

# 7. What was checked and found mathematically sound

These were inspected and probed and did not yield defects:

- **Linear invariant nullspace** (`invariant.py:404–428`): the matrix `M` with rows = monomials of `Δ_j` and columns = state coordinates correctly encodes `cᵀ(x_{t+1} − x_t) = 0`. Probes: `x'=y, y'=x` → `x+y` (and `xy` from the degree-2 ansatz); `x'=-y, y'=x` → `x²+y²`.
- **Modular preservation gate** (`invariant.py:624–635`): coefficient-wise divisibility of `I(f(x)) − I(x)` by `m` is a sound sufficient condition for integer states.
- **Quadratic-form assembly and diagonalization** (`representation.py:283–340`): `Q_ii = a_ii`, `Q_ij = a_ij/2` is correct; the `LDLᵀ` and orthogonal `P D Pᵀ` decompositions produce valid coordinate expressions (the defect is only the equivalence labelling, REP-05).
- **`_gf_p_nullspace`** (`invariant.py:287–325`): Gaussian elimination over `F_p` is correct.
- **Group isomorphism backtracking** (`analogy.py:657–730`): for finite groups the order pruning and consistency checks are sound and the final full-table check makes the result exact; the caveat is non-associative tables (ANA-11).
- **Graph VF2 isomorphism** (`analogy.py:800–810`): when it fires on unweighted simple graphs it is a genuine exact check (the issue is what object the graph represents, ANA-02).
- **Companion-matrix convention** (`representation.py:844–848`): consistent with the OGF denominator `1 − Σ c_j x^j` and with `_is_companion_matrix` in `analogy.py`.
- **Set-relation predicates** (`structure.py:954–963`): reflexivity, symmetry, antisymmetry and transitivity are implemented with the correct definitions over the carrier.

---

# 8. Reproduction appendix

All probes were run with the project virtual environment:

```
C:\Users\davea\OneDrive\Desktop\MathMind\.venv\Scripts\python.exe
# Python 3.15.2, SymPy 1.14.0
# working directory: C:\Users\davea\OneDrive\Desktop\MathMind\backend
```

| Finding | Probe |
|---|---|
| STR-01 | `check_symbolic_equivalence(asin(x)+acos(x), pi/2)` → `REFUTED`, witness `x=2` |
| STR-03 | `detect_domain('y = sin(x)', {})` → `'recurrence'` |
| STR-04 | `_parse_graph({'adjacency': [[0,0],[1,0]]})` → no edges |
| STR-05 | `_compute_variable_symmetries(Vandermonde(x1..x4))` → one generator, generated order 2 (stabilizer `A4`, order 12) |
| REP-01 | `sp.sympify("__import__('sys').version_info")` executes |
| REP-02 | weighted edge `[[0,1,0.5]]` → adjacency `[[0,0],[0,0]]`; Laplacian node absent |
| REP-04 | `expand_log(log((x-y)**2), force=True)` → `2*log(x-y)`; at `(1,2)` LHS 0 vs RHS `2πi` |
| REP-06 | `a(n+1) = n*a(n)` → companion `[["n"]]`, OGF `-a_0/(n*x - 1)` |
| REP-10 | `x*(x+1)`: root fingerprint of `x**2+x` vs root node fingerprint of `x*(x+1)` differ |
| INV-01 | `a(n+1)^2 = a(n)`, `a(0)=1` → transition `a_0 ↦ -sqrt(a_0)` |
| INV-02 | Fibonacci with `a(1)=1, a(2)=1` → initial state `(0,1)` |
| INV-03 | swap system mod 3 → `x mod 3`, `y mod 3` `EXPERIMENTAL`; `x+y mod 3` missed |
| ANA-01 | `J3` vs `J2⊕J1` → `EXACT_ISOMORPHISM`, similarity `0.96` |
| ANA-02 | graph `0–1` vs `[[0,7.5],[7.5,0]]` → `EXACT_ISOMORPHISM` |
| ANA-03 | claim `disconnected` on a connected graph → `True, 'Graph is connected.'`; `not commutative` on `S3` → `False` |
| ANA-04 | directed graph → `Z_3`, claim `commutative` → `SUPERFICIAL_RESEMBLANCE` + `claim_status CANDIDATE` |
| ANA-05 | non-bipartite graph → witness `[[0,1],[1,2],[2,3],[3,0]]` (even cycle) |
| ANA-09 | symbolic matrix → `TypeError: Cannot convert expression to float` |

**No source files were modified in this review.**

