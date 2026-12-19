# Verified Mathematical & Computer Science References

All citations below correspond to authentic, peer-reviewed publications, standard textbooks, or official software/protocol specifications used in the design and implementation of **MathMind**.

---

## 1. Symbolic Computation, Linear Algebra & Graph Libraries

1. **SymPy** (Symbolic algebra, RREF, `rsolve`, polynomial `symmetrize`, expression simplification)
   - Meurer, A., Smith, C. P., Paprocki, M., Čertík, O., Kirpichev, S. B., Rocklin, M., Kumar, A., Ivanov, S., Moore, J. K., Singh, S., Rathnayake, T., Vig, S., Granger, B. E., Muller, R. P., Bonazzi, F., Gupta, H., Vats, S., Johansson, F., Pedregosa, F., Curry, M. J., Terrel, A. R., Roučka, Š., Saboo, A., Fernando, I., Kulal, S., Cimrman, R., & Scopatz, A. (2017). **SymPy: symbolic computing in Python**. *PeerJ Computer Science*, 3:e103. DOI: `10.7717/peerj-cs.103`.
   - Official documentation: https://www.sympy.org/

2. **NumPy** (Seeded `PCG64` PRNG, matrix/spectral computation, asymptotic regression)
   - Harris, C. R., Millman, K. J., van der Walt, S. J., Gommers, R., Virtanen, P., Cournapeau, D., Wieser, E., Taylor, J., Berg, S., Smith, N. J., Kern, R., Picus, M., Hoyer, S., van Kerkwijk, M. H., Brett, M., Haldane, A., del Río, J. F., Wiebe, M., Peterson, P., Gérard-Marchant, P., Sheppard, K., Reddy, T., Weckesser, W., Abbasi, H., Gohlke, C., & Oliphant, T. E. (2020). **Array programming with NumPy**. *Nature*, 585(7825), 357–362. DOI: `10.1038/s41586-020-2649-2`.

3. **SciPy** (Numerical optimization and scientific linear algebra routines)
   - Virtanen, P., Gommers, R., Oliphant, T. E., Haberland, M., Reddy, T., Cournapeau, D., Burovski, E., Peterson, P., Weckesser, W., Bright, J., van der Walt, S. J., Brett, M., Wilson, J., Millman, K. J., Mayorov, N., Nelson, A. R. J., Jones, E., Kern, R., Larson, E., Carey, C. J., Polat, İ., Feng, Y., Moore, E. W., VanderPlas, J., Laxalde, D., Perktold, J., Cimrman, R., Henriksen, I., Quintero, E. A., Harris, C. R., Archibald, A. M., Ribeiro, A. H., Pedregosa, F., van Mulbregt, P., & SciPy 1.0 Contributors (2020). **SciPy 1.0: fundamental algorithms for scientific computing in Python**. *Nature Methods*, 17(3), 261–272. DOI: `10.1038/s41592-019-0686-2`.

4. **NetworkX** (Representation graphs, dependency DAGs, graph invariants, isomorphism checks)
   - Hagberg, A. A., Schult, D. A., & Swart, P. J. (2008). **Exploring network structure, dynamics, and function using NetworkX**. In *Proceedings of the 7th Python in Science Conference (SciPy 2008)*, Pasadena, CA, pp. 11–15.

---

## 2. Formal Theorem Proving & Verification

5. **Lean 4** (Kernel proof checking, axiom auditing via `#print axioms`, elaborated type checking via `#check`)
   - de Moura, L., & Ullrich, S. (2021). **The Lean 4 theorem prover and programming language**. In Platzer, A., & Sutcliffe, G. (Eds.), *Automated Deduction – CADE 28: 28th International Conference on Automated Deduction*, Lecture Notes in Computer Science, vol. 12699, pp. 625–635. Springer, Cham. DOI: `10.1007/978-3-030-79876-5_37`.
   - Official documentation: https://lean-lang.org/

---

