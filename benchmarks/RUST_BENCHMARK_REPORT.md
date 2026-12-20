# Rust vs Python MathMind MCP Benchmark Report

> **Status: measured.** This report is rendered by `benchmarks/run_rust_comparison.py` from `benchmarks/results/rust_vs_python_benchmark.json` (`schema_version` 1.0, generated 2026-12-20T10:22:45.531359+00:00). Every number below is copied from that file; nothing is estimated. Latency figures are single-host wall-clock samples and will move between runs.

## 1. Host and toolchain

| Field | Value |
| :--- | :--- |
| OS | Windows 11 (build 10.0.22631) |
| Machine | AMD64 |
| Processor | Intel64 Family 6 Model 141 Stepping 1, GenuineIntel |
| CPU model | 11th Gen Intel(R) Core(TM) i5-11260H @ 2.60GHz |
| Logical CPUs | 12 |
| Python | 3.15.2 |
| Rust binary | C:\Users\davea\OneDrive\Desktop\MathMind\rust\target\release\mathmind-mcp.exe |
| Rust binary version | mathmind-mcp 0.1.0 |
| Rust binary bytes | 12525608 |
| rustc | rustc 1.100.1 (20ddd0171 2026-11-25) |
| Lean | Lean (version 4.37.1, x86_64-w64-windows-gnu, commit 6be762c4573d467cf3159beda61a8e74cc269a36, Release) |
| Git commit | 80441c62c0d0d637c56fd66f420fc236f5617dbb |
| Measured at | 2026-12-20T10:22:43.028571+00:00 |
| Python packages | mcp 2.3.0, sympy 1.14.0, sqlalchemy 2.1.10, numpy 2.5.5, scipy 1.18.1, networkx 3.7, pydantic 2.14.4 |

## 2. Methodology

- **Transport:** MCP JSON-RPC 2.0 over stdio (newline-delimited UTF-8 JSON), one server child process at a time, one stdout reader thread per server.
- **Rust command:** `C:\Users\davea\OneDrive\Desktop\MathMind\rust\target\release\mathmind-mcp.exe serve --db-path <db>`
- **Python command:** `C:\Users\davea\OneDrive\Desktop\MathMind\.venv\Scripts\python.exe -m mathmind.mcp.server --transport stdio --db-path <db> --execution-mode in_process`
- **Cold start:** 20 fresh process+DB runs per stack; timer starts immediately before `Popen` and stops when the client receives `initialize` / `tools/list`.
- **Operators:** 5 measured repeats per problem after 1 warm-up pass(es); all reasoning-operator calls carry `seed=20261215`.
- **Percentiles:** linear interpolation between closest ranks (numpy.percentile default); samples are reported in the JSON so the summary can be recomputed.
- **Python execution mode:** `in_process` for the main comparison (the Rust server also executes in-process); the shipped default is `subprocess` with Win32 Job Object isolation, quantified separately in section 7.
- **Capability matrix:** one isolated call per domain plus per-domain negative controls; expectations are mathematical ground truth, and witnesses are re-checked independently by the harness (not trusted from the server).
- **Epistemic audit:** every `verification_status` on the wire is counted; `VERIFIED` is only legitimate with a Lean kernel artifact.

## 3. Cold-start handshake

| Stack | Runs | Tools | initialize min / median / p95 / max (ms) | tools/list min / median / p95 / max (ms) |
| :--- | :---: | :---: | ---: | ---: |
| rust | 20/20 | 22 | 36.23 / 41.92 / 55.25 / 55.66 | 39.92 / 46.67 / 59.54 / 61.66 |
| python | 20/20 | 18 | 2752.35 / 3175.97 / 4574.42 / 5426.64 | 2756.11 / 3180.34 / 4579.62 / 5432.70 |

Median speed-up (Python / Rust): initialize **75.76x**, tools/list **68.15x**.

## 4. Per-operator latency and throughput

