# MathMind Mathematical Methods

This document details the deterministic computational algorithms implemented across **Modules A–H**, **Operators 10 & 11**, the **Adaptive Learning Layer**, **Hybrid Knowledge Retrieval**, and the **Lean 4 Verification Pipeline**. Zero LLM calls are used in any engine.

---

## 1. Module A — Mathematical Structure Engine (`engines/structure.py`)

- **Supported Domains**: `expression`, `equation`, `sequence`, `recurrence`, `matrix`, `graph`, `set_relation`, `combinatorics`.
- **Safe Parsing & Canonicalization**: Expressions and equations pass through Level 1 AST/SymPy guards (`core/sandbox.py`), rewriting postfix factorials (`n!` -> `factorial(n)`) and combinatorics notation before building a SymPy AST. Unsupported tokens raise `UnsupportedNotationError` with token and position.
- **Structural Fingerprinting & DAGs**:
  - Builds a JSON-serializable `ASTNode` tree and subexpression dependency DAG.
  - Computes a deterministic SHA-256 `structural_fingerprint` from normalized canonical form + domain (`knowledge/similarity.py`).
  - Extracts an operation histogram and sparse structural feature vector (`token_count`, `unique_token_count`, `paren_depth`, `num_literals`, `op:*`, `identifier_count`).
- **Variable Symmetry Detection**: Permutes symbolic variables (bounded permutation search) to detect symmetry group generators preserving the canonicalized expression.
- **Guarded Equivalence Checking**: Compares two expressions by evaluating `lhs - rhs` at exact rational test primes (`2, 3, 5, 7, 11/3, -3/2, ...`) first as a fast sound refutation filter, then invoking `sympy.simplify(a - b) == 0`.

---

## 2. Module B — Representation Discovery Engine (`engines/representation.py`)

- **Representation Graph**: Maintains a NetworkX `DiGraph` (`RepresentationGraph`) keyed by `structural_fingerprint` to prevent redundant transformation cycles, labeling edges as `EQUIVALENT`, `IMPLIES`, or `APPROXIMATION`.
- **Transformations**:
  - **Algebraic & Polynomial**: `factored`, `expanded`, `horner`, `partial_fractions`, `normalized_equation` (`lhs - rhs = 0`), `symmetric_elementary_basis` (via `sympy.polys.polyfuncs.symmetrize`), and `quadratic_form_diagonal`.
  - **Variable Changes**: Linear centering ($x \to u - c$), symmetric basis ($u = x + y, v = xy$), and multiplicative-to-additive log transforms.
  - **Optimization**: Stationarity system $\nabla f = 0$ (KKT/gradient form) and Hessian definiteness classification (`IMPLIES` stationary conditions).
  - **Recurrences & Sequences**: Companion matrix construction and rational generating functions.
  - **Graphs**: Adjacency matrix, combinatorial Laplacian ($L = D - A$), and graph complement.
- **Tractability Scoring**: Ranks nodes deterministically from AST node count, polynomial degree, and structural sparsity.

---

## 3. Module C — Invariant Discovery Engine (`engines/invariant.py`)

- **Discrete Transitions & Recurrences**:
  - **Linear Invariants**: Solves $c^T (x_{t+1} - x_t) = 0$ over $\mathbb{Q}$ via exact nullspace computation and LCM denominator clearing.
  - **Polynomial Invariants (Degree 2–3)**: Constructs a monomial basis up to `max_degree`, evaluates trajectories from `initial_state` (plus seeded perturbations), and solves the **Vandermonde nullspace** for candidate polynomial invariants $P(x)$ before symbolically checking $P(x_{t+1}) - P(x_t) = 0$.
  - **Modular Congruences**: Checks invariant residues modulo `modulus` (or small primes).
- **Matrices & Graphs**: Extracts trace, determinant, characteristic polynomial coefficients, spectral eigenvalues, degree-sum parity, connected component count, bipartiteness, and algebraic connectivity.
- **Epistemic Discipline**: Emits Lean-4-ready statement skeletons (`formalizable_lean`), holding conditions, and counterexample checks, tagged strictly `CANDIDATE` or `EXPERIMENTAL` (never `VERIFIED`) prior to formal Lean 4 verification.

