//! Module F: counterexample and conjecture attack.
//!
//! Native port of `backend/mathmind/engines/counterexample.py`. A conjecture is
//! parsed into premise/conclusion clauses and attacked across four strategies:
//!
//! 1. boundary and degenerate instances,
//! 2. seeded randomized trials ([`SeededRng`]),
//! 3. bounded exhaustive search,
//! 4. an exact symbolic-difference check for polynomial equalities.
//!
//! Every scalar value is an exact [`BigRational`]; graph and matrix instances
//! are evaluated exactly as well. Discovered witnesses are greedily minimized
//! while they still refute the conjecture, and the weakest evidence-backed
//! domain restrictions are proposed for the surviving witnesses.
//!
//! The verdict is always one of the four explicit outcomes in
//! [`CounterexampleVerdict`]: counterexample found, no counterexample within
//! bounds, symbolically verified, or inconclusive. Nothing is ever promoted to
//! `VERIFIED`.

use std::collections::{BTreeMap, BTreeSet};

use mathmind_core::VerificationStatus;
use mathmind_core::expr::Expr;
use mathmind_core::schemas::{CandidateResult, EvidenceItem, JsonMap};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};
use serde_json::json;

use crate::graph::Graph;
use crate::linalg::{self, Matrix};
use crate::polynomial::Poly;
use crate::support::{eval_at, expr_symbols, json_map};

// ---------------------------------------------------------------------------
// Verdicts and domains
// ---------------------------------------------------------------------------

/// Explicit outcome of a conjecture attack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CounterexampleVerdict {
    /// A concrete witness refutes the conjecture.
    CounterexampleFound,
    /// No witness was found inside the configured bounds.
    NoCounterexampleWithinBounds,
    /// The conclusion is an exact polynomial identity.
    SymbolicallyVerified,
    /// Neither a witness nor enough valid instances to say anything.
    Inconclusive,
}

impl CounterexampleVerdict {
    /// Stable upper-case label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CounterexampleFound => "COUNTEREXAMPLE_FOUND",
            Self::NoCounterexampleWithinBounds => "NO_COUNTEREXAMPLE_WITHIN_BOUNDS",
            Self::SymbolicallyVerified => "SYMBOLICALLY_VERIFIED",
            Self::Inconclusive => "INCONCLUSIVE",
        }
    }

    /// Corresponding epistemic status (never `VERIFIED`).
    pub const fn verification_status(self) -> VerificationStatus {
        match self {
            Self::CounterexampleFound => VerificationStatus::Refuted,
            Self::SymbolicallyVerified => VerificationStatus::Candidate,
            Self::NoCounterexampleWithinBounds => VerificationStatus::Experimental,
            Self::Inconclusive => VerificationStatus::Inconclusive,
        }
    }
}

/// Mathematical domain the conjecture is searched in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchDomain {
    /// All integers.
    Integers,
    /// Non-negative integers.
    Naturals,
    /// Rational points standing in for the reals.
    Reals,
    /// Rational points standing in for an algebraic structure.
    Algebra,
    /// Small finite graphs.
    Graph,
    /// Small exact matrices.
    Matrix,
}

impl SearchDomain {
    /// Stable lower-case name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Integers => "integers",
            Self::Naturals => "naturals",
            Self::Reals => "reals",
            Self::Algebra => "algebra",
            Self::Graph => "graph",
            Self::Matrix => "matrix",
        }
    }

    /// Whether the domain binds variables to rational scalars.
    pub const fn is_scalar(self) -> bool {
        matches!(
            self,
            Self::Integers | Self::Naturals | Self::Reals | Self::Algebra
        )
    }
}

/// Search budget for an attack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchBounds {
    /// Magnitude bound for exhaustive ranges.
    pub bound: i64,
    /// Randomized trials.
    pub trials: usize,
    /// Deterministic PRNG seed.
    pub seed: u64,
}

impl Default for SearchBounds {
    fn default() -> Self {
        Self {
            bound: 20,
            trials: 200,
            seed: 20_261_215,
        }
    }
}

/// Input of [`attack_conjecture`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttackInput {
    /// Conjecture text, e.g. `if n > 0 then n^2 > n`.
    pub conjecture: String,
    /// Search domain.
    pub domain: SearchDomain,
    /// Explicit variables (inferred from the clauses when empty).
    pub variables: Vec<String>,
    /// Extra premise clauses.
    pub assumptions: Vec<String>,
    /// Search budget.
    pub bounds: SearchBounds,
}

impl AttackInput {
    /// Conjecture in a domain with default bounds and inferred variables.
    pub fn new(conjecture: impl Into<String>, domain: SearchDomain) -> Self {
        Self {
            conjecture: conjecture.into(),
            domain,
            variables: Vec::new(),
            assumptions: Vec::new(),
            bounds: SearchBounds::default(),
        }
    }
}

// ---------------------------------------------------------------------------
// Seeded PRNG
// ---------------------------------------------------------------------------

/// Deterministic xorshift64* generator: identical seeds give identical runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeededRng {
    state: u64,
}

impl SeededRng {
    /// Seed the generator (zero is remapped to a fixed non-zero state).
    pub fn new(seed: u64) -> Self {
        let state = seed
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .max(1)
            .rotate_left(17)
            .max(1);
        Self { state }
    }

    /// Next raw 64-bit value.
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform integer in `[low, high]` (inclusive; `low` when empty).
    pub fn gen_range(&mut self, low: i64, high: i64) -> i64 {
        if high <= low {
            return low;
        }
        // i128 avoids overflow when the endpoints span the full i64 range.
        let span = i128::from(high) - i128::from(low) + 1;
        let offset = i128::from(self.next_u64()) % span;
        (i128::from(low) + offset) as i64
    }

    /// Uniform exact rational with numerator in `[-bound, bound]` and
    /// denominator in `[1, max_denominator]`.
    pub fn next_rational(&mut self, bound: i64, max_denominator: i64) -> BigRational {
        let numerator = self.gen_range(-bound, bound);
        let denominator = self.gen_range(1, max_denominator.max(1));
        BigRational::new(BigInt::from(numerator), BigInt::from(denominator))
    }

    /// Uniform choice from a slice.
    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        let index = (self.next_u64() % items.len() as u64) as usize;
        items.get(index)
    }
}

// ---------------------------------------------------------------------------
// Conjecture parsing
// ---------------------------------------------------------------------------

/// A conjecture split into premise and conclusion clauses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedConjecture {
    /// Original text, never mutated.
    pub original: String,
    /// Premise clauses (empty for a plain statement).
    pub premise_clauses: Vec<String>,
    /// Conclusion clauses.
    pub conclusion_clauses: Vec<String>,
}

impl ParsedConjecture {
    /// Split `conjecture` into `(premise, conclusion)` clauses, appending the
    /// conjunction of every assumption to the premises.
    pub fn parse(conjecture: &str, assumptions: &[String]) -> Self {
        let (premise, conclusion) = split_implication(conjecture);
        let mut premise_clauses = premise
            .as_deref()
            .map(split_conjunction)
            .unwrap_or_default();
        for assumption in assumptions {
            if !assumption.trim().is_empty() {
                premise_clauses.extend(split_conjunction(assumption));
            }
        }
        Self {
            original: conjecture.to_owned(),
            premise_clauses,
            conclusion_clauses: split_conjunction(&conclusion),
        }
    }
}

/// Split `A => B`, `A -> B`, or `if A then B` into `(premise, conclusion)`.
pub fn split_implication(text: &str) -> (Option<String>, String) {
    let trimmed = text.trim();
    let lower = trimmed.to_lowercase();
    if lower.starts_with("if ")
        && let Some(position) = lower.rfind(" then ")
    {
        let premise = trimmed[3..position].trim();
        let conclusion = trimmed[position + 6..].trim();
        if !premise.is_empty() && !conclusion.is_empty() {
            return (Some(premise.to_owned()), conclusion.to_owned());
        }
    }
    for arrow in ["=>", "->"] {
        if let Some(position) = trimmed.find(arrow) {
            let premise = trimmed[..position].trim();
            let conclusion = trimmed[position + arrow.len()..].trim();
            if !premise.is_empty() && !conclusion.is_empty() {
                return (Some(premise.to_owned()), conclusion.to_owned());
            }
        }
    }
    (None, trimmed.to_owned())
}

/// Relational operator of a scalar clause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationOp {
    /// `=`
    Eq,
    /// `!=`
    Ne,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
}

impl RelationOp {
    /// Parse an operator prefix (longest operators first).
    pub fn parse_prefix(text: &str) -> Option<Self> {
        Self::parse_prefix_with_len(text).map(|(op, _)| op)
    }

    /// Parse an operator prefix and report how many bytes it consumed.
    fn parse_prefix_with_len(text: &str) -> Option<(Self, usize)> {
        for (symbol, op) in [
            ("<=", Self::Le),
            (">=", Self::Ge),
            ("!=", Self::Ne),
            ("==", Self::Eq),
            ("<", Self::Lt),
            (">", Self::Gt),
            ("=", Self::Eq),
        ] {
            if text.starts_with(symbol) {
                return Some((op, symbol.len()));
            }
        }
        None
    }

    /// Source symbol.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }

    /// Exact comparison on rationals.
    pub fn evaluate(self, lhs: &BigRational, rhs: &BigRational) -> bool {
        match self {
            Self::Eq => lhs == rhs,
            Self::Ne => lhs != rhs,
            Self::Lt => lhs < rhs,
            Self::Le => lhs <= rhs,
            Self::Gt => lhs > rhs,
            Self::Ge => lhs >= rhs,
        }
    }
}

/// Split a relational clause into `(lhs, op, rhs)` at bracket depth zero.
///
/// Single pass over the input: each position only inspects the remaining
/// suffix as a borrowed slice, so the whole scan is `O(n)`.
pub fn split_relation(text: &str) -> Option<(String, RelationOp, String)> {
    let mut depth: i64 = 0;
    for (index, ch) in text.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ if depth == 0 => {
                if let Some((op, length)) = RelationOp::parse_prefix_with_len(&text[index..]) {
                    let lhs = text[..index].trim();
                    let rhs = text[index + length..].trim();
                    if !lhs.is_empty() && !rhs.is_empty() {
                        return Some((lhs.to_owned(), op, rhs.to_owned()));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Split `A and B`, `A & B`, or `A, B` at bracket depth zero.
pub fn split_conjunction(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut parts = Vec::new();
    let mut buffer = String::new();
    let mut depth: i64 = 0;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            '(' | '[' => {
                depth += 1;
                buffer.push(ch);
                index += 1;
            }
            ')' | ']' => {
                depth -= 1;
                buffer.push(ch);
                index += 1;
            }
            ',' | '&' if depth == 0 => {
                let segment = buffer.trim();
                if !segment.is_empty() {
                    parts.push(segment.to_owned());
                }
                buffer.clear();
                index += 1;
            }
            _ if depth == 0
                && index > 0
                && chars[index..(index + 5).min(chars.len())]
                    .iter()
                    .collect::<String>()
                    .to_lowercase()
                    == " and " =>
            {
                let segment = buffer.trim();
                if !segment.is_empty() {
                    parts.push(segment.to_owned());
                }
                buffer.clear();
                index += 5;
            }
            _ => {
                buffer.push(ch);
                index += 1;
            }
        }
    }
    let tail = buffer.trim();
    if !tail.is_empty() {
        parts.push(tail.to_owned());
    }
    parts
}

// ---------------------------------------------------------------------------
// Clause evaluation
// ---------------------------------------------------------------------------

/// Three-valued (plus undefined) outcome of evaluating one clause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClauseOutcome {
    /// The clause holds.
    True,
    /// The clause fails.
    False,
    /// A subexpression was undefined (division by zero, ...).
    Undefined {
        /// Human-readable reason.
        detail: String,
    },
    /// The clause could not be decided.
    Unknown,
}

impl ClauseOutcome {
    /// Whether the outcome is a definite truth value.
    pub const fn is_definite(&self) -> bool {
        matches!(self, Self::True | Self::False)
    }
}

/// Evaluated clause with rendered side values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClauseEvaluation {
    /// Truth outcome.
    pub outcome: ClauseOutcome,
    /// Rendered left value, when available.
    pub lhs_value: Option<String>,
    /// Rendered right value, when available.
    pub rhs_value: Option<String>,
}

impl ClauseEvaluation {
    fn unknown() -> Self {
        Self {
            outcome: ClauseOutcome::Unknown,
            lhs_value: None,
            rhs_value: None,
        }
    }

    fn undefined(lhs: Option<String>, rhs: Option<String>) -> Self {
        Self {
            outcome: ClauseOutcome::Undefined {
                detail: "undefined subexpression".to_owned(),
            },
            lhs_value: lhs,
            rhs_value: rhs,
        }
    }

    fn decided(outcome: bool, lhs: String, rhs: String) -> Self {
        Self {
            outcome: if outcome {
                ClauseOutcome::True
            } else {
                ClauseOutcome::False
            },
            lhs_value: Some(lhs),
            rhs_value: Some(rhs),
        }
    }
}

/// Kind of integer predicate understood by the scalar evaluator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntegerPredicate {
    /// `prime(expr)`
    Prime,
    /// `even(expr)`
    Even,
    /// `odd(expr)`
    Odd,
}

impl IntegerPredicate {
    /// Stable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Prime => "prime",
            Self::Even => "even",
            Self::Odd => "odd",
        }
    }
}

/// Rewrite `<expr> is prime|even|odd` to `prime(<expr>)` etc.
fn normalize_scalar_clause(clause: &str) -> String {
    let trimmed = clause.trim();
    let lower = trimmed.to_lowercase();
    if let Some(position) = lower.rfind(" is ") {
        let predicate = lower[position + 4..].trim();
        if matches!(predicate, "prime" | "even" | "odd") {
            return format!("{predicate}({})", trimmed[..position].trim());
        }
    }
    trimmed.to_owned()
}

fn parse_predicate_call(clause: &str) -> Option<(IntegerPredicate, &str)> {
    let clause = clause.trim();
    let open = clause.find('(')?;
    let close = clause.rfind(')')?;
    if close <= open || close + 1 != clause.len() {
        return None;
    }
    let kind = match clause[..open].trim().to_lowercase().as_str() {
        "prime" => IntegerPredicate::Prime,
        "even" => IntegerPredicate::Even,
        "odd" => IntegerPredicate::Odd,
        _ => return None,
    };
    Some((kind, clause[open + 1..close].trim()))
}

fn pow_mod(mut base: u64, mut exponent: u64, modulus: u64) -> u64 {
    if modulus == 1 {
        return 0;
    }
    let mut result = 1u64;
    base %= modulus;
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = (u128::from(result) * u128::from(base) % u128::from(modulus)) as u64;
        }
        base = (u128::from(base) * u128::from(base) % u128::from(modulus)) as u64;
        exponent >>= 1;
    }
    result
}

fn is_prime_u64(value: u64) -> bool {
    if value < 2 {
        return false;
    }
    for small in [2u64, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
        if value == small {
            return true;
        }
        if value % small == 0 {
            return false;
        }
    }
    let mut d = value - 1;
    let mut r = 0u32;
    while d % 2 == 0 {
        d /= 2;
        r += 1;
    }
    'witness: for base in [2u64, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
        let mut x = pow_mod(base % value, d, value);
        if x == 1 || x == value - 1 {
            continue;
        }
        for _ in 0..r.saturating_sub(1) {
            x = (u128::from(x) * u128::from(x) % u128::from(value)) as u64;
            if x == value - 1 {
                continue 'witness;
            }
        }
        return false;
    }
    true
}

fn primality(value: &BigInt) -> Option<bool> {
    if value < &BigInt::from(2) {
        return Some(false);
    }
    value.to_u64().map(is_prime_u64)
}