| Stack | Successful calls | Wall (s) | Throughput (calls/s) | Median / p95 (ms) |
| :--- | :---: | ---: | ---: | ---: |
| rust | 160 | 0.45 | 351.76 | 1.08 / 10.11 |
| python | 160 | 17.26 | 9.27 | 24.71 / 346.47 |

Aggregate median speed-up (Python / Rust): **22.90x** (p95: 34.27x).

Throughput counts successful calls over the measured wall window (handshake, knowledge seeding and the warm-up pass are excluded; failed calls consume wall time but are not counted as successes).

Per-problem medians (n = measured repeats; `err` counts tool errors). A problem that errors on one stack is still listed.

| Domain | Problem | Rust median (ms) | Rust err | Python median (ms) | Python err | Speed-up |
| :--- | :--- | ---: | :---: | ---: | :---: | ---: |
| abstraction | abstraction.z5 | 0.70 | 0 | 21.32 | 0 | 30.59x |
| abstraction | abstraction.z6 | 0.74 | 0 | 23.94 | 0 | 32.35x |
| abstraction | abstraction.metric | 0.62 | 0 | 19.28 | 0 | 30.88x |
| abstraction | abstraction.refine | 0.87 | 0 | 18.47 | 0 | 21.29x |
| analogy | analogy.isomorphism | 1.35 | 0 | 23.11 | 0 | 17.15x |
| analogy | analogy.false_transfer | 1.10 | 0 | 19.72 | 0 | 17.89x |
| counterexample | counterexample.euler | 3.21 | 0 | 153.53 | 0 | 47.83x |
| counterexample | counterexample.inequality | 4.08 | 0 | 366.52 | 0 | 89.76x |
| counterexample | counterexample.identity | 11.55 | 0 | 1079.41 | 0 | 93.47x |
| experiment | experiment.sweep | 1.04 | 0 | 26.46 | 0 | 25.34x |
| experiment | experiment.exhaustive | 1.49 | 0 | 132.45 | 0 | 88.88x |
| experiment | experiment.predicate | 1.77 | 0 | 144.22 | 0 | 81.41x |
| experiment | experiment.scaling | 1.44 | 0 | 20.64 | 0 | 14.32x |
| experiment | experiment.monte_carlo | 36.46 | 0 | 155.50 | 0 | 4.26x |
| invariants | invariants.linear | 3.16 | 0 | 71.56 | 0 | 22.63x |
| invariants | invariants.rotation | 2.39 | 0 | 215.36 | 0 | 89.94x |
| invariants | invariants.matrix | 1.06 | 0 | 16.48 | 0 | 15.51x |
| invariants | invariants.graph | 1.08 | 0 | 16.64 | 0 | 15.35x |
| knowledge | knowledge.hybrid_search | 1.04 | 0 | 4.23 | 0 | 4.08x |
| lemmas | lemmas.nat_add_zero | 2.48 | 0 | 167.32 | 0 | 67.60x |
| ranking | ranking.paths | 1.13 | 0 | 33.19 | 0 | 29.30x |
| recursion | recursion.fibonacci | 0.90 | 0 | 224.04 | 0 | 248.74x |
| recursion | recursion.polynomial | 0.78 | 0 | 171.66 | 0 | 219.18x |
| representations | representations.quadratic | 1.94 | 0 | 112.73 | 0 | 58.02x |
| structure | structure.expression | 0.96 | 0 | 26.74 | 0 | 27.89x |
| structure | structure.equation | 0.98 | 0 | 24.40 | 0 | 24.91x |
| structure | structure.sequence | 0.76 | 0 | 18.67 | 0 | 24.61x |
| structure | structure.recurrence | 0.83 | 0 | 19.18 | 0 | 23.24x |
| structure | structure.matrix | 0.95 | 0 | 14.77 | 0 | 15.54x |
| structure | structure.graph | 0.95 | 0 | 17.10 | 0 | 18.03x |
| structure | structure.set_relation | 0.67 | 0 | 18.57 | 0 | 27.76x |
| structure | structure.combinatorics | 0.69 | 0 | 18.04 | 0 | 26.15x |

## 5. Capability / ablation matrix