## 3. Core Mathematical & Algorithmic Foundations

6. **Berlekamp–Massey Algorithm** (Minimal linear recurrence detection over fields/rationals in Module E)
   - Berlekamp, E. R. (1968). *Algebraic Coding Theory*. McGraw-Hill, New York.
   - Massey, J. L. (1969). **Shift-register synthesis and BCH decoding**. *IEEE Transactions on Information Theory*, 15(1), 122–127. DOI: `10.1109/TIT.1969.1054260`.

7. **Weisfeiler–Lehman (1-WL) Color Refinement** (Structural graph signature hashing in Module D)
   - Weisfeiler, B., & Leman, A. (1968). **The reduction of a graph to canonical form and the algebra which appears therein**. *Nauchno-Technicheskaya Informatsia*, Series 2, No. 9, pp. 12–16.
   - Shervashidze, N., Schweitzer, P., van Leeuwen, E. J., Mehlhorn, K., & Borgwardt, K. M. (2011). **Weisfeiler-Lehman graph kernels**. *Journal of Machine Learning Research*, 12, 2539–2561.

8. **UCB1 Multi-Armed Bandit Exploration** (Interpretable empirical operator scoring in the Learning Layer)
   - Auer, P., Cesa-Bianchi, N., & Fischer, P. (2002). **Finite-time analysis of the multiarmed bandit problem**. *Machine Learning*, 47(2–3), 235–256. DOI: `10.1023/A:1013689704352`.

9. **Polynomial Ideals, Gröbner Bases, and Algebraic Invariant Discovery** (Module B/C polynomial normalization, symmetric elementary basis, and Vandermonde nullspace invariant generation)
   - Buchberger, B. (1965). *Ein Algorithmus zum Auffinden der Basiselemente des Restklassenringes nach einem nulldimensionalen Polynomideal* (Doctoral dissertation, University of Innsbruck). English translation: Buchberger, B. (2006). **Bruno Buchberger's PhD thesis 1965: An algorithm for finding the basis elements of the residue class ring of a zero dimensional polynomial ideal**. *Journal of Symbolic Computation*, 41(3–4), 475–511. DOI: `10.1016/j.jsc.2005.09.007`.
   - Cox, D. A., Little, J., & O'Shea, D. (2015). *Ideals, Varieties, and Algorithms: An Introduction to Computational Algebraic Geometry and Commutative Algebra* (4th ed.). Springer. DOI: `10.1007/978-3-319-16721-3`.
   - Sankaranarayanan, S., Sipma, H. B., & Manna, Z. (2004). **Non-linear loop invariant generation using Gröbner bases**. In *Proceedings of the 31st ACM SIGPLAN-SIGACT Symposium on Principles of Programming Languages (POPL '04)*, pp. 318–329. ACM. DOI: `10.1145/964001.964028`.

---

## 4. Agent Tool & Protocol Standards

10. **Model Context Protocol (MCP)** (Typed tool discovery, resource URIs, and `stdio` / `streamable-http` / `sse` transports)
    - Model Context Protocol Specification: https://modelcontextprotocol.io/
    - Python SDK (`mcp==2.3.0`, `mcp.server.mcpserver.MCPServer`).

---

## 5. Classical Benchmark & Demo Problem Origins

- **Euler's Prime-Generating Polynomial** ($n^2 - n + 41$): First noted by Leonhard Euler in 1772 (prime for $0 \le n \le 40$, composite at $n = 41 = 41^2$ and $n = 40 \implies 1601$ wait: $n=41 \implies 41^2$). Used in Demo 4 and false-conjecture refutation benchmarks.
- **Fibonacci, Lucas, and Linear Recurrence Identities**: Classical constant-coefficient linear recurrences and closed-form Binet/generating-function representations.
- **Cayley's Theorem / Matrix-Group Representations**: Finite group Cayley tables vs. permutation matrix representations used in cross-domain isomorphism and abstraction tests.