/// Evaluate a scalar clause against an exact rational binding.
pub fn evaluate_scalar_clause(
    clause: &str,
    binding: &BTreeMap<String, BigRational>,
) -> ClauseEvaluation {
    let clause = normalize_scalar_clause(clause);
    if let Some((kind, inner)) = parse_predicate_call(&clause) {
        let Ok(expr) = inner.parse::<Expr>() else {
            return ClauseEvaluation::unknown();
        };
        let Some(value) = eval_at(&expr, binding) else {
            return ClauseEvaluation::undefined(None, None);
        };
        if !value.is_integer() {
            return ClauseEvaluation::unknown();
        }
        let integer = value.to_integer();
        let even = (&integer % BigInt::from(2)).is_zero();
        let outcome = match kind {
            IntegerPredicate::Prime => primality(&integer),
            IntegerPredicate::Even => Some(even),
            IntegerPredicate::Odd => Some(!even),
        };
        return match outcome {
            Some(holds) => {
                ClauseEvaluation::decided(holds, integer.to_string(), kind.as_str().to_owned())
            }
            None => ClauseEvaluation::unknown(),
        };
    }

    if let Some((lhs, op, rhs)) = split_relation(&clause) {
        let (Ok(lhs_expr), Ok(rhs_expr)) = (lhs.parse::<Expr>(), rhs.parse::<Expr>()) else {
            return ClauseEvaluation::unknown();
        };
        let lhs_value = eval_at(&lhs_expr, binding);
        let rhs_value = eval_at(&rhs_expr, binding);
        return match (lhs_value, rhs_value) {
            (Some(left), Some(right)) => ClauseEvaluation::decided(
                op.evaluate(&left, &right),
                left.to_string(),
                right.to_string(),
            ),
            _ => ClauseEvaluation::undefined(None, None),
        };
    }

    ClauseEvaluation::unknown()
}

// ---------------------------------------------------------------------------
// Graph domain
// ---------------------------------------------------------------------------

use std::collections::VecDeque;

/// Exact invariants of a small finite graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphInvariants {
    /// Number of vertices.
    pub order: usize,
    /// Number of edges.
    pub size: usize,
    /// Minimum degree.
    pub min_degree: usize,
    /// Maximum degree.
    pub max_degree: usize,
    /// Whether the graph is (weakly) connected.
    pub connected: bool,
    /// Number of weakly connected components.
    pub components: usize,
    /// Odd-cycle free.
    pub bipartite: bool,
    /// Acyclic.
    pub forest: bool,
    /// Connected and acyclic.
    pub tree: bool,
    /// Connected with an Eulerian tour.
    pub eulerian: bool,
    /// All degrees equal.
    pub regular: bool,
    /// Every possible edge present.
    pub complete: bool,
    /// Number of triangles.
    pub triangle_count: usize,
    /// No triangles.
    pub triangle_free: bool,
    /// Hamiltonian cycle (`None` above the exact budget).
    pub hamiltonian: Option<bool>,
    /// Chromatic number (`None` above the exact budget).
    pub chromatic_number: Option<usize>,
    /// Clique number (`None` above the exact budget).
    pub clique_number: Option<usize>,
    /// Diameter of a connected undirected graph.
    pub diameter: Option<usize>,
}

impl GraphInvariants {
    /// Value of a named boolean property (with `not_` negation support).
    pub fn named_bool(&self, name: &str) -> Option<bool> {
        let mut negated = false;
        let mut key = name.trim().to_lowercase().replace([' ', '-'], "_");
        if let Some(rest) = key.strip_prefix("not_").map(str::to_owned) {
            negated = true;
            key = rest;
        }
        if key == "disconnected" {
            negated = !negated;
            key = "connected".to_owned();
        }
        let value = match key.as_str() {
            "connected" | "is_connected" | "connectivity" => Some(self.connected),
            "bipartite" | "is_bipartite" | "two_colorable" | "2_colorable" => Some(self.bipartite),
            "tree" | "is_tree" => Some(self.tree),
            "forest" | "acyclic" | "is_forest" => Some(self.forest),
            "eulerian" | "is_eulerian" => Some(self.eulerian),
            "regular" | "is_regular" => Some(self.regular),
            "complete" | "is_complete" => Some(self.complete),
            "triangle_free" => Some(self.triangle_free),
            "hamiltonian" | "is_hamiltonian" => self.hamiltonian,
            _ => None,
        };
        value.map(|value| if negated { !value } else { value })
    }

    /// Numeric invariants usable inside relational clauses.
    pub fn numeric_binding(&self) -> BTreeMap<String, BigRational> {
        let integer = |value: usize| BigRational::from_integer(BigInt::from(value));
        let mut binding = BTreeMap::new();
        let numeric: [(&str, usize); 6] = [
            ("n", self.order),
            ("m", self.size),
            ("delta", self.min_degree),
            ("Delta", self.max_degree),
            ("components", self.components),
            ("triangles", self.triangle_count),
        ];
        for (name, value) in numeric {
            binding.insert(name.to_owned(), integer(value));
        }
        for alias in ["vertices", "order", "num_vertices"] {
            binding.insert(alias.to_owned(), integer(self.order));
        }
        for alias in ["edges", "size", "num_edges"] {
            binding.insert(alias.to_owned(), integer(self.size));
        }
        binding.insert("min_degree".to_owned(), integer(self.min_degree));
        binding.insert("max_degree".to_owned(), integer(self.max_degree));
        binding.insert("num_components".to_owned(), integer(self.components));
        for (name, value) in [
            ("chi", self.chromatic_number),
            ("chromatic_number", self.chromatic_number),
            ("omega", self.clique_number),
            ("clique_number", self.clique_number),
            ("diameter", self.diameter),
        ] {
            if let Some(value) = value {
                binding.insert(name.to_owned(), integer(value));
            }
        }
        for (name, value) in [
            ("connected", self.connected),
            ("bipartite", self.bipartite),
            ("tree", self.tree),
            ("forest", self.forest),
            ("eulerian", self.eulerian),
            ("regular", self.regular),
            ("complete", self.complete),
            ("triangle_free", self.triangle_free),
        ] {
            binding.insert(name.to_owned(), integer(usize::from(value)));
        }
        if let Some(value) = self.hamiltonian {
            binding.insert("hamiltonian".to_owned(), integer(usize::from(value)));
        }
        binding
    }
}

fn hamiltonian_cycle(graph: &Graph) -> Option<bool> {
    let order = graph.node_count();
    if order < 3 || graph.components().len() > 1 {
        return Some(false);
    }
    if graph.nodes().iter().any(|node| graph.degree(node) < 2) {
        return Some(false);
    }
    if order > 10 {
        return None;
    }
    fn search(
        graph: &Graph,
        current: &str,
        start: &str,
        order: usize,
        visited: &mut BTreeSet<String>,
    ) -> bool {
        if visited.len() == order {
            return graph.has_edge(current, start);
        }
        for next in graph.neighbors(current) {
            if visited.contains(&next) {
                continue;
            }
            visited.insert(next.clone());
            if search(graph, &next, start, order, visited) {
                return true;
            }
            visited.remove(&next);
        }
        false
    }
    let start = graph.nodes().first().cloned()?;
    let mut visited = BTreeSet::from([start.clone()]);
    Some(search(graph, &start, &start, order, &mut visited))
}

fn colorable(
    nodes: &[String],
    adjacency: &BTreeMap<String, BTreeSet<String>>,
    assignment: &mut BTreeMap<String, usize>,
    colors: usize,
    index: usize,
) -> bool {
    if index == nodes.len() {
        return true;
    }
    let node = &nodes[index];
    let used: BTreeSet<usize> = adjacency[node]
        .iter()
        .filter_map(|neighbor| assignment.get(neighbor).copied())
        .collect();
    for color in 0..colors {
        if used.contains(&color) {
            continue;
        }
        assignment.insert(node.clone(), color);
        if colorable(nodes, adjacency, assignment, colors, index + 1) {
            return true;
        }
        assignment.remove(node);
    }
    false
}

fn chromatic_number(graph: &Graph) -> Option<usize> {
    let order = graph.node_count();
    if order == 0 {
        return Some(0);
    }
    if graph.edge_count() == 0 {
        return Some(1);
    }
    if graph.is_bipartite() {
        return Some(2);
    }
    if order > 10 {
        return None;
    }
    let mut nodes = graph.nodes();
    nodes.sort_by_key(|node| std::cmp::Reverse(graph.degree(node)));
    let adjacency: BTreeMap<String, BTreeSet<String>> = nodes
        .iter()
        .map(|node| (node.clone(), graph.neighbors(node).into_iter().collect()))
        .collect();
    for colors in 3..=order {
        let mut assignment = BTreeMap::new();
        if colorable(&nodes, &adjacency, &mut assignment, colors, 0) {
            return Some(colors);
        }
    }
    Some(order)
}

fn clique_number(graph: &Graph) -> Option<usize> {
    let order = graph.node_count();
    if order == 0 {
        return Some(0);
    }
    if order > 16 {
        return None;
    }
    let nodes = graph.nodes();
    let adjacency: Vec<Vec<bool>> = nodes
        .iter()
        .map(|u| {
            nodes
                .iter()
                .map(|v| graph.has_edge(u, v) || (!graph.is_directed() && graph.has_edge(v, u)))
                .collect()
        })
        .collect();
    let mut best = 1usize;
    for mask in 1u32..(1u32 << order) {
        let size = mask.count_ones() as usize;
        if size <= best {
            continue;
        }
        let members: Vec<usize> = (0..order)
            .filter(|index| mask & (1 << index) != 0)
            .collect();
        let is_clique = members
            .iter()
            .enumerate()
            .all(|(position, &u)| members[position + 1..].iter().all(|&v| adjacency[u][v]));
        if is_clique {
            best = size;
        }
    }
    Some(best)
}

fn graph_diameter(graph: &Graph) -> Option<usize> {
    if graph.is_directed() || graph.node_count() == 0 || graph.components().len() > 1 {
        return None;
    }
    let mut diameter = 0usize;
    for start in graph.nodes() {
        let mut distances: BTreeMap<String, usize> = BTreeMap::from([(start.clone(), 0)]);
        let mut queue = VecDeque::from([start.clone()]);
        while let Some(node) = queue.pop_front() {
            let distance = distances[&node];
            for neighbor in graph.neighbors(&node) {
                if !distances.contains_key(&neighbor) {
                    distances.insert(neighbor.clone(), distance + 1);
                    queue.push_back(neighbor);
                }
            }
        }
        if distances.len() != graph.node_count() {
            return None;
        }
        diameter = diameter.max(distances.values().copied().max().unwrap_or(0));
    }
    Some(diameter)
}

fn count_triangles(graph: &Graph) -> usize {
    let mut count = 0;
    for u in graph.nodes() {
        for v in graph.neighbors(&u) {
            if v <= u {
                continue;
            }
            for w in graph.neighbors(&v) {
                if w > v && graph.has_edge(&u, &w) {
                    count += 1;
                }
            }
        }
    }
    count
}

/// Compute every exact invariant used by the graph clause evaluator.
pub fn graph_invariants(graph: &Graph) -> GraphInvariants {
    let order = graph.node_count();
    let size = graph.edge_count();
    let degrees = graph.degree_sequence();
    let min_degree = degrees.first().copied().unwrap_or(0);
    let max_degree = degrees.last().copied().unwrap_or(0);
    let components = graph.components().len();
    let connected = order == 0 || components <= 1;
    let bipartite = graph.is_bipartite();
    let forest = crate::recursion::find_cycle(graph).is_none();
    let tree = connected && forest && order > 0;
    let eulerian = order > 0
        && connected
        && if graph.is_directed() {
            graph
                .nodes()
                .iter()
                .all(|node| graph.in_degree(node) == graph.out_degree(node))
        } else {
            graph.nodes().iter().all(|node| graph.degree(node) % 2 == 0)
        };
    let regular = degrees.windows(2).all(|pair| pair[0] == pair[1]);
    let complete = order > 0 && size == order.saturating_mul(order.saturating_sub(1)) / 2;
    let triangle_count = count_triangles(graph);
    GraphInvariants {
        order,
        size,
        min_degree,
        max_degree,
        connected,
        components,
        bipartite,
        forest,
        tree,
        eulerian,
        regular,
        complete,
        triangle_count,
        triangle_free: triangle_count == 0,
        hamiltonian: hamiltonian_cycle(graph),
        chromatic_number: chromatic_number(graph),
        clique_number: clique_number(graph),
        diameter: graph_diameter(graph),
    }
}

/// Evaluate a graph property predicate or invariant relation.
pub fn evaluate_graph_clause(clause: &str, invariants: &GraphInvariants) -> ClauseEvaluation {
    let trimmed = clause.trim();
    if let Some(value) = invariants.named_bool(trimmed) {
        return ClauseEvaluation::decided(value, value.to_string(), "True".to_owned());
    }
    if let Some((lhs, op, rhs)) = split_relation(trimmed) {
        let binding = invariants.numeric_binding();
        let (Ok(lhs_expr), Ok(rhs_expr)) = (lhs.parse::<Expr>(), rhs.parse::<Expr>()) else {
            return ClauseEvaluation::unknown();
        };
        return match (eval_at(&lhs_expr, &binding), eval_at(&rhs_expr, &binding)) {
            (Some(left), Some(right)) => ClauseEvaluation::decided(
                op.evaluate(&left, &right),
                left.to_string(),
                right.to_string(),
            ),
            _ => ClauseEvaluation::unknown(),
        };
    }
    ClauseEvaluation::unknown()
}

fn complete_graph(order: usize) -> Graph {
    let mut graph = Graph::new(false);
    for i in 0..order {
        for j in i + 1..order {
            graph.add_unweighted_edge(i.to_string(), j.to_string());
        }
    }
    graph
}

fn cycle_graph(order: usize) -> Graph {
    let mut graph = Graph::new(false);
    if order == 0 {
        return graph;
    }
    for index in 0..order {
        graph.add_unweighted_edge(index.to_string(), ((index + 1) % order).to_string());
    }
    graph
}

fn path_graph(order: usize) -> Graph {
    let mut graph = Graph::new(false);
    for index in 0..order.saturating_sub(1) {
        graph.add_unweighted_edge(index.to_string(), (index + 1).to_string());
    }
    graph
}

fn star_graph(leaves: usize) -> Graph {
    let mut graph = Graph::new(false);
    for leaf in 0..leaves {
        graph.add_unweighted_edge("center", format!("leaf{leaf}"));
    }
    graph
}

fn complete_bipartite(left: usize, right: usize) -> Graph {
    let mut graph = Graph::new(false);
    for i in 0..left {
        for j in 0..right {
            graph.add_unweighted_edge(format!("l{i}"), format!("r{j}"));
        }
    }
    graph
}

fn petersen_graph() -> Graph {
    let mut graph = Graph::new(false);
    for index in 0..5 {
        graph.add_unweighted_edge(format!("o{index}"), format!("o{}", (index + 1) % 5));
        graph.add_unweighted_edge(format!("i{index}"), format!("i{}", (index + 2) % 5));
        graph.add_unweighted_edge(format!("o{index}"), format!("i{index}"));
    }
    graph
}

