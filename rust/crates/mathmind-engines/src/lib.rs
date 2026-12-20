//! MathMind reasoning engines.
//!
//! Native Rust ports of the deterministic parts of the Python engine layer
//! (`backend/mathmind/engines/`). Everything is exact: symbolic inputs are
//! parsed by [`mathmind_core::expr`], polynomial manipulation uses rational
//! arithmetic, and linear algebra is performed over `BigRational` (modular
//! work happens in `GF(p)`).
//!
//! Modules:
//!
//! - [`structure`] (Module A): 8-domain structural analyzer producing an AST,
//!   a deduplicated dependency DAG, an operation histogram, symmetry
//!   generators, a SHA-256 structural fingerprint, and guarded symbolic
//!   equivalence checks (`INCONCLUSIVE` on a non-constant residual).
//! - [`representation`] (Module B): representation discovery across
//!   algebraic, recurrence/matrix, graph, optimization, and symmetric
//!   transforms, recorded in a typed [`representation::RepresentationGraph`].
//! - [`invariant`] (Module C): exact rational linear/quadratic invariants,
//!   modular/matrix/graph invariants, and Lean statement skeletons, with
//!   `CANDIDATE`/`EXPERIMENTAL` tags only (never `VERIFIED`).
//! - [`analogy`] (Module D): 1-WL structural hashes, spectral/structural
//!   alignment classified as `EXACT_ISOMORPHISM` through
//!   `SUPERFICIAL_RESEMBLANCE`, and claim transfer that stays `INCONCLUSIVE`
//!   on a non-constant symbolic residual.
//! - [`recursion`] (Module E): exact linear-recurrence detection
//!   (Hankel/RREF plus Berlekamp-Massey), finite-difference polynomial forms,
//!   fixed points, matrix block/Kronecker self-similarity, repeated AST
//!   subexpressions, hierarchical graph decomposition, and a non-circularity
//!   guard for recursive definitions.
//! - [`counterexample`] (Module F): bounded exhaustive/boundary/degenerate/
//!   seeded-random conjecture attacks over scalars, graphs, and matrices with
//!   exact evaluation, witness minimization, and weakest-restriction
//!   proposals; the verdict is always one of `COUNTEREXAMPLE_FOUND`,
//!   `NO_COUNTEREXAMPLE_WITHIN_BOUNDS`, `SYMBOLICALLY_VERIFIED`, or
//!   `INCONCLUSIVE`.
//! - [`abstraction`] (Module G): explicit axiom checking against a hierarchy
//!   from `Magma` to `Field`, `VectorSpace`, `Lattice`, `MetricSpace`, and
//!   topological spaces, with preserved/lost property tracking, a
//!   concrete/abstract mapping, statement transfer, and refinement.
//! - [`experiment`] (Module H): reproducible seeded sweeps, numerical
//!   evaluation, Monte Carlo, bounded exhaustive enumeration, and asymptotic
//!   scaling, recorded as structured [`experiment::ExperimentRecord`]s with
//!   exact pattern detection; findings are typed by
//!   [`experiment::ExperimentalStatus`], which has no `VERIFIED` variant, so
//!   experiments can never promote themselves to proofs.
//! - [`number_theory`]: deterministic Miller-Rabin, bounded Pollard rho
//!   factorization, extended GCD/CRT, linear Diophantine families, Euler's
//!   totient, rational generating-function extraction, and sequence patterns.
//! - [`calculus`]: pattern-table integration with explicit unsupported forms,
//!   exact rational Taylor series/composition, and constant-coefficient ODEs.
//!
//! Supporting modules [`linalg`], [`polynomial`], [`graph`], and [`support`]
//! hold the exact primitives shared by the engines.

pub mod abstraction;
pub mod analogy;
pub mod calculus;
pub mod counterexample;
pub mod experiment;
pub mod graph;
pub mod invariant;
pub mod linalg;
pub mod number_theory;
pub mod polynomial;
pub mod recursion;
pub mod representation;
pub mod structure;
pub mod support;

pub use abstraction::{
    AbstractStructure, AbstractionResult, ClassificationOutcome, ConcreteObject, RefinementResult,
    TransferResult, abstract_object, classify_structure, refine_abstraction,
    transfer_verified_result,
};
pub use analogy::{
    AnalogyTransferResult, StructuralSignature, transfer_analogy, translate_witness,
};
pub use calculus::{
    IntegrationOutcome, QuadraticRoot, SecondOrderSolution, UnsupportedIntegration, compose_series,
    integrate, second_order_general_solution, solve_first_order_ode, solve_second_order_ode,
    taylor_series,
};
pub use counterexample::{
    AttackInput, ConjectureAttackResult, CounterexampleVerdict, CounterexampleWitness,
    SearchBounds, SearchDomain, SeededRng, attack_conjecture,
};
pub use experiment::{
    DetectedPattern, ExperimentConfig, ExperimentRecord, ExperimentResult, ExperimentType,
    ExperimentalFinding, ExperimentalStatus, run_experiment,
};
pub use graph::Graph;
pub use invariant::{InvariantDiscoveryResult, discover_invariants};
pub use number_theory::{
    DiophantineSolution, SequencePattern, chinese_remainder, detect_sequence_pattern,
    euler_totient, extended_gcd, factorize, generating_function_coefficient,
    generating_function_coefficients, is_prime, rational_nth_root, solve_linear_diophantine,
};
pub use recursion::{
    CircularityAnalysis, FiniteDifferenceResult, LinearRecurrenceResult, RecursionAnalysisResult,
    RecursionInput, analyze_recursion, compute_finite_differences, detect_linear_recurrence,
};
pub use representation::{
    RELATION_APPROXIMATION, RELATION_EQUIVALENT, RELATION_IMPLIES, RepresentationGraph,
    RepresentationNode, RepresentationSearchResult, discover_representations,
};
pub use structure::{
    ASTNode, DependencyDag, ParsedStructure, StructureDomain, StructureResult,
    check_symbolic_equivalence, detect_domain, parse_and_analyze,
};
pub use support::structural_fingerprint;