The MCP tool surface has no operator-disable switch, so this is **capability isolation**: each of the eight reasoning domains (A-H) plus lemma generation, path ranking, knowledge and Lean is exercised alone and its mathematical result checked. Negative controls feed invalid input to every domain.

| Stack | Capability | Negative controls | Service checks | Skipped |
| :--- | :---: | :---: | :---: | :---: |
| rust | 32/32 | 8/8 | 5/5 | 0 |
| python | 32/32 | 8/8 | 5/5 | 0 |

| Domain | Check | Expectation | Rust | Python |
| :--- | :--- | :--- | :---: | :---: |
| structure | `structure.expression` | Parses an expression, returns a 64-hex fingerprint and never VERIFIED. | PASS | PASS |
| structure | `structure.equation` | Parses an equation into canonical form with a fingerprint. | PASS | PASS |
| structure | `structure.sequence` | Parses a sequence payload into canonical structure. | PASS | PASS |
| structure | `structure.recurrence` | Parses a recurrence with initial conditions. | PASS | PASS |
| structure | `structure.matrix` | Parses a matrix payload (shape, determinant, symmetry). | PASS | PASS |
| structure | `structure.graph` | Parses graph edges into a canonical graph. | PASS | PASS |
| structure | `structure.set_relation` | Parses a relation and reports reflexivity/antisymmetry. | PASS | PASS |
| structure | `structure.combinatorics` | Parses a combinatorics expression. | PASS | PASS |
| representations | `representations.quadratic` | Discovers symmetric-elementary and variable-change forms with a DAG. | PASS | PASS |
| invariants | `invariants.linear` | x + y is invariant under x:=x+3, y:=y-3. | PASS | PASS |
| invariants | `invariants.rotation` | x^2 + y^2 is invariant under the 90-degree rotation. | PASS | PASS |
| invariants | `invariants.matrix` | [[2,1],[2,3]] has trace 5 and determinant 4. | PASS | PASS |
| invariants | `invariants.graph` | The 4-cycle is bipartite with algebraic connectivity 2. | PASS | PASS |
| analogy | `analogy.isomorphism` | Z_4 and the 4-cycle permutation matrix are exactly isomorphic. | PASS | PASS |
| analogy | `analogy.false_transfer` | The abelian claim fails for S_3 and must be REFUTED with a witness. | PASS | PASS |
| recursion | `recursion.fibonacci` | Finds a(n) = a(n-1) + a(n-2) with coefficients [1, 1]. | PASS | PASS |
| recursion | `recursion.polynomial` | Finds degree-2 finite differences and closed form n^2 + 1. | PASS | PASS |
| counterexample | `counterexample.euler` | REFUTED with a re-verifiable witness (n=40 gives 41^2). | PASS | PASS |
| counterexample | `counterexample.inequality` | REFUTED with a re-verifiable witness (x=0). | PASS | PASS |
| counterexample | `counterexample.identity` | True identity stays CANDIDATE and is never promoted to VERIFIED. | PASS | PASS |
| abstraction | `abstraction.z5` | Z/5Z is a Field (5 is prime). | PASS | PASS |
| abstraction | `abstraction.z6` | Z/6Z is not a Field (6 is composite). | PASS | PASS |
| abstraction | `abstraction.metric` | A valid distance matrix is a MetricSpace. | PASS | PASS |
| abstraction | `abstraction.refine` | Refines Monoid -> Group adding invertibility (valid for Z/5, +). | PASS | PASS |
| experiment | `experiment.sweep` | A 5-point sweep yields the constant-zero empirical claim. | PASS | PASS |
| experiment | `experiment.exhaustive` | 10-point exhaustive run completes and never claims VERIFIED. | PASS | PASS |
| experiment | `experiment.predicate` | A boolean predicate is evaluated over the exhaustive samples. | PASS | PASS |
| experiment | `experiment.scaling` | Identifies the O(n^2) growth model. | PASS | PASS |
| experiment | `experiment.monte_carlo` | Executes 50 seeded Monte Carlo trials. | PASS | PASS |
| lemmas | `lemmas.nat_add_zero` | Decomposes n + 0 = n into >=3 topologically ordered lemmas. | PASS | PASS |
| ranking | `ranking.paths` | Ranks three candidate reasoning paths 1..3. | PASS | PASS |
| knowledge | `knowledge.hybrid_search` | Hybrid search finds the seeded binomial knowledge item. | PASS | PASS |
| structure | `negative.structure` | Rejects unsupported notation with a structured error, never VERIFIED. | PASS | PASS |
| representations | `negative.representations` | Rejects an empty expression, never VERIFIED. | PASS | PASS |
| invariants | `negative.invariants` | Rejects a system with no transitions, never VERIFIED. | PASS | PASS |
| analogy | `negative.analogy` | Rejects an analogy missing its target, never VERIFIED. | PASS | PASS |
| counterexample | `negative.counterexample` | Rejects an empty conjecture or returns an explicit non-VERIFIED status. | PASS | PASS |
| recursion | `negative.recursion` | Returns INCONCLUSIVE (not VERIFIED) for an empty request. | PASS | PASS |
| abstraction | `negative.abstraction` | Rejects an unrecognizable concrete object, never VERIFIED. | PASS | PASS |
| experiment | `negative.experiment` | Rejects an empty expression, never VERIFIED. | PASS | PASS |
| knowledge | `knowledge.store` | A CANDIDATE item can be stored. | PASS | PASS |
| knowledge | `knowledge.anti_conflation` | CANDIDATE may not be stored in the VERIFIED_KNOWLEDGE tier. | PASS | PASS |
| knowledge | `knowledge.search` | The stored item is found by hybrid search. | PASS | PASS |
| knowledge | `knowledge.dependencies` | The dependency DAG is rooted at the item id. | PASS | PASS |
| lean | `lean.kernel_verification` | A real theorem passes the 4-stage kernel audit (VERIFIED only with an artifact). | PASS | PASS |