/// Curated boundary, degenerate, and classic graphs.
pub fn boundary_graphs() -> Vec<(String, Graph)> {
    let mut graphs: Vec<(String, Graph)> = vec![
        ("empty_K0".to_owned(), Graph::new(false)),
        ("trivial_K1".to_owned(), complete_graph(1)),
        ("K2".to_owned(), complete_graph(2)),
        ("disconnected_2K2".to_owned(), {
            let mut graph = Graph::new(false);
            graph.add_unweighted_edge("a", "b");
            graph.add_unweighted_edge("c", "d");
            graph
        }),
        ("edgeless_E3".to_owned(), {
            let mut graph = Graph::new(false);
            for index in 0..3 {
                graph.add_node(index.to_string());
            }
            graph
        }),
        ("edgeless_E4".to_owned(), {
            let mut graph = Graph::new(false);
            for index in 0..4 {
                graph.add_node(index.to_string());
            }
            graph
        }),
        ("disjoint_K3_K3".to_owned(), {
            let mut graph = Graph::new(false);
            for start in [0, 3] {
                for offset in 0..3 {
                    graph.add_unweighted_edge(
                        (start + offset).to_string(),
                        (start + (offset + 1) % 3).to_string(),
                    );
                }
            }
            graph
        }),
        ("path_P3".to_owned(), path_graph(3)),
        ("path_P4".to_owned(), path_graph(4)),
        ("star_S3".to_owned(), star_graph(3)),
        ("star_S4".to_owned(), star_graph(4)),
        ("K2_3".to_owned(), complete_bipartite(2, 3)),
        ("K3_3".to_owned(), complete_bipartite(3, 3)),
        ("paw".to_owned(), {
            let mut graph = Graph::new(false);
            graph.add_unweighted_edge("a", "b");
            graph.add_unweighted_edge("b", "c");
            graph.add_unweighted_edge("a", "c");
            graph.add_unweighted_edge("a", "d");
            graph
        }),
        ("bowtie".to_owned(), {
            let mut graph = Graph::new(false);
            for (u, v) in [
                ("a", "b"),
                ("b", "c"),
                ("a", "c"),
                ("c", "d"),
                ("d", "e"),
                ("c", "e"),
            ] {
                graph.add_unweighted_edge(u, v);
            }
            graph
        }),
        ("petersen".to_owned(), petersen_graph()),
    ];
    for order in 3..=6 {
        graphs.push((format!("cycle_C{order}"), cycle_graph(order)));
        graphs.push((format!("complete_K{order}"), complete_graph(order)));
    }
    graphs
}

/// All labeled simple graphs on `order` vertices (exhaustive family).
pub fn all_graphs(order: usize) -> Vec<Graph> {
    if order > 6 {
        return Vec::new();
    }
    let nodes: Vec<String> = (0..order).map(|index| index.to_string()).collect();
    let pairs: Vec<(usize, usize)> = (0..order)
        .flat_map(|i| ((i + 1)..order).map(move |j| (i, j)))
        .collect();
    let mut graphs = Vec::with_capacity(1usize << pairs.len());
    for mask in 0u32..(1u32 << pairs.len()) {
        let mut graph = Graph::new(false);
        for node in &nodes {
            graph.add_node(node.clone());
        }
        for (index, (i, j)) in pairs.iter().enumerate() {
            if mask & (1 << index) != 0 {
                graph.add_unweighted_edge(nodes[*i].clone(), nodes[*j].clone());
            }
        }
        graphs.push(graph);
    }
    graphs
}

// ---------------------------------------------------------------------------
// Matrix domain
// ---------------------------------------------------------------------------

/// Value produced by the matrix expression evaluator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatrixValue {
    /// A rational scalar (determinants, traces, ranks, integer literals).
    Scalar(BigRational),
    /// An exact matrix.
    Matrix(Matrix),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MatrixToken {
    Ident(String),
    Number(BigRational),
    Plus,
    Minus,
    Star,
    Caret,
    LParen,
    RParen,
}

fn tokenize_matrix_expression(text: &str) -> Option<Vec<MatrixToken>> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if tokens.len() > MAX_MATRIX_EXPRESSION_TOKENS {
            return None;
        }
        let ch = chars[index];
        if ch.is_whitespace() {
            index += 1;
        } else if ch.is_ascii_digit() {
            let start = index;
            while index < chars.len() && chars[index].is_ascii_digit() {
                index += 1;
            }
            let digits: String = chars[start..index].iter().collect();
            tokens.push(MatrixToken::Number(BigRational::from_integer(
                digits.parse::<BigInt>().ok()?,
            )));
        } else if ch.is_alphabetic() || ch == '_' {
            let start = index;
            while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_') {
                index += 1;
            }
            tokens.push(MatrixToken::Ident(chars[start..index].iter().collect()));
        } else {
            tokens.push(match ch {
                '+' => MatrixToken::Plus,
                '-' => MatrixToken::Minus,
                '*' => MatrixToken::Star,
                '^' => MatrixToken::Caret,
                '(' => MatrixToken::LParen,
                ')' => MatrixToken::RParen,
                _ => return None,
            });
            index += 1;
        }
    }
    Some(tokens)
}

fn matrix_string(matrix: &Matrix) -> String {
    let rows: Vec<String> = matrix
        .iter()
        .map(|row| {
            format!(
                "[{}]",
                row.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .collect();
    format!("[{}]", rows.join(", "))
}

fn add_scalar_to_matrix(matrix: &Matrix, scalar: &BigRational) -> Matrix {
    let mut result = matrix.clone();
    for (index, row) in result.iter_mut().enumerate() {
        if let Some(value) = row.get_mut(index) {
            *value += scalar;
        }
    }
    result
}

fn scale_matrix(matrix: &Matrix, scalar: &BigRational) -> Matrix {
    linalg::scale(matrix, scalar)
}

fn add_values(left: &MatrixValue, right: &MatrixValue) -> Option<MatrixValue> {
    match (left, right) {
        (MatrixValue::Scalar(a), MatrixValue::Scalar(b)) => Some(MatrixValue::Scalar(a + b)),
        (MatrixValue::Matrix(a), MatrixValue::Matrix(b)) => {
            if linalg::rows(a) != linalg::rows(b) || linalg::cols(a) != linalg::cols(b) {
                return None;
            }
            Some(MatrixValue::Matrix(linalg::add(a, b)))
        }
        (MatrixValue::Matrix(a), MatrixValue::Scalar(b)) => {
            Some(MatrixValue::Matrix(add_scalar_to_matrix(a, b)))
        }
        (MatrixValue::Scalar(a), MatrixValue::Matrix(b)) => {
            Some(MatrixValue::Matrix(add_scalar_to_matrix(b, a)))
        }
    }
}

fn sub_values(left: &MatrixValue, right: &MatrixValue) -> Option<MatrixValue> {
    let negated = match right {
        MatrixValue::Scalar(value) => MatrixValue::Scalar(-value),
        MatrixValue::Matrix(matrix) => {
            MatrixValue::Matrix(linalg::scale(matrix, &-BigRational::one()))
        }
    };
    add_values(left, &negated)
}

fn mul_values(left: &MatrixValue, right: &MatrixValue) -> Option<MatrixValue> {
    match (left, right) {
        (MatrixValue::Scalar(a), MatrixValue::Scalar(b)) => Some(MatrixValue::Scalar(a * b)),
        (MatrixValue::Matrix(matrix), MatrixValue::Scalar(scalar)) => {
            Some(MatrixValue::Matrix(scale_matrix(matrix, scalar)))
        }
        (MatrixValue::Scalar(scalar), MatrixValue::Matrix(matrix)) => {
            Some(MatrixValue::Matrix(scale_matrix(matrix, scalar)))
        }
        (MatrixValue::Matrix(a), MatrixValue::Matrix(b)) => {
            if linalg::cols(a) != linalg::rows(b) {
                return None;
            }
            Some(MatrixValue::Matrix(linalg::mul(a, b)))
        }
    }
}

fn transpose_value(value: &MatrixValue) -> Option<MatrixValue> {
    match value {
        MatrixValue::Matrix(matrix) => Some(MatrixValue::Matrix(linalg::transpose(matrix))),
        MatrixValue::Scalar(_) => Some(value.clone()),
    }
}

fn invert(matrix: &Matrix) -> Option<Matrix> {
    let order = linalg::rows(matrix);
    if order == 0 || order != linalg::cols(matrix) {
        return None;
    }
    let augmented: Matrix = matrix
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let mut row = row.clone();
            row.extend((0..order).map(|column| {
                if index == column {
                    BigRational::one()
                } else {
                    BigRational::zero()
                }
            }));
            row
        })
        .collect();
    let (reduced, pivots) = linalg::rref(&augmented);
    if pivots.len() != order {
        return None;
    }
    Some(reduced.iter().map(|row| row[order..].to_vec()).collect())
}

fn power_value(base: &MatrixValue, exponent: i64) -> Option<MatrixValue> {
    if exponent.unsigned_abs() > 10 {
        return None;
    }
    match base {
        MatrixValue::Scalar(value) => {
            if value.is_zero() && exponent < 0 {
                return None;
            }
            Some(MatrixValue::Scalar(value.pow(exponent as i32)))
        }
        MatrixValue::Matrix(matrix) => {
            if exponent >= 0 {
                linalg::pow(matrix, u32::try_from(exponent).ok()?).map(MatrixValue::Matrix)
            } else {
                let inverse = invert(matrix)?;
                linalg::pow(&inverse, u32::try_from(-exponent).ok()?).map(MatrixValue::Matrix)
            }
        }
    }
}

fn apply_matrix_function(name: &str, argument: &MatrixValue) -> Option<MatrixValue> {
    match name {
        "det" => match argument {
            MatrixValue::Matrix(matrix) => linalg::determinant(matrix).map(MatrixValue::Scalar),
            MatrixValue::Scalar(value) => Some(MatrixValue::Scalar(value.clone())),
        },
        "tr" | "trace" => match argument {
            MatrixValue::Matrix(matrix) => Some(MatrixValue::Scalar(linalg::trace(matrix))),
            MatrixValue::Scalar(value) => Some(MatrixValue::Scalar(value.clone())),
        },
        "rank" => match argument {
            MatrixValue::Matrix(matrix) => Some(MatrixValue::Scalar(BigRational::from_integer(
                BigInt::from(linalg::rank(matrix)),
            ))),
            MatrixValue::Scalar(value) => Some(MatrixValue::Scalar(if value.is_zero() {
                BigRational::zero()
            } else {
                BigRational::one()
            })),
        },
        "inv" => match argument {
            MatrixValue::Matrix(matrix) => invert(matrix).map(MatrixValue::Matrix),
            MatrixValue::Scalar(value) => {
                if value.is_zero() {
                    None
                } else {
                    Some(MatrixValue::Scalar(value.recip()))
                }
            }
        },
        "transpose" | "T" => transpose_value(argument),
        _ => None,
    }
}

/// Maximum number of tokens accepted by the matrix-expression parser.
const MAX_MATRIX_EXPRESSION_TOKENS: usize = 512;
/// Maximum recursive-descent nesting accepted by the matrix-expression parser.
const MAX_MATRIX_EXPRESSION_DEPTH: usize = 64;

struct MatrixExpressionParser<'a> {
    tokens: &'a [MatrixToken],
    position: usize,
    environment: &'a BTreeMap<String, Matrix>,
    dimension: usize,
    depth: usize,
}