---

## 4. Module D — Cross-Domain Analogy Engine (`engines/analogy.py`)

- **Structural Signatures**: Extracts domain-independent signatures: object size, operation arity, commutativity, associativity, identity/inverse existence, **1-WL (Weisfeiler–Lehman) color refinement histogram & hash**, eigenvalue spectra, recurrence order, and characteristic roots.
- **Cross-Domain Alignment**: Aligns graphs $\leftrightarrow$ adjacency matrices, finite groups (Cayley tables) $\leftrightarrow$ permutation matrices, linear recurrences $\leftrightarrow$ companion operators, and posets $\leftrightarrow$ DAGs.
- **Strict Correspondence Taxonomy**: Classifies mappings strictly as `EXACT_ISOMORPHISM` (verified bijection), `HOMOMORPHISM`, `PARTIAL_CORRESPONDENCE`, `HEURISTIC_ANALOGY`, or `SUPERFICIAL_RESEMBLANCE`.
- **Target Validation**: Translates `source_claim` through the discovered correspondence and tests validity independently in the target domain.

---

## 5. Module E — Recursive Structure Discovery (`engines/recursion.py`)

- **Linear Recurrence Detection**: Converts sequence entries into exact `sympy.Rational` values and runs both **Hankel matrix rank / RREF** and **Berlekamp–Massey** synthesis over $\mathbb{Q}$ to extract minimal-order recurrences $a_n = \sum_{j=1}^k c_j a_{n-j}$, characteristic polynomials, rational generating functions $P(x)/Q(x)$, and closed forms via `sympy.rsolve`.
- **Finite Differences**: Computes forward difference tables $\Delta^d a_n$ to detect exact polynomial sequences and reconstruct polynomial closed forms.
- **Fixed Points & Matrix Self-Similarity**: Solves $x = f(x)$ with derivative contraction diagnostics ($|f'(x^*)| < 1$) and detects block-diagonal reducibility and Kronecker factorizations ($A \otimes B$) on matrices.
- **Well-Foundedness Guard**: Verifies base cases explicitly and rejects circular decompositions lacking terminating base cases.

---

## 6. Module F — Counterexample & Conjecture Engine (`engines/counterexample.py`)

- **4-Stage Falsification Pipeline**:
  1. **Boundary & Degenerate Cases**: Tests `0, 1, -1, 2`, empty/complete/disconnected graphs, and zero/identity/singular/nilpotent matrices.
  2. **Seeded Parameter Sweeps & Randomized Trials**: Deterministic `random.Random(seed)` sampling.
  3. **Bounded Exhaustive Search**: Exhaustive integer/natural grids up to `search_bound`, small graphs ($n \le 6$), and small matrices.
  4. **Symbolic Difference Solving**: Attempts `sympy.solve` on $lhs - rhs \ne 0$ or implication violation (`premise and not conclusion`).
- **Predicate Shorthand Support**: Normalizes `<expr> is prime|even|odd` cleanly to `prime(...)`/`even(...)`/`odd(...)` without mutating `original_conjecture`.
- **Witness Minimization & Weakest Restriction**: Selects the minimal-norm/order counterexample witness and proposes evidence-backed domain restrictions (e.g., `n < 41` or `x != 0`) evaluated by retention ratio across valid vs. counterexample instances.

---

## 7. Module G — Abstraction & Refinement Engine (`engines/abstraction.py`)

- **Explicit Axiom Verification**: Checks axioms constructively on concrete Cayley tables, modular arithmetic rings, matrices, graphs, poset relations, finite metric distance matrices, and finite topologies across the hierarchy: `Magma` $\to$ `Semigroup` $\to$ `Monoid` $\to$ `Group` $\to$ `AbelianGroup`, `Ring` $\to$ `CommutativeRing` $\to$ `Field`, `VectorSpace`, `Relation`, `Poset`, `Lattice`, `UndirectedGraph`, `MetricSpace`, and `FiniteTopologicalSpace`.
- **Property Tracking & Refinement**: Reports `preserved_properties` vs. `lost_properties`, supports concrete validation of transferred abstract claims (`transfer_verified_result`), and ascends the axiom hierarchy (`refine_abstraction`) to eliminate supplied counterexamples or satisfy `required_properties`.

---

## 8. Module H — Mathematical Experimentation Engine (`engines/experiment.py`)

- **Five Reproducible Modes**: `symbolic_sweep`, `numerical_eval`, `monte_carlo`, `bounded_exhaustive`, and `asymptotic_scaling`.
- **Seeded PRNG & Scaling Regression**: Uses `numpy.random.Generator(PCG64(seed))` and fits observed curves against $O(1)$, $O(\log n)$, $O(n)$, $O(n \log n)$, $O(n^2)$, and $O(2^n)$ via least-squares $R^2$.
- **Sandboxed Predicates**: Evaluates any user-supplied `predicate` exclusively via Level 2 `run_sandboxed_predicate` (`python -I -S`).

---

## 9. Operators 10 & 11, Adaptive UCB1 Learning & Hybrid Retrieval

- **Operator 10 (`generate_intermediate_lemmas`)**: Deterministic structural goal decomposition extracting subexpression DAGs, difference polynomials, recurrence base/characteristic/closed-form steps, and invariant preservation obligations ($I(x_{t+1}) - I(x_t) = 0$), matched against Knowledge Memory and topologically ordered with Lean 4 skeletons.
- **Operator 11 (`rank_reasoning_paths`)**: Scores 1–3 step operator pipelines using `DOMAIN_COMPATIBILITY`, `LearningLayer` telemetry, `PRODUCER_CONSUMER_SYNERGY`, and normalized operator cost penalties.
- **Adaptive Orchestrator & UCB1 Learning Layer (`orchestrator/engine.py`, `orchestrator/learning.py`)**:
  $$\text{score}(c, \text{op}) = \text{domain\_fit}(c, \text{op}) + \widehat{p}_{\text{succ}}(c, \text{op}) + c_{\text{exp}} \sqrt{\frac{\ln(N_c + 1)}{n_{c,\text{op}} + 1}} - w_{\text{cost}} \cdot \min\left(1, \frac{\overline{\text{ms}}_{c,\text{op}}}{5000}\right)$$
  backed strictly by real SQLite `operator_executions` rows with default $c_{\text{exp}} = 0.35$, $w_{\text{cost}} = 0.15$.
- **Hybrid Knowledge Retrieval (`knowledge/similarity.py`)**: Combines exact SHA-256 `structural_fingerprint` matching, cosine similarity over structural feature vectors, Jaccard similarity over normalized AST tokens (`NUM_INT`, `NUM_FLOAT`, operators, identifiers), and lexical text similarity.

---

## 10. Lean 4 Formal Verification Pipeline (`verification/lean_backend.py`)

Every `verify_lean` request requires non-empty `theorem_name` (rejecting anonymous `example`) and `expected_statement`, and must pass all **4 stages**:
1. **Comment-Aware Lexical Pre-Check**: Strips nested `/- ... -/` and `-- ...` comments (respecting string literals), then rejects `sorry`, `sorryAx`, `admit`, `axiom`, `unsafe`, `partial`, `opaque`, `native_decide`, `notation`, `macro`, `macro_rules`, `elab`, `syntax`, `local`, `scoped`, `Lean.ofReduceBool`, `Lean.trustCompiler`, and any `import` outside `{Init, Std, MathMindLean}`.
2. **Kernel Compilation**: Compiles isolated UTF-8 temp file (`lean_workspace/.tmp_checks/<uuid>.lean`) via `lake env lean` (or `lean`) under timeout.
3. **Unconditional Axiom Audit**: Appends `#print axioms <theorem_name>` and rejects unresolved symbols or any axiom outside `{propext, Classical.choice, Quot.sound}`.
4. **Elaborated Signature Verification**: Appends `#check @<theorem_name>` and verifies normalized elaborated type equals normalized `expected_statement` (and is not trivially `True`).