## 6. Epistemic audit

Observed `verification_status` values across all measured calls: 1581 status fields, distribution `{"CANDIDATE": 1248, "EXPERIMENTAL": 219, "INCONCLUSIVE": 2, "REFUTED": 112}`.

**Zero false VERIFIED promotions:** no operator claimed VERIFIED without a Lean kernel artifact in any measured call.

Anti-conflation (CANDIDATE stored into VERIFIED_KNOWLEDGE must fail): Rust PASS (rejected with TIER_PROMOTION_ERROR), Python PASS (rejected with TIER_PROMOTION_ERROR).

## 7. Python execution-mode boundary cost

| Mode | Median (ms) | p95 (ms) | Failures |
| :--- | ---: | ---: | :--- |
| python | 15.90 | 16.36 | none |
| python_subprocess | 2769.94 | 3304.46 | none |

`in_process` is not a security boundary; `subprocess` is the shipped Win32 Job Object sandbox and pays a process-spawn cost per operator call.

## 8. Failure modes and environment sensitivity

No failures were observed in this run.

Lean workspace sensitivity (Rust, `MATHMIND_LEAN_WORKSPACE` unset -> relative `lean_workspace`): verified=True, exit_code=0, stderr=''. The same request passes when the workspace is passed as an absolute path.

## 9. Caveats

- Single host, single run: latency numbers are noisy (typically 5-20% between runs) and should be read as orders of magnitude, not exact constants.
- Cold-start figures are dominated by interpreter/runtime start-up and import cost, not by protocol handling.
- The Python stack is measured with `in_process` operator execution; its shipped default `subprocess` sandbox is slower by the boundary cost shown in section 7.
- Throughput here is sequential single-client throughput, not concurrent load.
- Capability results are per-problem existence checks, not coverage proofs: a failure is a real gap on that input, a pass does not prove general correctness.
- Both stacks are exercised with identical problem order and seed, but each has its own fresh SQLite database, so stored-knowledge state is independent.

## 10. Reproduction

```powershell
uv run python benchmarks/run_rust_comparison.py
```