impl<'a> MatrixExpressionParser<'a> {
    fn new(
        tokens: &'a [MatrixToken],
        environment: &'a BTreeMap<String, Matrix>,
        dimension: usize,
    ) -> Self {
        Self {
            tokens,
            position: 0,
            environment,
            dimension,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<&MatrixToken> {
        self.tokens.get(self.position)
    }

    fn next_token(&mut self) -> Option<MatrixToken> {
        let token = self.tokens.get(self.position).cloned();
        if token.is_some() {
            self.position += 1;
        }
        token
    }

    fn parse(mut self) -> Option<MatrixValue> {
        let value = self.parse_additive()?;
        if self.position == self.tokens.len() {
            Some(value)
        } else {
            None
        }
    }

    fn parse_additive(&mut self) -> Option<MatrixValue> {
        let mut value = self.parse_multiplicative()?;
        loop {
            match self.peek() {
                Some(MatrixToken::Plus) => {
                    self.position += 1;
                    let rhs = self.parse_multiplicative()?;
                    value = add_values(&value, &rhs)?;
                }
                Some(MatrixToken::Minus) => {
                    self.position += 1;
                    let rhs = self.parse_multiplicative()?;
                    value = sub_values(&value, &rhs)?;
                }
                _ => break,
            }
        }
        Some(value)
    }

    fn parse_multiplicative(&mut self) -> Option<MatrixValue> {
        let mut value = self.parse_unary()?;
        while self.peek() == Some(&MatrixToken::Star) {
            self.position += 1;
            let rhs = self.parse_unary()?;
            value = mul_values(&value, &rhs)?;
        }
        Some(value)
    }

    fn parse_unary(&mut self) -> Option<MatrixValue> {
        if self.depth >= MAX_MATRIX_EXPRESSION_DEPTH {
            return None;
        }
        self.depth += 1;
        let value = self.parse_unary_inner();
        self.depth -= 1;
        value
    }

    fn parse_unary_inner(&mut self) -> Option<MatrixValue> {
        match self.peek() {
            Some(MatrixToken::Minus) => {
                self.position += 1;
                let value = self.parse_unary()?;
                sub_values(&MatrixValue::Scalar(BigRational::zero()), &value)
            }
            Some(MatrixToken::Plus) => {
                self.position += 1;
                self.parse_unary()
            }
            _ => self.parse_power(),
        }
    }

    fn parse_power(&mut self) -> Option<MatrixValue> {
        let base = self.parse_atom()?;
        if self.peek() == Some(&MatrixToken::Caret) {
            self.position += 1;
            let exponent = match self.next_token()? {
                MatrixToken::Number(value) if value.is_integer() => {
                    num_traits::ToPrimitive::to_i64(&value.to_integer())?
                }
                _ => return None,
            };
            return power_value(&base, exponent);
        }
        Some(base)
    }

    fn parse_atom(&mut self) -> Option<MatrixValue> {
        match self.next_token()? {
            MatrixToken::Number(value) => Some(MatrixValue::Scalar(value)),
            MatrixToken::LParen => {
                let value = self.parse_additive()?;
                if self.next_token()? != MatrixToken::RParen {
                    return None;
                }
                self.maybe_transpose(value)
            }
            MatrixToken::Ident(name) => {
                if self.peek() == Some(&MatrixToken::LParen) {
                    self.position += 1;
                    let argument = self.parse_additive()?;
                    if self.next_token()? != MatrixToken::RParen {
                        return None;
                    }
                    apply_matrix_function(&name, &argument)
                } else if let Some(matrix) = self.environment.get(&name) {
                    self.maybe_transpose(MatrixValue::Matrix(matrix.clone()))
                } else if name == "I" {
                    Some(MatrixValue::Matrix(linalg::identity(self.dimension)))
                } else if name == "O" {
                    Some(MatrixValue::Matrix(linalg::zeros(
                        self.dimension,
                        self.dimension,
                    )))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn maybe_transpose(&mut self, value: MatrixValue) -> Option<MatrixValue> {
        if self.peek() == Some(&MatrixToken::Ident("T".to_owned())) {
            self.position += 1;
            transpose_value(&value)
        } else {
            Some(value)
        }
    }
}

/// Evaluate a matrix expression such as `A*B + 2*I` or `det(A)^2`.
pub fn evaluate_matrix_expression(
    text: &str,
    environment: &BTreeMap<String, Matrix>,
    dimension: usize,
) -> Option<MatrixValue> {
    let tokens = tokenize_matrix_expression(text)?;
    if tokens.len() > MAX_MATRIX_EXPRESSION_TOKENS {
        return None;
    }
    MatrixExpressionParser::new(&tokens, environment, dimension).parse()
}

/// Evaluate a matrix property predicate or matrix/scalar relation.
pub fn evaluate_matrix_clause(
    clause: &str,
    matrices: &BTreeMap<String, Matrix>,
) -> ClauseEvaluation {
    let trimmed = clause.trim();
    let low = trimmed.to_lowercase();
    let Some(primary) = matrices.values().next() else {
        return ClauseEvaluation::unknown();
    };
    let dimension = linalg::rows(primary);
    match low.as_str() {
        "invertible" | "nonsingular" => {
            return match linalg::determinant(primary) {
                Some(value) => ClauseEvaluation::decided(
                    !value.is_zero(),
                    value.to_string(),
                    "!= 0".to_owned(),
                ),
                None => ClauseEvaluation::unknown(),
            };
        }
        "singular" => {
            return match linalg::determinant(primary) {
                Some(value) => {
                    ClauseEvaluation::decided(value.is_zero(), value.to_string(), "0".to_owned())
                }
                None => ClauseEvaluation::unknown(),
            };
        }
        "symmetric" => {
            return ClauseEvaluation::decided(
                primary == &linalg::transpose(primary),
                "A".to_owned(),
                "A^T".to_owned(),
            );
        }
        "nilpotent" => {
            let Some(powered) = linalg::pow(primary, u32::try_from(dimension).unwrap_or(u32::MAX))
            else {
                return ClauseEvaluation::unknown();
            };
            return ClauseEvaluation::decided(
                linalg::is_zero(&powered),
                matrix_string(&powered),
                "0".to_owned(),
            );
        }
        "commuting" | "ab=ba" | "ab==ba" => {
            let mut values = matrices.values();
            if let (Some(a), Some(b)) = (values.next(), values.next()) {
                let ab = linalg::mul(a, b);
                let ba = linalg::mul(b, a);
                return ClauseEvaluation::decided(ab == ba, matrix_string(&ab), matrix_string(&ba));
            }
            return ClauseEvaluation::unknown();
        }
        _ => {}
    }

    let Some((lhs, op, rhs)) = split_relation(trimmed) else {
        return ClauseEvaluation::unknown();
    };
    let left = evaluate_matrix_expression(&lhs, matrices, dimension);
    let right = evaluate_matrix_expression(&rhs, matrices, dimension);
    let (Some(left), Some(right)) = (left, right) else {
        return ClauseEvaluation::unknown();
    };
    match (&left, &right) {
        (MatrixValue::Matrix(a), MatrixValue::Matrix(b)) => {
            let equal = a == b;
            match op {
                RelationOp::Eq => {
                    ClauseEvaluation::decided(equal, matrix_string(a), matrix_string(b))
                }
                RelationOp::Ne => {
                    ClauseEvaluation::decided(!equal, matrix_string(a), matrix_string(b))
                }
                _ => ClauseEvaluation::unknown(),
            }
        }
        (MatrixValue::Scalar(a), MatrixValue::Scalar(b)) => {
            ClauseEvaluation::decided(op.evaluate(a, b), a.to_string(), b.to_string())
        }
        (MatrixValue::Matrix(matrix), MatrixValue::Scalar(scalar))
        | (MatrixValue::Scalar(scalar), MatrixValue::Matrix(matrix)) => {
            let equal = scalar.is_zero() && linalg::is_zero(matrix);
            match op {
                RelationOp::Eq => {
                    ClauseEvaluation::decided(equal, matrix_string(matrix), scalar.to_string())
                }
                RelationOp::Ne => {
                    ClauseEvaluation::decided(!equal, matrix_string(matrix), scalar.to_string())
                }
                _ => ClauseEvaluation::unknown(),
            }
        }
    }
}

fn small_matrix(rows: &[&[i64]]) -> Matrix {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|&value| BigRational::from_integer(BigInt::from(value)))
                .collect()
        })
        .collect()
}

/// Boundary and degenerate `2x2` matrices used by the matrix search.
pub fn boundary_matrices_2x2() -> Vec<(String, Matrix)> {
    vec![
        ("zero_2x2".to_owned(), small_matrix(&[&[0, 0], &[0, 0]])),
        ("identity_2x2".to_owned(), small_matrix(&[&[1, 0], &[0, 1]])),
        (
            "rank1_singular".to_owned(),
            small_matrix(&[&[1, 0], &[0, 0]]),
        ),
        (
            "nilpotent_E12".to_owned(),
            small_matrix(&[&[0, 1], &[0, 0]]),
        ),
        (
            "nilpotent_E21".to_owned(),
            small_matrix(&[&[0, 0], &[1, 0]]),
        ),
        ("upper_shear".to_owned(), small_matrix(&[&[1, 1], &[0, 1]])),
        ("lower_shear".to_owned(), small_matrix(&[&[1, 0], &[1, 1]])),
        ("diag_1_neg1".to_owned(), small_matrix(&[&[1, 0], &[0, -1]])),
        ("rotation_90".to_owned(), small_matrix(&[&[0, -1], &[1, 0]])),
        ("all_ones_2x2".to_owned(), small_matrix(&[&[1, 1], &[1, 1]])),
        (
            "invertible_2x2".to_owned(),
            small_matrix(&[&[1, 2], &[3, 4]]),
        ),
    ]
}

/// Boundary and degenerate `3x3` matrices used by the matrix search.
pub fn boundary_matrices_3x3() -> Vec<(String, Matrix)> {
    let zeros = small_matrix(&[&[0, 0, 0], &[0, 0, 0], &[0, 0, 0]]);
    let identity = small_matrix(&[&[1, 0, 0], &[0, 1, 0], &[0, 0, 1]]);
    vec![
        ("zero_3x3".to_owned(), zeros),
        ("identity_3x3".to_owned(), identity),
        (
            "rank1_3x3".to_owned(),
            small_matrix(&[&[1, 1, 1], &[2, 2, 2], &[3, 3, 3]]),
        ),
        (
            "all_ones_3x3".to_owned(),
            small_matrix(&[&[1, 1, 1], &[1, 1, 1], &[1, 1, 1]]),
        ),
        (
            "nilpotent_J3".to_owned(),
            small_matrix(&[&[0, 1, 0], &[0, 0, 1], &[0, 0, 0]]),
        ),
        (
            "nilpotent_J3_transpose".to_owned(),
            small_matrix(&[&[0, 0, 0], &[1, 0, 0], &[0, 1, 0]]),
        ),
        (
            "projection_diag_110".to_owned(),
            small_matrix(&[&[1, 0, 0], &[0, 1, 0], &[0, 0, 0]]),
        ),
        (
            "singular_diag_100".to_owned(),
            small_matrix(&[&[1, 0, 0], &[0, 0, 0], &[0, 0, 0]]),
        ),
        (
            "permutation_cycle3".to_owned(),
            small_matrix(&[&[0, 1, 0], &[0, 0, 1], &[1, 0, 0]]),
        ),
        (
            "shear_3x3".to_owned(),
            small_matrix(&[&[1, 1, 0], &[0, 1, 1], &[0, 0, 1]]),
        ),
        (
            "hyperbolic_diag_1_neg1_0".to_owned(),
            small_matrix(&[&[1, 0, 0], &[0, -1, 0], &[0, 0, 0]]),
        ),
    ]
}

// ---------------------------------------------------------------------------
// Witnesses and instance evaluation
// ---------------------------------------------------------------------------

/// Concrete assignment backing a counterexample.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WitnessPayload {
    /// Exact rational binding of scalar variables.
    Scalar(BTreeMap<String, BigRational>),
    /// A finite graph.
    Graph(Graph),
    /// Exact matrices bound to matrix variables.
    Matrices(BTreeMap<String, Matrix>),
}

impl WitnessPayload {
    /// Human-readable rendering of the assignment.
    pub fn describe(&self) -> BTreeMap<String, String> {
        match self {
            Self::Scalar(binding) => binding
                .iter()
                .map(|(name, value)| (name.clone(), value.to_string()))
                .collect(),
            Self::Graph(graph) => BTreeMap::from([
                ("nodes".to_owned(), graph.node_count().to_string()),
                ("edges".to_owned(), graph.edge_count().to_string()),
                (
                    "edge_list".to_owned(),
                    format!(
                        "{:?}",
                        graph
                            .edges()
                            .iter()
                            .map(|(u, v, _)| (u.clone(), v.clone()))
                            .collect::<Vec<_>>()
                    ),
                ),
            ]),
            Self::Matrices(matrices) => matrices
                .iter()
                .map(|(name, matrix)| (name.clone(), matrix_string(matrix)))
                .collect(),
        }
    }

    /// Ordering key used to pick and shrink the smallest witness.
    pub fn minimality_key(&self) -> MinimalityKey {
        match self {
            Self::Scalar(binding) => {
                let non_integers = binding.values().filter(|value| !value.is_integer()).count();
                let sum_abs: BigRational = binding.values().map(|value| value.abs()).sum();
                let max_abs = binding
                    .values()
                    .map(|value| value.abs())
                    .max()
                    .unwrap_or_else(BigRational::zero);
                MinimalityKey {
                    primary: BigRational::from_integer(BigInt::from(non_integers)),
                    secondary: sum_abs,
                    tertiary: max_abs,
                }
            }
            Self::Graph(graph) => MinimalityKey {
                primary: BigRational::from_integer(BigInt::from(graph.node_count())),
                secondary: BigRational::from_integer(BigInt::from(graph.edge_count())),
                tertiary: graph
                    .edges()
                    .into_iter()
                    .map(|(_, _, weight)| weight.abs())
                    .sum(),
            },
            Self::Matrices(matrices) => {
                let dimension = matrices.values().next().map_or(0, linalg::rows);
                let norm: BigRational = matrices
                    .values()
                    .flat_map(|matrix| matrix.iter())
                    .flatten()
                    .map(|value| value.abs())
                    .sum();
                MinimalityKey {
                    primary: BigRational::from_integer(BigInt::from(dimension)),
                    secondary: norm,
                    tertiary: BigRational::zero(),
                }
            }
        }
    }
}

/// Lexicographic minimality ordering: fewer non-integers, smaller magnitude.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MinimalityKey {
    /// Primary criterion (non-integer count, graph order, matrix dimension).
    pub primary: BigRational,
    /// Secondary criterion (sum of magnitudes, edge count, entry norm).
    pub secondary: BigRational,
    /// Tertiary criterion (maximum magnitude).
    pub tertiary: BigRational,
}

/// Minimized concrete witness refuting a conjecture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CounterexampleWitness {
    /// Concrete assignment.
    pub assignment: WitnessPayload,
    /// Rendered left value.
    pub lhs_value: Option<String>,
    /// Rendered right value.
    pub rhs_value: Option<String>,
    /// Human-readable violation.
    pub violation_detail: String,
    /// Minimality ordering key.
    pub minimality_key: MinimalityKey,
    /// Strategy that produced the witness.
    pub strategy: String,
}

impl CounterexampleWitness {
    fn new(
        assignment: WitnessPayload,
        lhs_value: Option<String>,
        rhs_value: Option<String>,
        clause: &str,
        strategy: &str,
    ) -> Self {
        let description = assignment.describe();
        let lhs = lhs_value.clone().unwrap_or_else(|| "?".to_owned());
        let rhs = rhs_value.clone().unwrap_or_else(|| "?".to_owned());
        Self {
            minimality_key: assignment.minimality_key(),
            assignment,
            lhs_value,
            rhs_value,
            violation_detail: format!(
                "Assignment {description:?} violates {clause}: {lhs} vs {rhs}"
            ),
            strategy: strategy.to_owned(),
        }
    }

    /// Cleaned assignment map (payload-dependent).
    pub fn assignment_map(&self) -> BTreeMap<String, String> {
        self.assignment.describe()
    }
}

/// Verdict of a single candidate instance against the conjecture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstanceVerdict {
    /// The premises do not hold (or are undefined) for this instance.
    NotApplicable,
    /// Premises hold and every conclusion holds.
    Valid,
    /// Premises hold and a conclusion fails.
    Violated {
        /// Rendered left value.
        lhs: Option<String>,
        /// Rendered right value.
        rhs: Option<String>,
        /// Violated clause.
        clause: String,
    },
    /// At least one clause could not be decided.
    Undetermined,
}

fn evaluate_clause(
    domain: SearchDomain,
    clause: &str,
    payload: &WitnessPayload,
) -> ClauseEvaluation {
    match (domain, payload) {
        (SearchDomain::Graph, WitnessPayload::Graph(graph)) => {
            evaluate_graph_clause(clause, &graph_invariants(graph))
        }
        (SearchDomain::Matrix, WitnessPayload::Matrices(matrices)) => {
            evaluate_matrix_clause(clause, matrices)
        }
        (_, WitnessPayload::Scalar(binding)) => evaluate_scalar_clause(clause, binding),
        _ => ClauseEvaluation::unknown(),
    }
}

/// Evaluate one concrete instance of a conjecture.
pub fn evaluate_instance(
    parsed: &ParsedConjecture,
    domain: SearchDomain,
    payload: &WitnessPayload,
) -> InstanceVerdict {
    for clause in &parsed.premise_clauses {
        match evaluate_clause(domain, clause, payload).outcome {
            ClauseOutcome::True => {}
            ClauseOutcome::False | ClauseOutcome::Undefined { .. } => {
                return InstanceVerdict::NotApplicable;
            }
            ClauseOutcome::Unknown => return InstanceVerdict::Undetermined,
        }
    }
    let mut undetermined = false;
    for clause in &parsed.conclusion_clauses {
        let evaluation = evaluate_clause(domain, clause, payload);
        match evaluation.outcome {
            ClauseOutcome::False => {
                return InstanceVerdict::Violated {
                    lhs: evaluation.lhs_value,
                    rhs: evaluation.rhs_value,
                    clause: clause.clone(),
                };
            }
            ClauseOutcome::Undefined { .. } | ClauseOutcome::Unknown => undetermined = true,
            ClauseOutcome::True => {}
        }
    }
    if undetermined {
        InstanceVerdict::Undetermined
    } else {
        InstanceVerdict::Valid
    }
}

// ---------------------------------------------------------------------------
// Search state
// ---------------------------------------------------------------------------

struct AttackState {
    parsed: ParsedConjecture,
    domain: SearchDomain,
    variables: Vec<String>,
    tested: usize,
    valid: usize,
    undetermined: usize,
    counterexamples: Vec<CounterexampleWitness>,
    valid_samples: Vec<WitnessPayload>,
    strategies: Vec<String>,
    exhaustive_checked: bool,
    limitations: Vec<String>,
}

impl AttackState {
    fn new(parsed: ParsedConjecture, domain: SearchDomain, variables: Vec<String>) -> Self {
        Self {
            parsed,
            domain,
            variables,
            tested: 0,
            valid: 0,
            undetermined: 0,
            counterexamples: Vec::new(),
            valid_samples: Vec::new(),
            strategies: Vec::new(),
            exhaustive_checked: false,
            limitations: Vec::new(),
        }
    }

    fn probe(&mut self, payload: WitnessPayload, strategy: &str) {
        match evaluate_instance(&self.parsed, self.domain, &payload) {
            InstanceVerdict::NotApplicable => {}
            InstanceVerdict::Valid => {
                self.tested += 1;
                self.valid += 1;
                if self.valid_samples.len() < 200 {
                    self.valid_samples.push(payload);
                }
            }
            InstanceVerdict::Violated { lhs, rhs, clause } => {
                self.tested += 1;
                self.counterexamples.push(CounterexampleWitness::new(
                    payload, lhs, rhs, &clause, strategy,
                ));
            }
            InstanceVerdict::Undetermined => {
                self.undetermined += 1;
            }
        }
    }

    fn violation(
        &self,
        payload: &WitnessPayload,
    ) -> Option<(Option<String>, Option<String>, String)> {
        match evaluate_instance(&self.parsed, self.domain, payload) {
            InstanceVerdict::Violated { lhs, rhs, clause } => Some((lhs, rhs, clause)),
            _ => None,
        }
    }
}

fn scalar_boundary_values(domain: SearchDomain) -> Vec<BigRational> {
    let integers: &[i64] = match domain {
        SearchDomain::Naturals => &[0, 1, 2, 3, 4, 5, 6, 7, 9, 12, 15, 40, 41],
        SearchDomain::Integers => &[0, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6, 40, 41],
        _ => &[0, 1, -1, 2, -2, 3, -3],
    };
    let mut values: Vec<BigRational> = integers
        .iter()
        .map(|&value| BigRational::from_integer(BigInt::from(value)))
        .collect();
    if matches!(domain, SearchDomain::Reals | SearchDomain::Algebra) {
        for (numerator, denominator) in [(1i64, 2i64), (-1, 2), (1, 3)] {
            values.push(BigRational::new(
                BigInt::from(numerator),
                BigInt::from(denominator),
            ));
        }
    }
    values
}

/// Lazily enumerates the Cartesian product `values^arity` in row-major order.
///
/// Each item is produced on demand, so a caller can stop after a bounded
/// number of samples without materialising the (potentially astronomical)
/// full product.
fn cartesian_product_lazy(
    values: &[BigRational],
    arity: usize,
) -> impl Iterator<Item = Vec<BigRational>> + '_ {
    let mut indices = vec![0usize; arity];
    let mut exhausted = values.is_empty() && arity > 0;
    std::iter::from_fn(move || {
        if exhausted {
            return None;
        }
        let item: Vec<BigRational> = indices.iter().map(|&index| values[index].clone()).collect();
        // Advance the mixed-radix odometer by one.
        let mut position = arity;
        loop {
            if position == 0 {
                exhausted = true;
                break;
            }
            position -= 1;
            indices[position] += 1;
            if indices[position] < values.len() {
                break;
            }
            indices[position] = 0;
        }
        Some(item)
    })
}

/// Maximum number of boundary combinations probed by the scalar search.
const MAX_BOUNDARY_COMBINATIONS: usize = 400;
/// Maximum arity for which boundary combinations are enumerated at all.
const MAX_SCALAR_SEARCH_VARIABLES: usize = 6;

fn scalar_search(state: &mut AttackState, bounds: &SearchBounds) {
    if state.variables.is_empty() {
        state.probe(WitnessPayload::Scalar(BTreeMap::new()), "constant_instance");
        return;
    }

    state.strategies.push("boundary_degenerate".to_owned());
    let boundary = scalar_boundary_values(state.domain);
    if state.variables.len() == 1 {
        let variable = state.variables[0].clone();
        for value in &boundary {
            state.probe(
                WitnessPayload::Scalar(BTreeMap::from([(variable.clone(), value.clone())])),
                "boundary_degenerate",
            );
        }
    } else if state.variables.len() > MAX_SCALAR_SEARCH_VARIABLES {
        state.limitations.push(format!(
            "Boundary combination search skipped: {} variables exceed the cap of {MAX_SCALAR_SEARCH_VARIABLES}.",
            state.variables.len()
        ));
    } else {
        let small: Vec<BigRational> = boundary.iter().take(7).cloned().collect();
        for combination in
            cartesian_product_lazy(&small, state.variables.len()).take(MAX_BOUNDARY_COMBINATIONS)
        {
            let binding = state.variables.iter().cloned().zip(combination).collect();
            state.probe(WitnessPayload::Scalar(binding), "boundary_degenerate");
        }
    }

    state.strategies.push("seeded_random_trials".to_owned());
    let mut rng = SeededRng::new(bounds.seed);
    let low = if state.domain == SearchDomain::Naturals {
        0
    } else {
        -bounds.bound
    };
    for _ in 0..bounds.trials {
        let mut binding = BTreeMap::new();
        for variable in &state.variables {
            let value = match state.domain {
                SearchDomain::Integers | SearchDomain::Naturals => {
                    BigRational::from_integer(BigInt::from(rng.gen_range(low, bounds.bound)))
                }
                _ => rng.next_rational(bounds.bound, 6),
            };
            binding.insert(variable.clone(), value);
        }
        state.probe(WitnessPayload::Scalar(binding), "seeded_random_trials");
    }

    state.strategies.push("bounded_exhaustive".to_owned());
    let start = if state.domain == SearchDomain::Naturals {
        0
    } else {
        -bounds.bound
    };
    match state.variables.len() {
        1 => {
            let variable = state.variables[0].clone();
            for value in start..=bounds.bound {
                state.probe(
                    WitnessPayload::Scalar(BTreeMap::from([(
                        variable.clone(),
                        BigRational::from_integer(BigInt::from(value)),
                    )])),
                    "bounded_exhaustive",
                );
            }
            if matches!(
                state.domain,
                SearchDomain::Integers | SearchDomain::Naturals
            ) {
                state.exhaustive_checked = true;
            }
        }
        2 => {
            let limit = bounds.bound.min(10);
            let start = if state.domain == SearchDomain::Naturals {
                0
            } else {
                -limit
            };
            for first in start..=limit {
                for second in start..=limit {
                    state.probe(
                        WitnessPayload::Scalar(BTreeMap::from([
                            (
                                state.variables[0].clone(),
                                BigRational::from_integer(BigInt::from(first)),
                            ),
                            (
                                state.variables[1].clone(),
                                BigRational::from_integer(BigInt::from(second)),
                            ),
                        ])),
                        "bounded_exhaustive",
                    );
                }
            }
            if matches!(
                state.domain,
                SearchDomain::Integers | SearchDomain::Naturals
            ) {
                state.exhaustive_checked = true;
            }
        }
        3 => {
            let limit = bounds.bound.min(5);
            let start = if state.domain == SearchDomain::Naturals {
                0
            } else {
                -limit
            };
            for first in start..=limit {
                for second in start..=limit {
                    for third in start..=limit {
                        state.probe(
                            WitnessPayload::Scalar(BTreeMap::from([
                                (
                                    state.variables[0].clone(),
                                    BigRational::from_integer(BigInt::from(first)),
                                ),
                                (
                                    state.variables[1].clone(),
                                    BigRational::from_integer(BigInt::from(second)),
                                ),
                                (
                                    state.variables[2].clone(),
                                    BigRational::from_integer(BigInt::from(third)),
                                ),
                            ])),
                            "bounded_exhaustive",
                        );
                    }
                }
            }
            if matches!(
                state.domain,
                SearchDomain::Integers | SearchDomain::Naturals
            ) {
                state.exhaustive_checked = true;
            }
        }
        _ => state
            .limitations
            .push("Bounded exhaustive scalar search supports at most three variables.".to_owned()),
    }
}

fn graph_search(state: &mut AttackState, bounds: &SearchBounds) {
    state.strategies.push("boundary_degenerate".to_owned());
    for (name, graph) in boundary_graphs() {
        state.probe(
            WitnessPayload::Graph(graph),
            &format!("boundary_degenerate:{name}"),
        );
    }

    state.strategies.push("bounded_exhaustive".to_owned());
    for order in 0..=5 {
        for graph in all_graphs(order) {
            state.probe(WitnessPayload::Graph(graph), "bounded_exhaustive");
        }
    }
    state.exhaustive_checked = true;

    state.strategies.push("seeded_random_trials".to_owned());
    let mut rng = SeededRng::new(bounds.seed ^ 0xA5A5_5A5A);
    for _ in 0..bounds.trials.min(200) {
        let order = rng.gen_range(3, 8) as usize;
        let mut graph = Graph::new(false);
        for index in 0..order {
            graph.add_node(index.to_string());
        }
        for i in 0..order {
            for j in i + 1..order {
                let threshold = rng.gen_range(15, 85);
                if rng.gen_range(0, 99) < threshold {
                    graph.add_unweighted_edge(i.to_string(), j.to_string());
                }
            }
        }
        state.probe(WitnessPayload::Graph(graph), "seeded_random_trials");
    }
}

fn random_matrix(rng: &mut SeededRng, dimension: usize) -> Matrix {
    (0..dimension)
        .map(|_| {
            (0..dimension)
                .map(|_| BigRational::from_integer(BigInt::from(rng.gen_range(-3, 3))))
                .collect()
        })
        .collect()
}

fn matrix_search(state: &mut AttackState, bounds: &SearchBounds) {
    if state.variables.is_empty() {
        state.variables.push("A".to_owned());
    }
    state.strategies.push("boundary_degenerate".to_owned());
    let boundary_2x2 = boundary_matrices_2x2();
    if state.variables.len() == 1 {
        let variable = state.variables[0].clone();
        let mut boundary = boundary_2x2.clone();
        boundary.extend(boundary_matrices_3x3());
        for (_, matrix) in &boundary {
            state.probe(
                WitnessPayload::Matrices(BTreeMap::from([(variable.clone(), matrix.clone())])),
                "boundary_degenerate",
            );
        }
    } else {
        let mut count = 0;
        'pairs: for (_, first) in &boundary_2x2 {
            for (_, second) in &boundary_2x2 {
                if count >= 200 {
                    break 'pairs;
                }
                let mut matrices = BTreeMap::from([
                    (state.variables[0].clone(), first.clone()),
                    (state.variables[1].clone(), second.clone()),
                ]);
                for extra in state.variables.iter().skip(2) {
                    matrices.insert(extra.clone(), linalg::identity(2));
                }
                state.probe(WitnessPayload::Matrices(matrices), "boundary_degenerate");
                count += 1;
            }
        }
    }

    state.strategies.push("seeded_random_trials".to_owned());
    let mut rng = SeededRng::new(bounds.seed ^ 0x5EED_5EED);
    for _ in 0..bounds.trials.min(200) {
        let dimension = if rng.gen_range(0, 9) < 8 { 2 } else { 3 };
        let mut matrices = BTreeMap::new();
        for variable in &state.variables {
            matrices.insert(variable.clone(), random_matrix(&mut rng, dimension));
        }
        state.probe(WitnessPayload::Matrices(matrices), "seeded_random_trials");
    }

    state.strategies.push("bounded_exhaustive".to_owned());
    if state.variables.len() == 1 {
        let variable = state.variables[0].clone();
        for a in [-1i64, 0, 1] {
            for b in [-1i64, 0, 1] {
                for c in [-1i64, 0, 1] {
                    for d in [-1i64, 0, 1] {
                        state.probe(
                            WitnessPayload::Matrices(BTreeMap::from([(
                                variable.clone(),
                                small_matrix(&[&[a, b], &[c, d]]),
                            )])),
                            "bounded_exhaustive",
                        );
                    }
                }
            }
        }
    } else if state.variables.len() == 2 {
        let mut count = 0;
        'exhaustive: for a in [-1i64, 0, 1] {
            for b in [-1i64, 0, 1] {
                for c in [-1i64, 0, 1] {
                    for d in [-1i64, 0, 1] {
                        let first = small_matrix(&[&[a, b], &[c, d]]);
                        let second = small_matrix(&[&[a, b], &[c, d]]);
                        state.probe(
                            WitnessPayload::Matrices(BTreeMap::from([
                                (state.variables[0].clone(), first),
                                (state.variables[1].clone(), second),
                            ])),
                            "bounded_exhaustive",
                        );
                        count += 1;
                        if count >= 400 {
                            break 'exhaustive;
                        }
                    }
                }
            }
        }
    } else {
        state
            .limitations
            .push("Bounded exhaustive matrix search supports at most two variables.".to_owned());
    }
}

// ---------------------------------------------------------------------------
// Minimization
// ---------------------------------------------------------------------------

fn shrink_candidates(value: &BigRational, domain: SearchDomain) -> Vec<BigRational> {
    let mut out = Vec::new();
    if value.is_integer() {
        out.push(BigRational::zero());
        let integer = value.to_integer();
        let magnitude = integer.abs();
        let sign = if integer.is_negative() { -1i64 } else { 1 };
        let bound = magnitude
            .to_u64()
            .map(|value| value.saturating_sub(1).min(200))
            .unwrap_or(0);
        for step in 1..=bound {
            out.push(BigRational::from_integer(
                BigInt::from(sign) * BigInt::from(step),
            ));
        }
        let mut step = bound + 1;
        while BigInt::from(step) < magnitude {
            out.push(BigRational::from_integer(
                BigInt::from(sign) * BigInt::from(step),
            ));
            step = step.saturating_mul(2);
        }
        // The opposite sign often unlocks a further shrink (e.g. -5 -> 1).
        for step in 1..=bound.min(4) {
            out.push(BigRational::from_integer(
                BigInt::from(-sign) * BigInt::from(step),
            ));
        }
    } else {
        // Integers always dominate fractions in the minimality order.
        let truncated = value.to_integer();
        out.push(BigRational::from_integer(truncated.clone()));
        if !truncated.is_zero() {
            out.push(BigRational::from_integer(truncated.clone() - BigInt::one()));
            out.push(BigRational::from_integer(truncated + BigInt::one()));
        }
        let mut halvings = Vec::new();
        let mut current = value.clone();
        let two = BigRational::from_integer(BigInt::from(2));
        for _ in 0..8 {
            current /= &two;
            if current.is_zero()
                || current.abs() < BigRational::new(BigInt::one(), BigInt::from(1_000_000))
            {
                break;
            }
            halvings.push(current.clone());
        }
        out.push(BigRational::zero());
        out.extend(halvings.into_iter().rev());
    }
    // Domain guard: shrinking must never leave the searched domain.
    // (Regression: a naturals witness for `n^3 <= n^2 + 10n` shrank to
    // n = -1 via the opposite-sign candidates — an invalid witness.)
    out.retain(|candidate| match domain {
        SearchDomain::Naturals => candidate.is_integer() && !candidate.is_negative(),
        SearchDomain::Integers => candidate.is_integer(),
        _ => true,
    });
    out
}

fn graph_without_edge(graph: &Graph, removed: &(String, String)) -> Graph {
    let mut result = Graph::new(graph.is_directed());
    for node in graph.nodes() {
        result.add_node(node);
    }
    for (u, v, weight) in graph.edges() {
        if (&u, &v) == (&removed.0, &removed.1) {
            continue;
        }
        result.add_edge(u, v, weight);
    }
    result
}

fn graph_without_node(graph: &Graph, removed: &str) -> Graph {
    let mut result = Graph::new(graph.is_directed());
    for node in graph.nodes() {
        if node != removed {
            result.add_node(node);
        }
    }
    for (u, v, weight) in graph.edges() {
        if u == removed || v == removed {
            continue;
        }
        result.add_edge(u, v, weight);
    }
    result
}

fn graph_with_edge_weight(graph: &Graph, edge: &(String, String), weight: BigRational) -> Graph {
    let mut result = Graph::new(graph.is_directed());
    for node in graph.nodes() {
        result.add_node(node);
    }
    for (u, v, existing) in graph.edges() {
        let new_weight = if (&u, &v) == (&edge.0, &edge.1) {
            weight.clone()
        } else {
            existing
        };
        result.add_edge(u, v, new_weight);
    }
    result
}

/// Contract `edge = (u, v)` by merging `v` into `u` (simple-graph semantics:
/// parallel edges collapse, the contracted edge disappears, and newly created
/// self-loops are dropped).
fn graph_with_contracted_edge(graph: &Graph, edge: &(String, String)) -> Graph {
    let (keep, remove) = (&edge.0, &edge.1);
    if keep == remove {
        return graph.clone();
    }
    let mut result = Graph::new(graph.is_directed());
    for node in graph.nodes() {
        if &node != remove {
            result.add_node(node);
        }
    }
    for (u, v, weight) in graph.edges() {
        if (&u, &v) == (keep, remove) || (&u, &v) == (remove, keep) {
            continue;
        }
        let was_loop = u == v;
        let u = if &u == remove { keep.clone() } else { u };
        let v = if &v == remove { keep.clone() } else { v };
        if u == v && !was_loop {
            continue;
        }
        if result.has_edge(&u, &v) {
            continue;
        }
        result.add_edge(u, v, weight);
    }
    result
}

impl AttackState {
    fn minimize(&self, witness: &CounterexampleWitness) -> CounterexampleWitness {
        match &witness.assignment {
            WitnessPayload::Scalar(binding) => self.shrink_scalar(witness, binding),
            WitnessPayload::Graph(graph) => self.shrink_graph(witness, graph),
            WitnessPayload::Matrices(matrices) => self.shrink_matrix(witness, matrices),
        }
    }

    fn rebuild_witness(
        &self,
        witness: &CounterexampleWitness,
        payload: WitnessPayload,
    ) -> CounterexampleWitness {
        match self.violation(&payload) {
            Some((lhs, rhs, clause)) => {
                CounterexampleWitness::new(payload, lhs, rhs, &clause, &witness.strategy)
            }
            None => witness.clone(),
        }
    }

    fn shrink_scalar(
        &self,
        witness: &CounterexampleWitness,
        binding: &BTreeMap<String, BigRational>,
    ) -> CounterexampleWitness {
        let mut current = binding.clone();
        let mut current_key = WitnessPayload::Scalar(current.clone()).minimality_key();
        let mut evaluations = 0usize;
        'rounds: for _ in 0..8 {
            let mut improved = false;
            for variable in binding.keys().cloned().collect::<Vec<_>>() {
                for candidate_value in shrink_candidates(&current[&variable], self.domain) {
                    if evaluations >= 300 {
                        break 'rounds;
                    }
                    evaluations += 1;
                    let mut trial = current.clone();
                    trial.insert(variable.clone(), candidate_value);
                    let trial_key = WitnessPayload::Scalar(trial.clone()).minimality_key();
                    if trial_key >= current_key {
                        continue;
                    }
                    if self
                        .violation(&WitnessPayload::Scalar(trial.clone()))
                        .is_some()
                    {
                        current = trial;
                        current_key = trial_key;
                        improved = true;
                        break;
                    }
                }
            }
            if !improved {
                break;
            }
        }
        self.rebuild_witness(witness, WitnessPayload::Scalar(current))
    }

    fn shrink_graph(
        &self,
        witness: &CounterexampleWitness,
        graph: &Graph,
    ) -> CounterexampleWitness {
        let mut current = graph.clone();
        if self
            .violation(&WitnessPayload::Graph(current.clone()))
            .is_none()
        {
            return witness.clone();
        }
        let mut evaluations = 0usize;
        let mut changed = true;
        while changed && evaluations < 400 {
            changed = false;
            let current_key = WitnessPayload::Graph(current.clone()).minimality_key();
            // 1. Remove a node (largest effect on the primary order key).
            for node in current.nodes() {
                if evaluations >= 400 {
                    break;
                }
                let trial = graph_without_node(&current, &node);
                if WitnessPayload::Graph(trial.clone()).minimality_key() >= current_key {
                    continue;
                }
                evaluations += 1;
                if self
                    .violation(&WitnessPayload::Graph(trial.clone()))
                    .is_some()
                {
                    current = trial;
                    changed = true;
                    break;
                }
            }
            if changed {
                continue;
            }
            // 2. Contract an edge (also reduces the order).
            for (u, v, _) in current.edges() {
                if u == v || evaluations >= 400 {
                    continue;
                }
                let trial = graph_with_contracted_edge(&current, &(u.clone(), v.clone()));
                if WitnessPayload::Graph(trial.clone()).minimality_key() >= current_key {
                    continue;
                }
                evaluations += 1;
                if self
                    .violation(&WitnessPayload::Graph(trial.clone()))
                    .is_some()
                {
                    current = trial;
                    changed = true;
                    break;
                }
            }
            if changed {
                continue;
            }
            // 3. Remove an edge.
            for (u, v, _) in current.edges() {
                if evaluations >= 400 {
                    break;
                }
                let trial = graph_without_edge(&current, &(u, v));
                if WitnessPayload::Graph(trial.clone()).minimality_key() >= current_key {
                    continue;
                }
                evaluations += 1;
                if self
                    .violation(&WitnessPayload::Graph(trial.clone()))
                    .is_some()
                {
                    current = trial;
                    changed = true;
                    break;
                }
            }
            if changed {
                continue;
            }
            // 4. Shrink an edge weight.
            for (u, v, weight) in current.edges() {
                if evaluations >= 400 {
                    break;
                }
                let mut candidates = Vec::new();
                if weight.abs() > BigRational::one() {
                    candidates.push(BigRational::one());
                    candidates.push(-BigRational::one());
                }
                let halved = &weight / BigRational::from_integer(BigInt::from(2));
                if halved.abs() < weight.abs() {
                    candidates.push(halved);
                }
                for candidate in candidates {
                    let trial =
                        graph_with_edge_weight(&current, &(u.clone(), v.clone()), candidate);
                    if WitnessPayload::Graph(trial.clone()).minimality_key() >= current_key {
                        continue;
                    }
                    evaluations += 1;
                    if self
                        .violation(&WitnessPayload::Graph(trial.clone()))
                        .is_some()
                    {
                        current = trial;
                        changed = true;
                        break;
                    }
                }
                if changed {
                    break;
                }
            }
        }
        self.rebuild_witness(witness, WitnessPayload::Graph(current))
    }

    fn shrink_matrix(
        &self,
        witness: &CounterexampleWitness,
        matrices: &BTreeMap<String, Matrix>,
    ) -> CounterexampleWitness {
        let mut current = matrices.clone();
        if self
            .violation(&WitnessPayload::Matrices(current.clone()))
            .is_none()
        {
            return witness.clone();
        }
        let mut evaluations = 0usize;
        let mut changed = true;
        while changed && evaluations < 300 {
            changed = false;
            let current_key = WitnessPayload::Matrices(current.clone()).minimality_key();
            let variables: Vec<String> = current.keys().cloned().collect();
            // 1. Entry-wise zeroing/shrinking.
            'entries: for variable in &variables {
                let matrix = current[variable].clone();
                for row in 0..matrix.len() {
                    for column in 0..matrix[row].len() {
                        for candidate in shrink_candidates(&matrix[row][column], self.domain) {
                            if evaluations >= 300 {
                                break 'entries;
                            }
                            let mut trial_matrix = matrix.clone();
                            trial_matrix[row][column] = candidate;
                            let mut trial = current.clone();
                            trial.insert(variable.clone(), trial_matrix);
                            if WitnessPayload::Matrices(trial.clone()).minimality_key()
                                >= current_key
                            {
                                continue;
                            }
                            evaluations += 1;
                            if self
                                .violation(&WitnessPayload::Matrices(trial.clone()))
                                .is_some()
                            {
                                current = trial;
                                changed = true;
                                break 'entries;
                            }
                        }
                    }
                }
            }
            if changed {
                continue;
            }
            let dimension = current.values().next().map_or(0, linalg::rows);
            let all_square = dimension > 0
                && current.values().all(|matrix| {
                    linalg::rows(matrix) == dimension && linalg::cols(matrix) == dimension
                });
            if !all_square {
                continue;
            }
            // 2. Zero a whole row and its matching column.
            'rows: for variable in &variables {
                let matrix = current[variable].clone();
                for index in 0..dimension {
                    if evaluations >= 300 {
                        break 'rows;
                    }
                    let mut trial_matrix = matrix.clone();
                    for position in 0..dimension {
                        trial_matrix[index][position] = BigRational::zero();
                        trial_matrix[position][index] = BigRational::zero();
                    }
                    let mut trial = current.clone();
                    trial.insert(variable.clone(), trial_matrix);
                    if WitnessPayload::Matrices(trial.clone()).minimality_key() >= current_key {
                        continue;
                    }
                    evaluations += 1;
                    if self
                        .violation(&WitnessPayload::Matrices(trial.clone()))
                        .is_some()
                    {
                        current = trial;
                        changed = true;
                        break 'rows;
                    }
                }
            }
            if changed {
                continue;
            }
            // 3. Delete a row and the matching column (principal submatrix).
            if dimension > 1 {
                'delete: for variable in &variables {
                    let matrix = current[variable].clone();
                    for index in 0..dimension {
                        if evaluations >= 300 {
                            break 'delete;
                        }
                        let reduced: Matrix = matrix
                            .iter()
                            .enumerate()
                            .filter(|(row, _)| *row != index)
                            .map(|(_, row)| {
                                row.iter()
                                    .enumerate()
                                    .filter(|(column, _)| *column != index)
                                    .map(|(_, value)| value.clone())
                                    .collect()
                            })
                            .collect();
                        let mut trial = current.clone();
                        trial.insert(variable.clone(), reduced);
                        if WitnessPayload::Matrices(trial.clone()).minimality_key() >= current_key {
                            continue;
                        }
                        evaluations += 1;
                        if self
                            .violation(&WitnessPayload::Matrices(trial.clone()))
                            .is_some()
                        {
                            current = trial;
                            changed = true;
                            break 'delete;
                        }
                    }
                }
            }
            if changed {
                continue;
            }
            // 4. Divide every matrix by a common integer factor.
            'scale: for factor in 2..=4i64 {
                if current.values().flatten().flatten().any(|value| {
                    !value.is_integer() || !(value.to_integer() % BigInt::from(factor)).is_zero()
                }) {
                    continue;
                }
                let trial: BTreeMap<String, Matrix> = current
                    .iter()
                    .map(|(name, matrix)| {
                        (
                            name.clone(),
                            linalg::scale(
                                matrix,
                                &BigRational::new(BigInt::one(), BigInt::from(factor)),
                            ),
                        )
                    })
                    .collect();
                if WitnessPayload::Matrices(trial.clone()).minimality_key() >= current_key {
                    continue 'scale;
                }
                evaluations += 1;
                if self
                    .violation(&WitnessPayload::Matrices(trial.clone()))
                    .is_some()
                {
                    current = trial;
                    changed = true;
                    break 'scale;
                }
            }
        }
        self.rebuild_witness(witness, WitnessPayload::Matrices(current))
    }
}

// ---------------------------------------------------------------------------
// Domain restriction suggestions
// ---------------------------------------------------------------------------

/// Weakest evidence-backed domain restriction validated against witnesses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DomainRestrictionSuggestion {
    /// Added condition.
    pub condition: String,
    /// Resulting restricted conjecture.
    pub restricted_conjecture: String,
    /// Witnesses excluded by the condition.
    pub eliminated_counterexamples: usize,
    /// Total collected witnesses.
    pub total_counterexamples: usize,
    /// Valid samples kept by the condition.
    pub retained_valid_instances: usize,
    /// Total collected valid samples.
    pub total_valid_instances: usize,
    /// Exact fraction of valid samples kept.
    pub retention: BigRational,
    /// The restricted statement was re-checked against the collected samples.
    pub verified_on_restricted_sample: bool,
}

impl DomainRestrictionSuggestion {
    /// Retention as an approximate ratio for ranking/reporting.
    pub fn retention_ratio(&self) -> f64 {
        num_traits::ToPrimitive::to_f64(&self.retention).unwrap_or(0.0)
    }
}

fn deduplicate(values: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .iter()
        .filter(|value| seen.insert((*value).clone()))
        .cloned()
        .collect()
}

fn restriction_conditions(domain: SearchDomain, variables: &[String]) -> Vec<String> {
    let mut conditions = Vec::new();
    if domain.is_scalar() {
        for variable in variables.iter().take(3) {
            for condition in [
                format!("{variable} != 0"),
                format!("{variable} > 0"),
                format!("{variable} >= 1"),
                format!("{variable} >= 2"),
                format!("{variable} >= 0"),
                format!("{variable} != 1"),
                format!("{variable} != -1"),
            ] {
                conditions.push(condition);
            }
        }
        if variables.len() >= 2 {
            let (first, second) = (&variables[0], &variables[1]);
            for condition in [
                format!("{first} != {second}"),
                format!("{first} >= {second}"),
                format!("{first} > 0 and {second} > 0"),
                format!("{first} >= 0 and {second} >= 0"),
                format!("{first} * {second} >= 0"),
            ] {
                conditions.push(condition);
            }
        }
    } else if domain == SearchDomain::Matrix {
        if variables.len() >= 2 {
            conditions.push(format!(
                "{}*{} == {}*{}",
                variables[0], variables[1], variables[1], variables[0]
            ));
        }
        conditions.extend(["invertible".to_owned(), "symmetric".to_owned()]);
    } else {
        for condition in ["connected", "bipartite", "tree", "n >= 3", "2*delta >= n"] {
            conditions.push(condition.to_owned());
        }
    }
    deduplicate(&conditions)
}

impl AttackState {
    fn satisfies_condition(&self, condition: &str, payload: &WitnessPayload) -> bool {
        split_conjunction(condition).iter().all(|clause| {
            matches!(
                evaluate_clause(self.domain, clause, payload).outcome,
                ClauseOutcome::True
            )
        })
    }

    fn suggest_restrictions(&self, original: &str) -> Vec<DomainRestrictionSuggestion> {
        if self.counterexamples.is_empty() {
            return Vec::new();
        }
        let normalized_conclusions: BTreeSet<String> = self
            .parsed
            .conclusion_clauses
            .iter()
            .map(|clause| clause.replace(' ', "").to_lowercase())
            .collect();
        let total_counterexamples = self.counterexamples.len();
        let total_valid_instances = self.valid_samples.len();
        let mut suggestions = Vec::new();
        for condition in restriction_conditions(self.domain, &self.variables) {
            if normalized_conclusions.contains(&condition.replace(' ', "").to_lowercase()) {
                continue;
            }
            let eliminated = self
                .counterexamples
                .iter()
                .filter(|witness| !self.satisfies_condition(&condition, &witness.assignment))
                .count();
            if eliminated < total_counterexamples {
                continue;
            }
            let retained = self
                .valid_samples
                .iter()
                .filter(|sample| self.satisfies_condition(&condition, sample))
                .count();
            let retention = if total_valid_instances == 0 {
                BigRational::one()
            } else {
                BigRational::new(BigInt::from(retained), BigInt::from(total_valid_instances))
            };
            let restricted_conjecture = if self.parsed.premise_clauses.is_empty() {
                format!("({condition}) => ({original})")
            } else {
                let mut premises = self.parsed.premise_clauses.clone();
                premises.push(condition.clone());
                format!(
                    "({}) => ({})",
                    premises.join(" and "),
                    self.parsed.conclusion_clauses.join(" and ")
                )
            };
            suggestions.push(DomainRestrictionSuggestion {
                condition,
                restricted_conjecture,
                eliminated_counterexamples: eliminated,
                total_counterexamples,
                retained_valid_instances: retained,
                total_valid_instances,
                retention,
                verified_on_restricted_sample: true,
            });
        }
        suggestions.sort_by(|left, right| {
            right
                .retention
                .cmp(&left.retention)
                .then_with(|| left.condition.len().cmp(&right.condition.len()))
        });
        suggestions.truncate(5);
        suggestions
    }
}

// ---------------------------------------------------------------------------
// Main entry point
// ---------------------------------------------------------------------------

/// Complete output of a conjecture attack.
#[derive(Clone, Debug, PartialEq)]
pub struct ConjectureAttackResult {
    /// Original conjecture text.
    pub original_conjecture: String,
    /// Search domain.
    pub domain: SearchDomain,
    /// Four-way verdict.
    pub verdict: CounterexampleVerdict,
    /// Epistemic status (never `VERIFIED`).
    pub verification_status: VerificationStatus,
    /// Whether a counterexample was found.
    pub refuted: bool,
    /// The conclusion is an exact polynomial identity.
    pub symbolic_identity: bool,
    /// Every instance of the bounded family was checked.
    pub exhaustive_checked: bool,
    /// Smallest minimized witness.
    pub minimal_counterexample: Option<CounterexampleWitness>,
    /// Number of collected witnesses.
    pub counterexamples_found: usize,
    /// Weakest restriction proposals.
    pub suggested_restrictions: Vec<DomainRestrictionSuggestion>,
    /// Instances whose premises held.
    pub tested_instances: usize,
    /// Instances that satisfied the whole conjecture.
    pub valid_instances: usize,
    /// Instances that could not be decided (undefined or unknown clauses).
    pub undetermined_instances: usize,
    /// Strategies that were executed.
    pub strategies_executed: Vec<String>,
    /// Variables bound during the search.
    pub variables: Vec<String>,
    /// Search budget used.
    pub bounds: SearchBounds,
    /// Candidate results.
    pub candidates: Vec<CandidateResult>,
    /// Supporting evidence.
    pub evidence: Vec<EvidenceItem>,
    /// Explanations.
    pub explanations: Vec<String>,
    /// Limitations.
    pub limitations: Vec<String>,
}

fn extract_scalar_variables(parsed: &ParsedConjecture, explicit: &[String]) -> Vec<String> {
    if !explicit.is_empty() {
        return deduplicate(explicit);
    }
    let mut names = Vec::new();
    for clause in parsed
        .premise_clauses
        .iter()
        .chain(&parsed.conclusion_clauses)
    {
        let normalized = normalize_scalar_clause(clause);
        let targets: Vec<String> = match split_relation(&normalized) {
            Some((lhs, _, rhs)) => vec![lhs, rhs],
            None => vec![normalized.clone()],
        };
        for target in targets {
            let text = parse_predicate_call(&target)
                .map(|(_, inner)| inner.to_owned())
                .unwrap_or(target);
            if let Ok(expr) = text.parse::<Expr>() {
                for symbol in expr_symbols(&expr) {
                    if !names.contains(&symbol) {
                        names.push(symbol);
                    }
                }
            }
        }
    }
    if names.is_empty() {
        names.push("x".to_owned());
    }
    names
}

fn extract_matrix_variables(parsed: &ParsedConjecture, explicit: &[String]) -> Vec<String> {
    if !explicit.is_empty() {
        return deduplicate(explicit);
    }
    let mut names = Vec::new();
    for clause in parsed
        .premise_clauses
        .iter()
        .chain(&parsed.conclusion_clauses)
    {
        let targets: Vec<String> = match split_relation(clause) {
            Some((lhs, _, rhs)) => vec![lhs, rhs],
            None => vec![clause.clone()],
        };
        for target in targets {
            let Some(tokens) = tokenize_matrix_expression(&target) else {
                continue;
            };
            for token in tokens {
                if let MatrixToken::Ident(name) = token {
                    if matches!(
                        name.as_str(),
                        "I" | "O"
                            | "T"
                            | "det"
                            | "tr"
                            | "trace"
                            | "rank"
                            | "inv"
                            | "transpose"
                            | "invertible"
                            | "nonsingular"
                            | "singular"
                            | "symmetric"
                            | "nilpotent"
                            | "commuting"
                            | "diagonalizable"
                    ) {
                        continue;
                    }
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
        }
    }
    if names.is_empty() {
        names.extend(["A".to_owned(), "B".to_owned()]);
    }
    names
}

fn symbolic_identity(parsed: &ParsedConjecture) -> bool {
    if parsed.conclusion_clauses.len() != 1 {
        return false;
    }
    let Some((lhs, op, rhs)) = split_relation(&parsed.conclusion_clauses[0]) else {
        return false;
    };
    if op != RelationOp::Eq {
        return false;
    }
    let (Ok(lhs), Ok(rhs)) = (lhs.parse::<Expr>(), rhs.parse::<Expr>()) else {
        return false;
    };
    let difference = Expr::binary(mathmind_core::expr::BinaryOp::Sub, lhs, rhs);
    Poly::from_expr_auto(&difference).is_some_and(|poly| poly.is_zero())
}

fn metadata(entries: Vec<(&str, serde_json::Value)>) -> JsonMap {
    json_map(entries)
}

/// Attack a conjecture: boundary cases, seeded trials, bounded exhaustive
/// search, exact symbolic difference, witness minimization, and weakest
/// restriction proposals.
pub fn attack_conjecture(input: &AttackInput) -> ConjectureAttackResult {
    let parsed = ParsedConjecture::parse(&input.conjecture, &input.assumptions);
    let variables = match input.domain {
        SearchDomain::Graph => Vec::new(),
        SearchDomain::Matrix => extract_matrix_variables(&parsed, &input.variables),
        _ => extract_scalar_variables(&parsed, &input.variables),
    };
    let mut state = AttackState::new(parsed, input.domain, variables);
    match input.domain {
        SearchDomain::Graph => graph_search(&mut state, &input.bounds),
        SearchDomain::Matrix => matrix_search(&mut state, &input.bounds),
        _ => scalar_search(&mut state, &input.bounds),
    }

    let symbolic = input.domain.is_scalar() && symbolic_identity(&state.parsed);

    let mut collected = state.counterexamples.clone();
    collected.sort_by(|left, right| left.minimality_key.cmp(&right.minimality_key));
    let minimal_counterexample = collected.first().map(|witness| state.minimize(witness));

    let suggestions = state.suggest_restrictions(&input.conjecture);

    let verdict = if !collected.is_empty() {
        CounterexampleVerdict::CounterexampleFound
    } else if symbolic {
        CounterexampleVerdict::SymbolicallyVerified
    } else if state.tested > 0 {
        CounterexampleVerdict::NoCounterexampleWithinBounds
    } else {
        CounterexampleVerdict::Inconclusive
    };
    let verification_status = verdict.verification_status();
    let refuted = verdict == CounterexampleVerdict::CounterexampleFound;

    let mut explanations = vec![format!(
        "Executed strategies {:?}: {} tested instances, {} valid, {} undetermined, {} counterexample(s).",
        state.strategies,
        state.tested,
        state.valid,
        state.undetermined,
        collected.len()
    )];
    explanations.push(format!("Verdict: {}.", verdict.as_str()));
    if symbolic {
        explanations.push(
            "The conclusion's polynomial difference simplifies identically to zero.".to_owned(),
        );
    }
    if state.exhaustive_checked {
        explanations.push(
            "The declared bounded family was enumerated completely; this is still not a proof."
                .to_owned(),
        );
    }
    if let Some(witness) = &minimal_counterexample {
        explanations.push(format!(
            "Minimized counterexample ({}): {}.",
            witness.strategy, witness.violation_detail
        ));
    }
    let mut limitations = state.limitations.clone();
    limitations.push(
        "Bounded search cannot prove universal validity; absence of a witness is not a proof."
            .to_owned(),
    );
    if state.tested == 0 {
        limitations.push(
            "No valid instances satisfied the conjecture premises within the search budget."
                .to_owned(),
        );
    }
    if state.undetermined > 0 {
        limitations.push(format!(
            "{} instance(s) had undefined or undecidable clauses and were not counted as refutations.",
            state.undetermined
        ));
    }

    let mut evidence = Vec::new();
    if let Some(witness) = &minimal_counterexample {
        evidence.push(EvidenceItem {
            kind: "counterexample_witness".to_owned(),
            description: witness.violation_detail.clone(),
            symbolic_check: Some(false),
            numerical_trials: Some(state.tested as u64),
            counterexample: Some(
                witness
                    .assignment_map()
                    .into_iter()
                    .map(|(name, value)| (name, serde_json::Value::String(value)))
                    .collect(),
            ),
            data: metadata(vec![
                ("strategy", json!(witness.strategy)),
                ("lhs_value", json!(witness.lhs_value)),
                ("rhs_value", json!(witness.rhs_value)),
                ("total_counterexamples", json!(collected.len())),
            ]),
        });
    } else {
        evidence.push(EvidenceItem {
            kind: "conjecture_support".to_owned(),
            description: format!(
                "Zero counterexamples across {} tested instances.",
                state.tested
            ),
            symbolic_check: Some(symbolic),
            numerical_trials: Some(state.tested as u64),
            counterexample: None,
            data: metadata(vec![
                ("exhaustive_checked", json!(state.exhaustive_checked)),
                ("verdict", json!(verdict.as_str())),
            ]),
        });
    }

    let mut candidates = Vec::new();
    for (index, suggestion) in suggestions.iter().enumerate() {
        candidates.push(CandidateResult {
            id: format!("restriction_{}", index + 1),
            title: format!("Restricted Conjecture ({})", suggestion.condition),
            domain: input.domain.as_str().to_owned(),
            expression: suggestion.restricted_conjecture.clone(),
            canonical_form: suggestion.restricted_conjecture.clone(),
            score: 0.5 + 0.45 * suggestion.retention_ratio(),
            verification_status: if suggestion.retained_valid_instances > 0 {
                VerificationStatus::Candidate
            } else {
                VerificationStatus::Experimental
            },
            holding_conditions: vec![suggestion.condition.clone()],
            formalizable_lean: None,
            metadata: metadata(vec![
                ("retention", json!(suggestion.retention_ratio())),
                (
                    "eliminated_counterexamples",
                    json!(suggestion.eliminated_counterexamples),
                ),
            ]),
        });
    }
    if candidates.is_empty() && !refuted {
        candidates.push(CandidateResult {
            id: "original_conjecture".to_owned(),
            title: "Unrefuted Conjecture".to_owned(),
            domain: input.domain.as_str().to_owned(),
            expression: input.conjecture.clone(),
            canonical_form: input.conjecture.clone(),
            score: if verification_status == VerificationStatus::Candidate {
                0.9
            } else {
                0.65
            },
            verification_status,
            holding_conditions: input.assumptions.clone(),
            formalizable_lean: None,
            metadata: JsonMap::new(),
        });
    }

    ConjectureAttackResult {
        original_conjecture: input.conjecture.clone(),
        domain: input.domain,
        verdict,
        verification_status,
        refuted,
        symbolic_identity: symbolic,
        exhaustive_checked: state.exhaustive_checked,
        minimal_counterexample,
        counterexamples_found: collected.len(),
        suggested_restrictions: suggestions,
        tested_instances: state.tested,
        valid_instances: state.valid,
        undetermined_instances: state.undetermined,
        strategies_executed: state.strategies,
        variables: state.variables,
        bounds: input.bounds,
        candidates,
        evidence,
        explanations,
        limitations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attack(conjecture: &str, domain: SearchDomain) -> ConjectureAttackResult {
        attack_conjecture(&AttackInput::new(conjecture, domain))
    }

    #[test]
    fn relation_and_conjunction_parsing() {
        assert_eq!(
            split_implication("if n > 0 then n^2 > 0"),
            (Some("n > 0".to_owned()), "n^2 > 0".to_owned())
        );
        assert_eq!(
            split_implication("a => b"),
            (Some("a".to_owned()), "b".to_owned())
        );
        assert_eq!(
            split_implication("a -> b"),
            (Some("a".to_owned()), "b".to_owned())
        );
        assert_eq!(split_implication("plain"), (None, "plain".to_owned()));
        assert_eq!(
            split_relation("x <= y"),
            Some(("x".to_owned(), RelationOp::Le, "y".to_owned()))
        );
        assert_eq!(
            split_relation("a >= b"),
            Some(("a".to_owned(), RelationOp::Ge, "b".to_owned()))
        );
        assert_eq!(
            split_relation("f(a, b) == c"),
            Some(("f(a, b)".to_owned(), RelationOp::Eq, "c".to_owned()))
        );
        assert_eq!(split_relation("plain"), None);
        assert_eq!(
            split_conjunction("a and b, c & d"),
            vec!["a", "b", "c", "d"]
        );
        assert_eq!(
            split_conjunction("f(a, b) and g(c, d)"),
            vec!["f(a, b)", "g(c, d)"]
        );
    }

    #[test]
    fn relation_ops_are_exact() {
        assert!(RelationOp::Eq.evaluate(
            &BigRational::new(BigInt::from(1), BigInt::from(2)),
            &BigRational::new(BigInt::from(2), BigInt::from(4))
        ));
        assert!(RelationOp::Lt.evaluate(
            &BigRational::from_integer(BigInt::from(-1)),
            &BigRational::zero()
        ));
        assert!(!RelationOp::Ge.evaluate(&BigRational::zero(), &BigRational::one()));
        for op in [
            RelationOp::Eq,
            RelationOp::Ne,
            RelationOp::Lt,
            RelationOp::Le,
            RelationOp::Gt,
            RelationOp::Ge,
        ] {
            assert_eq!(RelationOp::parse_prefix(op.as_str()), Some(op));
        }
    }

    #[test]
    fn seeded_rng_is_reproducible() {
        let mut first = SeededRng::new(42);
        let mut second = SeededRng::new(42);
        let mut third = SeededRng::new(43);
        let first_values: Vec<u64> = (0..50).map(|_| first.next_u64()).collect();
        let second_values: Vec<u64> = (0..50).map(|_| second.next_u64()).collect();
        assert_eq!(first_values, second_values);
        assert_ne!(first_values[0], third.next_u64());
        let mut rng = SeededRng::new(7);
        for _ in 0..100 {
            let value = rng.gen_range(-3, 5);
            assert!((-3..=5).contains(&value));
        }
        // Full-width ranges must not overflow.
        let _ = rng.gen_range(i64::MIN, i64::MAX);
        assert_eq!(rng.gen_range(7, 7), 7);
        assert_eq!(rng.choose::<i64>(&[]), None);
        assert_eq!(rng.choose(&[7]), Some(&7));
    }

    #[test]
    fn primality_is_deterministic() {
        for prime in [2u64, 3, 5, 97, 7919, 1_000_000_007] {
            assert!(is_prime_u64(prime), "{prime}");
        }
        for composite in [0u64, 1, 4, 9, 91, 1_000_000_006] {
            assert!(!is_prime_u64(composite), "{composite}");
        }
        assert_eq!(primality(&BigInt::from(-5)), Some(false));
        assert_eq!(primality(&BigInt::from(13)), Some(true));
    }

    #[test]
    fn scalar_clause_evaluation() {
        let binding =
            BTreeMap::from([("x".to_owned(), BigRational::from_integer(BigInt::from(3)))]);
        assert_eq!(
            evaluate_scalar_clause("x > 2", &binding).outcome,
            ClauseOutcome::True
        );
        assert_eq!(
            evaluate_scalar_clause("x < 2", &binding).outcome,
            ClauseOutcome::False
        );
        assert_eq!(
            evaluate_scalar_clause("x is odd", &binding).outcome,
            ClauseOutcome::True
        );
        assert_eq!(
            evaluate_scalar_clause("prime(x)", &binding).outcome,
            ClauseOutcome::True
        );
        assert_eq!(
            evaluate_scalar_clause("even(x)", &binding).outcome,
            ClauseOutcome::False
        );
        // Division by zero is undefined, not false.
        let zero = BTreeMap::from([("x".to_owned(), BigRational::zero())]);
        assert!(matches!(
            evaluate_scalar_clause("1/x == 2", &zero).outcome,
            ClauseOutcome::Undefined { .. }
        ));
    }

    #[test]
    fn symbolic_identity_is_recognized() {
        let result = attack("x^2 - 1 == (x - 1)*(x + 1)", SearchDomain::Reals);
        assert_eq!(result.verdict, CounterexampleVerdict::SymbolicallyVerified);
        assert!(result.symbolic_identity);
        assert_eq!(result.verification_status, VerificationStatus::Candidate);
        assert!(!result.refuted);
        assert!(result.minimal_counterexample.is_none());
    }

    #[test]
    fn non_identity_is_not_symbolically_verified() {
        let result = attack("x^2 == x", SearchDomain::Reals);
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        assert!(!result.symbolic_identity);
        assert!(result.refuted);
        assert_eq!(result.verification_status, VerificationStatus::Refuted);
    }

    #[test]
    fn inequality_counterexample_is_found_and_minimized() {
        let result = attack("x^2 >= x", SearchDomain::Reals);
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        let witness = result.minimal_counterexample.unwrap();
        assert!(
            witness.minimality_key.tertiary <= BigRational::new(BigInt::from(1), BigInt::from(2))
        );
        match witness.assignment {
            WitnessPayload::Scalar(binding) => {
                let x = &binding["x"];
                assert!(x > &BigRational::zero() && x < &BigRational::one());
            }
            other => panic!("unexpected payload {other:?}"),
        }
    }

    #[test]
    fn no_counterexample_within_bounds() {
        let result = attack("n^2 >= n", SearchDomain::Naturals);
        assert_eq!(
            result.verdict,
            CounterexampleVerdict::NoCounterexampleWithinBounds
        );
        assert_eq!(result.verification_status, VerificationStatus::Experimental);
        assert!(result.exhaustive_checked);
        assert!(!result.refuted);
        assert!(result.tested_instances > 0);
        let result = attack("n + 1 > n", SearchDomain::Integers);
        assert_eq!(
            result.verdict,
            CounterexampleVerdict::NoCounterexampleWithinBounds
        );
    }

    #[test]
    fn implications_use_premises() {
        let result = attack("if n > 2 then n^2 > n", SearchDomain::Naturals);
        assert_eq!(
            result.verdict,
            CounterexampleVerdict::NoCounterexampleWithinBounds
        );
        let result = attack("if n > 0 then n^2 > n", SearchDomain::Naturals);
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        // n = 1 violates n^2 > n.
        let witness = result.minimal_counterexample.unwrap();
        assert_eq!(
            witness.assignment,
            WitnessPayload::Scalar(BTreeMap::from([("n".to_owned(), BigRational::one())]))
        );
    }

    #[test]
    fn naturals_witness_shrinking_never_leaves_the_domain() {
        // Regression (Evolution Wave 4 negative control): the minimal
        // naturals witness for n^3 <= n^2 + 10n is n = 4. Shrinking must
        // not accept the opposite-sign candidate n = -1, which violates
        // the inequality over Z but is not a natural number.
        let result = attack("n^3 <= n^2 + 10*n", SearchDomain::Naturals);
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        let witness = result.minimal_counterexample.unwrap();
        assert_eq!(
            witness.assignment,
            WitnessPayload::Scalar(BTreeMap::from([(
                "n".to_owned(),
                BigRational::from_integer(BigInt::from(4))
            )]))
        );
    }

    #[test]
    fn predicate_conjectures() {
        let result = attack("prime(n) => n >= 2", SearchDomain::Naturals);
        assert_eq!(
            result.verdict,
            CounterexampleVerdict::NoCounterexampleWithinBounds
        );
        let result = attack("even(n) => n == 2", SearchDomain::Naturals);
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        // No single listed condition eliminates every even witness other than 2.
        assert!(result.suggested_restrictions.is_empty());

        let result = attack("even(n) => n > -1", SearchDomain::Integers);
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        assert!(
            result
                .suggested_restrictions
                .iter()
                .any(|suggestion| suggestion.condition == "n >= 0")
        );
    }

    #[test]
    fn graph_conjectures() {
        let result = attack("if tree then connected", SearchDomain::Graph);
        assert_eq!(
            result.verdict,
            CounterexampleVerdict::NoCounterexampleWithinBounds
        );
        assert!(result.exhaustive_checked);
        let result = attack("if connected then tree", SearchDomain::Graph);
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        let witness = result.minimal_counterexample.unwrap();
        match witness.assignment {
            WitnessPayload::Graph(graph) => {
                let invariants = graph_invariants(&graph);
                assert!(invariants.connected);
                assert!(!invariants.tree);
            }
            other => panic!("unexpected payload {other:?}"),
        }
    }

    #[test]
    fn matrix_conjectures() {
        let result = attack("A*B == B*A", SearchDomain::Matrix);
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        assert!(result.counterexamples_found > 0);
        let result = attack("if invertible then det(A) != 0", SearchDomain::Matrix);
        assert_eq!(
            result.verdict,
            CounterexampleVerdict::NoCounterexampleWithinBounds
        );
    }

    #[test]
    fn matrix_expression_evaluation() {
        let environment = BTreeMap::from([
            ("A".to_owned(), small_matrix(&[&[1, 2], &[3, 4]])),
            ("B".to_owned(), small_matrix(&[&[0, 1], &[1, 0]])),
        ]);
        assert_eq!(
            evaluate_matrix_expression("A + B", &environment, 2),
            Some(MatrixValue::Matrix(small_matrix(&[&[1, 3], &[4, 4]])))
        );
        assert_eq!(
            evaluate_matrix_expression("A*B", &environment, 2),
            Some(MatrixValue::Matrix(small_matrix(&[&[2, 1], &[4, 3]])))
        );
        assert_eq!(
            evaluate_matrix_expression("det(A)", &environment, 2),
            Some(MatrixValue::Scalar(BigRational::from_integer(
                BigInt::from(-2)
            )))
        );
        assert_eq!(
            evaluate_matrix_expression("A^0", &environment, 2),
            Some(MatrixValue::Matrix(linalg::identity(2)))
        );
        assert_eq!(
            evaluate_matrix_expression("inv(A)*A", &environment, 2),
            Some(MatrixValue::Matrix(linalg::identity(2)))
        );
        assert_eq!(
            evaluate_matrix_expression("transpose(B)", &environment, 2),
            Some(MatrixValue::Matrix(environment["B"].clone()))
        );
        assert_eq!(
            evaluate_matrix_expression("rank(A)", &environment, 2),
            Some(MatrixValue::Scalar(BigRational::from_integer(
                BigInt::from(2)
            )))
        );
        assert_eq!(evaluate_matrix_expression("A +", &environment, 2), None);
        assert_eq!(evaluate_matrix_expression("Q", &environment, 2), None);
    }

    #[test]
    fn lazy_cartesian_product_is_bounded() {
        let values: Vec<BigRational> = (0..7)
            .map(|value| BigRational::from_integer(BigInt::from(value)))
            .collect();
        assert_eq!(cartesian_product_lazy(&values, 0).count(), 1);
        assert_eq!(cartesian_product_lazy(&values, 2).count(), 49);
        let empty: Vec<BigRational> = Vec::new();
        assert_eq!(cartesian_product_lazy(&empty, 3).count(), 0);
        let capped: Vec<Vec<BigRational>> = cartesian_product_lazy(&values, 12)
            .take(MAX_BOUNDARY_COMBINATIONS)
            .collect();
        assert_eq!(capped.len(), MAX_BOUNDARY_COMBINATIONS);
        // The last coordinate varies fastest (mixed-radix odometer order).
        assert_eq!(capped[1][11], BigRational::from_integer(BigInt::from(1)));
        assert_eq!(capped[7][11], BigRational::from_integer(BigInt::from(0)));
        assert_eq!(capped[7][10], BigRational::from_integer(BigInt::from(1)));
    }

    #[test]
    fn scalar_search_caps_boundary_arity() {
        let variables: Vec<&str> = ["a", "b", "c", "d", "e", "f", "g"]
            .into_iter()
            .take(MAX_SCALAR_SEARCH_VARIABLES + 1)
            .collect();
        let sum = variables.join(" + ");
        let conjecture = format!("{sum} == {sum}");
        let result = attack(&conjecture, SearchDomain::Integers);
        assert!(
            result
                .limitations
                .iter()
                .any(|limitation| limitation.contains("Boundary combination search skipped")),
            "{:?}",
            result.limitations
        );
    }

    #[test]
    fn matrix_expression_parser_is_bounded() {
        let environment = BTreeMap::from([("A".to_owned(), small_matrix(&[&[1, 0], &[0, 1]]))]);
        let long = vec!["A"; MAX_MATRIX_EXPRESSION_TOKENS]
            .join(" + ")
            .to_owned();
        assert_eq!(evaluate_matrix_expression(&long, &environment, 2), None);
        let deep = format!(
            "{}A{}",
            "(".repeat(MAX_MATRIX_EXPRESSION_DEPTH + 1),
            ")".repeat(MAX_MATRIX_EXPRESSION_DEPTH + 1)
        );
        assert_eq!(evaluate_matrix_expression(&deep, &environment, 2), None);
        assert_eq!(
            evaluate_matrix_expression("((A))", &environment, 2),
            Some(MatrixValue::Matrix(environment["A"].clone()))
        );
        // Single-pass relation split handles the one-character `=` form.
        assert_eq!(
            split_relation("x=y"),
            Some(("x".to_owned(), RelationOp::Eq, "y".to_owned()))
        );
        let wide = format!("{} == 1", "x".repeat(10_000));
        assert_eq!(
            split_relation(&wide),
            Some(("x".repeat(10_000), RelationOp::Eq, "1".to_owned()))
        );
    }

    #[test]
    fn matrix_clause_evaluation() {
        let matrices = BTreeMap::from([("A".to_owned(), small_matrix(&[&[1, 2], &[3, 4]]))]);
        assert_eq!(
            evaluate_matrix_clause("invertible", &matrices).outcome,
            ClauseOutcome::True
        );
        assert_eq!(
            evaluate_matrix_clause("symmetric", &matrices).outcome,
            ClauseOutcome::False
        );
        assert_eq!(
            evaluate_matrix_clause("det(A) == -2", &matrices).outcome,
            ClauseOutcome::True
        );
        assert_eq!(
            evaluate_matrix_clause("trace(A) == 5", &matrices).outcome,
            ClauseOutcome::True
        );
        let singular = BTreeMap::from([("A".to_owned(), small_matrix(&[&[1, 2], &[2, 4]]))]);
        assert_eq!(
            evaluate_matrix_clause("singular", &singular).outcome,
            ClauseOutcome::True
        );
        assert_eq!(
            evaluate_matrix_clause("invertible", &singular).outcome,
            ClauseOutcome::False
        );
    }

    #[test]
    fn graph_invariants_and_clauses() {
        let triangle = cycle_graph(3);
        let invariants = graph_invariants(&triangle);
        assert_eq!(invariants.order, 3);
        assert_eq!(invariants.size, 3);
        assert!(invariants.connected);
        assert!(!invariants.bipartite);
        assert!(!invariants.tree);
        assert!(invariants.eulerian);
        assert_eq!(invariants.chromatic_number, Some(3));
        assert_eq!(invariants.clique_number, Some(3));
        assert_eq!(invariants.diameter, Some(1));
        assert_eq!(
            evaluate_graph_clause("connected", &invariants).outcome,
            ClauseOutcome::True
        );
        assert_eq!(
            evaluate_graph_clause("not bipartite", &invariants).outcome,
            ClauseOutcome::True
        );
        assert_eq!(
            evaluate_graph_clause("n >= 3", &invariants).outcome,
            ClauseOutcome::True
        );
        assert_eq!(
            evaluate_graph_clause("2*delta >= n", &invariants).outcome,
            ClauseOutcome::True
        );
        let path = graph_invariants(&path_graph(4));
        assert!(path.tree);
        assert!(path.bipartite);
        assert!(!path.eulerian);
        assert_eq!(path.diameter, Some(3));
    }

    #[test]
    fn graph_witness_minimization_reaches_a_core() {
        // Connected graphs with n >= 3 and m < n are exactly trees with at
        // least 3 vertices; the core witness is P3.
        let result = attack("if connected and n >= 3 then m >= n", SearchDomain::Graph);
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        let witness = result.minimal_counterexample.unwrap();
        match witness.assignment {
            WitnessPayload::Graph(graph) => {
                assert_eq!(graph.node_count(), 3);
                assert_eq!(graph.edge_count(), 2);
                let invariants = graph_invariants(&graph);
                assert!(invariants.connected);
                assert!(invariants.tree);
            }
            other => panic!("unexpected payload {other:?}"),
        }
    }

    #[test]
    fn matrix_witness_minimization_zeroes_and_shrinks_dimension() {
        let result = attack("A == I", SearchDomain::Matrix);
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        let witness = result.minimal_counterexample.unwrap();
        match witness.assignment {
            WitnessPayload::Matrices(matrices) => {
                let matrix = &matrices["A"];
                assert_eq!(matrix.len(), 1);
                assert_eq!(matrix[0], vec![BigRational::zero()]);
            }
            other => panic!("unexpected payload {other:?}"),
        }
    }

    #[test]
    fn degenerate_boundary_families_are_present() {
        let names: Vec<String> = boundary_graphs()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        for expected in ["empty_K0", "trivial_K1", "disconnected_2K2", "edgeless_E3"] {
            assert!(names.iter().any(|name| name == expected), "{names:?}");
        }
        assert!(names.iter().any(|name| name.starts_with("complete_K")));
        let matrices = boundary_matrices_3x3();
        assert!(matrices.len() >= 8);
        for (_, matrix) in &matrices {
            assert_eq!(linalg::rows(matrix), 3);
            assert_eq!(linalg::cols(matrix), 3);
        }
        let zero = matrices
            .iter()
            .find(|(name, _)| name == "zero_3x3")
            .unwrap();
        assert!(linalg::is_zero(&zero.1));
        let identity = matrices
            .iter()
            .find(|(name, _)| name == "identity_3x3")
            .unwrap();
        assert_eq!(identity.1, linalg::identity(3));
        let rank_one = matrices
            .iter()
            .find(|(name, _)| name == "rank1_3x3")
            .unwrap();
        assert_eq!(linalg::rank(&rank_one.1), 1);
    }

    #[test]
    fn verdict_labels_are_explicit() {
        assert_eq!(
            CounterexampleVerdict::CounterexampleFound.as_str(),
            "COUNTEREXAMPLE_FOUND"
        );
        assert_eq!(
            CounterexampleVerdict::NoCounterexampleWithinBounds.as_str(),
            "NO_COUNTEREXAMPLE_WITHIN_BOUNDS"
        );
        assert_eq!(
            CounterexampleVerdict::SymbolicallyVerified.as_str(),
            "SYMBOLICALLY_VERIFIED"
        );
        assert_eq!(CounterexampleVerdict::Inconclusive.as_str(), "INCONCLUSIVE");
        assert_eq!(
            CounterexampleVerdict::CounterexampleFound.verification_status(),
            VerificationStatus::Refuted
        );
        assert_eq!(
            CounterexampleVerdict::SymbolicallyVerified.verification_status(),
            VerificationStatus::Candidate
        );
        assert_eq!(
            CounterexampleVerdict::NoCounterexampleWithinBounds.verification_status(),
            VerificationStatus::Experimental
        );
        assert_eq!(
            CounterexampleVerdict::Inconclusive.verification_status(),
            VerificationStatus::Inconclusive
        );
    }

    #[test]
    fn undefined_points_are_not_refutations() {
        let result = attack("x/x == 1", SearchDomain::Reals);
        assert_ne!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        assert!(result.undetermined_instances > 0);
        assert!(
            result
                .limitations
                .iter()
                .any(|text| text.contains("undefined"))
        );
    }

    #[test]
    fn assumptions_extend_premises() {
        let mut input = AttackInput::new("n > 0", SearchDomain::Integers);
        input.assumptions = vec!["n < 0".to_owned()];
        let result = attack_conjecture(&input);
        // The assumption is an extra premise: (n < 0) => (n > 0) is false.
        assert_eq!(result.verdict, CounterexampleVerdict::CounterexampleFound);
        assert!(result.refuted);
        let witness = result.minimal_counterexample.unwrap();
        assert_eq!(
            witness.assignment,
            WitnessPayload::Scalar(BTreeMap::from([(
                "n".to_owned(),
                BigRational::from_integer(BigInt::from(-1))
            )]))
        );
    }

    #[test]
    fn restrictions_are_ranked_by_retention() {
        let result = attack("x^2 >= x", SearchDomain::Reals);
        assert!(!result.suggested_restrictions.is_empty());
        assert!(
            result
                .suggested_restrictions
                .iter()
                .any(|suggestion| suggestion.condition == "x >= 1")
        );
        for pair in result.suggested_restrictions.windows(2) {
            assert!(pair[0].retention >= pair[1].retention);
        }
        assert!(result.suggested_restrictions.iter().all(|suggestion| {
            suggestion.eliminated_counterexamples == suggestion.total_counterexamples
        }));
    }

    #[test]
    fn graph_boundary_family_is_exhaustive_and_finite() {
        assert_eq!(all_graphs(0).len(), 1);
        assert_eq!(all_graphs(2).len(), 2);
        assert_eq!(all_graphs(3).len(), 8);
        assert!(all_graphs(7).is_empty());
        assert!(boundary_graphs().len() >= 20);
    }

    #[test]
    fn witness_minimality_is_ordered_lexicographically() {
        let small = WitnessPayload::Scalar(BTreeMap::from([("x".to_owned(), BigRational::one())]))
            .minimality_key();
        let large = WitnessPayload::Scalar(BTreeMap::from([(
            "x".to_owned(),
            BigRational::from_integer(BigInt::from(10)),
        )]))
        .minimality_key();
        assert!(small < large);
        let fraction = WitnessPayload::Scalar(BTreeMap::from([(
            "x".to_owned(),
            BigRational::new(BigInt::one(), BigInt::from(2)),
        )]))
        .minimality_key();
        assert!(small < fraction);
    }
}
