//! Module C: invariant discovery.
//!
//! Discovers exact and empirical invariants across discrete transition and
//! recurrence systems (rational linear nullspace, exact degree-2/3
//! polynomial monomial nullspace with a trajectory Vandermonde fallback,
//! modular congruences), matrices, graphs, and
//! algebraic expressions. Candidates are validated symbolically and probed on
//! bounded counterexamples, holding conditions are inferred, and Lean-4-ready
//! statement skeletons are emitted tagged strictly `CANDIDATE` or
//! `EXPERIMENTAL` (never `VERIFIED`).

use std::collections::{BTreeMap, BTreeSet};

use mathmind_core::MathMindError;
use mathmind_core::VerificationStatus;
use mathmind_core::expr::{BinaryOp, Expr, split_equation};
use mathmind_core::schemas::{
    AnalyzeStructureInput, CandidateResult, DiscoverInvariantsInput, EvidenceItem,
    InvariantSystemType, JsonMap, ScalarValue, SuggestedOperation,
};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};
use serde_json::{Value, json};

use crate::graph::Graph;
use crate::linalg::{self, Matrix};
use crate::polynomial::Poly;
use crate::structure::{
    ParsedStructure, StructureResult, canonical_expression, compute_variable_symmetries,
    parse_and_analyze, parse_scalar_json, rational_entries,
};
use crate::support::{
    candidate_id, clear_rational_denominators, expr_symbols, json_map, recurrence_calls,
    structural_fingerprint, substitute_many, substitute_symbols, subtract,
};

/// Candidates, evidence, explanations, status, and metadata from one branch.
pub type DiscoveryBundle = (
    Vec<CandidateResult>,
    Vec<EvidenceItem>,
    Vec<String>,
    VerificationStatus,
    BTreeMap<String, Value>,
);

/// Number of trajectory steps simulated for invariant probes.
pub const TRAJECTORY_STEPS: usize = 12;
/// Maximum number of monomials in the polynomial ansatz.
pub const MAX_ANSATZ_MONOMIALS: usize = 64;
/// Maximum number of entries in the exact linear-ansatz matrix
/// (`monomials x variables`); wider systems fall back to trajectory rows.
pub const MAX_LINEAR_ANSATZ_ENTRIES: usize = 200_000;
/// Largest graph order for which spectral (Jacobi) and determinant-based
/// invariants are computed; larger graphs would allocate an `n x n` exact
/// Laplacian and run cubic work.
pub const MAX_SPECTRAL_GRAPH_NODES: usize = 128;

/// Result returned by invariant discovery.
#[derive(Clone, Debug, PartialEq)]
pub struct InvariantDiscoveryResult {
    /// System type that was analyzed.
    pub system_type: String,
    /// Invariant candidates, ranked by score.
    pub candidates: Vec<CandidateResult>,
    /// Supporting evidence.
    pub evidence: Vec<EvidenceItem>,
    /// Mathematical explanations.
    pub mathematical_explanations: Vec<String>,
    /// Aggregate verification status.
    pub verification_status: VerificationStatus,
    /// Known limitations.
    pub known_limitations: Vec<String>,
    /// Recommended follow-up operations.
    pub suggested_next_operations: Vec<SuggestedOperation>,
    /// System metadata.
    pub metadata: BTreeMap<String, Value>,
}

fn scalar_expr(value: &ScalarValue) -> Result<Expr, MathMindError> {
    match value {
        ScalarValue::Integer(integer) => Ok(Expr::int(*integer)),
        ScalarValue::Float(float) => crate::support::parse_decimal_rational(&float.to_string())
            .map(Expr::Number)
            .ok_or_else(|| {
                MathMindError::unsupported_notation(format!(
                    "Non-finite numeric entry {float} is not supported"
                ))
            }),
        ScalarValue::Text(text) => text.parse(),
    }
}

fn expr_to_json_scalar(expr: &Expr) -> Value {
    match expr {
        Expr::Number(value) if value.is_integer() => {
            let integer = value.to_integer();
            match integer.to_i64() {
                Some(number) => json!(number),
                None => json!(integer.to_string()),
            }
        }
        Expr::Number(value) => json!(value.to_string()),
        other => json!(other.to_string()),
    }
}

fn is_prime(value: i64) -> bool {
    if value < 2 {
        return false;
    }
    let value = value as u64;
    let mut divisor = 2u64;
    while u128::from(divisor) * u128::from(divisor) <= u128::from(value) {
        if value % divisor == 0 {
            return false;
        }
        divisor += 1;
    }
    true
}

fn combinations_with_replacement(items: &[String], degree: usize) -> Vec<Vec<String>> {
    if degree == 0 {
        return vec![Vec::new()];
    }
    if items.is_empty() {
        return Vec::new();
    }
    let mut result = Vec::new();
    for (index, item) in items.iter().enumerate() {
        for mut rest in combinations_with_replacement(&items[index..], degree - 1) {
            rest.insert(0, item.clone());
            result.push(rest);
        }
    }
    result
}

fn monomial_basis(vars: &[String], max_degree: u8) -> Vec<Expr> {
    let mut basis = Vec::new();
    for degree in 1..=max_degree {
        for combination in combinations_with_replacement(vars, usize::from(degree)) {
            let mut monomial = Expr::int(1);
            for variable in &combination {
                monomial = Expr::binary(BinaryOp::Mul, monomial, Expr::symbol(variable.clone()))
                    .simplify();
            }
            basis.push(monomial);
            if basis.len() >= MAX_ANSATZ_MONOMIALS {
                return basis;
            }
        }
    }
    basis
}

/// Exact polynomial-invariant coefficient vectors over `basis`.
///
/// For a candidate `Q(x) = sum_i c_i m_i(x)` whose `m_i` are the monomial
/// basis, `Q(Tx) - Q(x)` is a polynomial whose monomial coefficients are
/// linear forms in `c`. Solving that coefficient system over the
/// rationals yields invariants that hold *symbolically for every state*
/// — strictly stronger than the trajectory (Vandermonde) ansatz, which
/// only samples states. Returns `None` (caller falls back) when a
/// transition is not a polynomial in the state variables, a basis entry
/// is not a single monomial, composition exceeds the polynomial term
/// cap, or the equation system exceeds the entry budget.
/// The returned count is the number of scalar equations solved.
fn exact_polynomial_invariant_vectors(
    var_names: &[String],
    transition_map: &BTreeMap<String, Expr>,
    basis: &[Expr],
) -> Option<(Vec<Vec<BigRational>>, usize)> {
    let mut transition_polys: Vec<Poly> = Vec::with_capacity(var_names.len());
    for name in var_names {
        transition_polys.push(Poly::from_expr(&transition_map[name], var_names)?);
    }
    let mut diffs: Vec<Poly> = Vec::with_capacity(basis.len());
    for monomial in basis {
        let basis_poly = Poly::from_expr(monomial, var_names)?;
        // The basis is monomials by construction; refuse anything else
        // rather than composing a sum incorrectly.
        if basis_poly.len() != 1 {
            return None;
        }
        let mut composed = Poly::constant(BigRational::one(), var_names);
        for (exponents, _) in basis_poly.terms() {
            for (position, &exponent) in exponents.iter().enumerate() {
                for _ in 0..exponent {
                    composed = composed.mul(&transition_polys[position])?;
                }
            }
        }
        diffs.push(composed.sub(&basis_poly));
    }
    let mut monomial_index: BTreeMap<Vec<u32>, usize> = BTreeMap::new();
    for diff in &diffs {
        for (exponents, _) in diff.terms() {
            let next = monomial_index.len();
            monomial_index.entry(exponents.to_vec()).or_insert(next);
        }
    }
    let equation_count = monomial_index.len();
    if equation_count.saturating_mul(basis.len()) > MAX_LINEAR_ANSATZ_ENTRIES {
        return None;
    }
    if equation_count == 0 {
        // Identity transition: every basis monomial is invariant.
        let vectors = (0..basis.len())
            .map(|index| {
                let mut vector = vec![BigRational::zero(); basis.len()];
                vector[index] = BigRational::one();
                vector
            })
            .collect();
        return Some((vectors, 0));
    }
    let mut matrix = vec![vec![BigRational::zero(); basis.len()]; equation_count];
    for (column, diff) in diffs.iter().enumerate() {
        for (exponents, coefficient) in diff.terms() {
            matrix[monomial_index[exponents]][column] = coefficient.clone();
        }
    }
    Some((linalg::nullspace(&matrix), equation_count))
}

fn expression_is_zero(expr: &Expr) -> bool {
    match expr {
        Expr::Number(value) => value.is_zero(),
        _ => Poly::from_expr_auto(expr).is_some_and(|poly| poly.is_zero()),
    }
}

fn infer_holding_conditions(
    transition_map: &BTreeMap<String, Expr>,
    vars: &[String],
    invariant: &Expr,
) -> Vec<String> {
    let mut conditions = vec!["step >= 0".to_owned()];
    let mut sources: Vec<&Expr> = transition_map.values().collect();
    sources.push(invariant);
    for expr in sources {
        collect_denominators(expr, vars, &mut conditions);
    }
    let mut seen = BTreeSet::new();
    conditions.retain(|condition| seen.insert(condition.clone()));
    conditions
}

fn collect_denominators(expr: &Expr, vars: &[String], conditions: &mut Vec<String>) {
    match expr {
        Expr::Binary {
            op: BinaryOp::Div,
            lhs,
            rhs,
        } => {
            let symbols = expr_symbols(rhs);
            if vars.iter().any(|variable| symbols.contains(variable)) {
                conditions.push(format!("{rhs} != 0"));
            }
            collect_denominators(lhs, vars, conditions);
            collect_denominators(rhs, vars, conditions);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_denominators(lhs, vars, conditions);
            collect_denominators(rhs, vars, conditions);
        }
        Expr::Unary { operand, .. } => collect_denominators(operand, vars, conditions),
        Expr::Call { args, .. } => {
            for arg in args {
                collect_denominators(arg, vars, conditions);
            }
        }
        Expr::Number(_) | Expr::Symbol(_) => {}
    }
}

fn lean_invariant_skeleton(
    name: &str,
    vars: &[String],
    invariant: &Expr,
    transition_map: &BTreeMap<String, Expr>,
    modulus: Option<i64>,
) -> String {
    let params = vars
        .iter()
        .map(|variable| format!("({variable} : Int)"))
        .collect::<Vec<_>>()
        .join(" ");
    let next_invariant = substitute_symbols(invariant, transition_map);
    match modulus {
        Some(modulus) => format!(
            "theorem {name} {params} : ({next_invariant}) % {modulus} = ({invariant}) % {modulus}"
        ),
        None => format!("theorem {name} {params} : ({next_invariant}) = ({invariant})"),
    }
}

fn map_state_to_point(state: &BTreeMap<String, Expr>) -> Option<BTreeMap<String, BigRational>> {
    state
        .iter()
        .map(|(name, value)| value.evaluate().ok().map(|value| (name.clone(), value)))
        .collect()
}

fn simulate_trajectory(
    vars: &[String],
    transition_map: &BTreeMap<String, Expr>,
    start: &BTreeMap<String, Expr>,
    steps: usize,
) -> Vec<BTreeMap<String, Expr>> {
    let mut trajectory = vec![start.clone()];
    let mut current = start.clone();
    for _ in 0..steps {
        let mut next = BTreeMap::new();
        for variable in vars {
            let Some(transition) = transition_map.get(variable) else {
                return trajectory;
            };
            let substituted = substitute_symbols(transition, &current);
            let value = match substituted.evaluate() {
                Ok(value) => {
                    if value.numer().bits() > 2048 || value.denom().bits() > 2048 {
                        return trajectory;
                    }
                    Expr::Number(value)
                }
                Err(_) => substituted.simplify(),
            };
            next.insert(variable.clone(), value);
        }
        trajectory.push(next.clone());
        current = next;
    }
    trajectory
}

// ---------------------------------------------------------------------------
// Recurrence -> transition conversion
// ---------------------------------------------------------------------------

fn indexed_call(func: &str, index: &str, offset: i64) -> Expr {
    let argument = match offset.cmp(&0) {
        std::cmp::Ordering::Equal => Expr::symbol(index),
        std::cmp::Ordering::Greater => {
            Expr::binary(BinaryOp::Add, Expr::symbol(index), Expr::int(offset))
        }
        std::cmp::Ordering::Less => {
            Expr::binary(BinaryOp::Sub, Expr::symbol(index), Expr::int(-offset))
        }
    };
    Expr::call(func, vec![argument])
}

/// Convert a scalar recurrence equation into state-space transitions.
pub fn recurrence_expr_to_transitions(
    expression: &str,
    initial_state: &JsonMap,
) -> Result<(BTreeMap<String, String>, JsonMap), MathMindError> {
    let (lhs_text, rhs_text) = split_equation(expression)?;
    let Some(rhs_text) = rhs_text else {
        return Err(MathMindError::unsupported_notation(
            "Recurrence expression must be an equation such as 'a(n+2) = a(n+1) + a(n)'",
        ));
    };
    let lhs: Expr = lhs_text.parse()?;
    let rhs: Expr = rhs_text.parse()?;
    let calls = recurrence_calls(expression);
    let Some(first) = calls.first() else {
        return Err(MathMindError::unsupported_notation(
            "Recurrence expression must contain indexed terms such as a(n+1) and a(n)",
        ));
    };
    let func = first.func.clone();
    let index = first.index_var.clone();
    let mut offsets: Vec<i64> = calls
        .iter()
        .filter(|call| call.func == func && call.index_var == index)
        .map(|call| call.offset)
        .collect();
    offsets.sort_unstable();
    offsets.dedup();
    if offsets.len() < 2 {
        return Err(MathMindError::unsupported_notation(
            "Recurrence must relate at least two time steps",
        ));
    }
    let min_offset = offsets[0];
    let max_offset = offsets[offsets.len() - 1];
    let span = max_offset
        .checked_sub(min_offset)
        .ok_or_else(|| MathMindError::unsupported_notation("Recurrence order is out of range"))?;
    let order = usize::try_from(span)
        .map_err(|_| MathMindError::unsupported_notation("Recurrence order is out of range"))?;
    if order == 0 || order > 20 {
        return Err(MathMindError::unsupported_notation(format!(
            "Recurrence order {order} is outside the supported range 1..=20"
        )));
    }
    let state_vars: Vec<String> = (0..order).map(|k| format!("{func}_{k}")).collect();
    let lead_symbol = format!("__rec_lead_{func}");

    let residual = Expr::binary(BinaryOp::Sub, lhs, rhs).expand();
    let mut mapping: Vec<(Expr, Expr)> = Vec::new();
    for offset in min_offset..=max_offset {
        let atom = indexed_call(&func, &index, offset);
        if offset == max_offset {
            mapping.push((atom, Expr::symbol(lead_symbol.clone())));
        } else {
            let position = usize::try_from(offset - min_offset).unwrap_or(0);
            mapping.push((atom, Expr::symbol(state_vars[position].clone())));
        }
    }
    let substituted = substitute_many(&residual, &mapping);
    let mut symbols: Vec<String> = state_vars.clone();
    symbols.push(lead_symbol.clone());
    let poly = Poly::from_expr(&substituted, &symbols).ok_or_else(|| {
        MathMindError::unsupported_notation(
            "Recurrence residual is not polynomial in its shifted terms",
        )
    })?;
    // Require at most degree one in the lead symbol.
    for (exponents, _) in poly.terms() {
        if exponents[order] > 1 {
            return Err(MathMindError::unsupported_notation(
                "Recurrence is multi-branch (non-deterministic), so it cannot be represented \
                 as a single transition map without changing the system",
            ));
        }
    }
    let mut lead_exponents = vec![0u32; order + 1];
    lead_exponents[order] = 1;
    let lead_coefficient = poly.coefficient(&lead_exponents);
    if lead_coefficient.is_zero() {
        return Err(MathMindError::unsupported_notation(
            "Could not solve recurrence for the highest shift term",
        ));
    }
    // lead * A + B = 0  =>  lead = -B / A.
    let mut lead_term = Poly::zero(&symbols);
    {
        let lead_variable = Poly::variable(&lead_symbol, &symbols).ok_or_else(|| {
            MathMindError::unsupported_notation("Could not build the recurrence lead symbol")
        })?;
        let term = Poly::constant(lead_coefficient.clone(), &symbols)
            .mul(&lead_variable)
            .ok_or_else(|| {
                MathMindError::unsupported_notation("Recurrence polynomial degree bound exceeded")
            })?;
        lead_term = lead_term.add(&term);
    }
    let rest = poly.sub(&lead_term);
    let next_expr = rest
        .scale(&(-BigRational::one() / lead_coefficient))
        .to_expr();

    let mut transitions: BTreeMap<String, String> = BTreeMap::new();
    for position in 0..order.saturating_sub(1) {
        transitions.insert(
            state_vars[position].clone(),
            state_vars[position + 1].clone(),
        );
    }
    transitions.insert(state_vars[order - 1].clone(), next_expr.to_string());

    let mut mapped_init: JsonMap = BTreeMap::new();
    let mut missing: Vec<String> = Vec::new();
    for (position, state_var) in state_vars.iter().enumerate() {
        let index_value = min_offset + position as i64;
        let mut found: Option<Expr> = None;
        for key in [
            state_var.clone(),
            format!("{func}({index_value})"),
            index_value.to_string(),
        ] {
            if let Some(raw) = initial_state.get(&key) {
                found = Some(parse_scalar_json(raw)?);
                break;
            }
        }
        match found {
            Some(value) => {
                mapped_init.insert(state_var.clone(), expr_to_json_scalar(&value));
            }
            None => missing.push(format!("{func}({index_value})")),
        }
    }
    if !missing.is_empty() {
        if initial_state.is_empty() {
            for state_var in &state_vars {
                mapped_init.insert(state_var.clone(), json!(state_var));
            }
        } else if mapped_init.is_empty() {
            return Err(MathMindError::unsupported_notation(format!(
                "Initial conditions do not match the recurrence state window: expected \
                 {func}({min_offset}) ... {func}({}), got {:?}",
                max_offset - 1,
                initial_state.keys().collect::<Vec<_>>()
            )));
        } else {
            return Err(MathMindError::unsupported_notation(format!(
                "Initial conditions incomplete for the recurrence state window: missing {}",
                missing.join(", ")
            )));
        }
    }
    Ok((transitions, mapped_init))
}

// ---------------------------------------------------------------------------
// Candidate collection
// ---------------------------------------------------------------------------

struct Collector<'a> {
    system_type: &'a str,
    candidates: Vec<CandidateResult>,
    evidence: Vec<EvidenceItem>,
    seen: BTreeSet<String>,
}

impl<'a> Collector<'a> {
    fn new(system_type: &'a str) -> Self {
        Self {
            system_type,
            candidates: Vec::new(),
            evidence: Vec::new(),
            seen: BTreeSet::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        title: &str,
        invariant: &Expr,
        invariant_text: &str,
        status: VerificationStatus,
        score: f64,
        holding: Vec<String>,
        lean: String,
        metadata: BTreeMap<String, Value>,
    ) {
        let canonical = if status == VerificationStatus::Experimental {
            invariant_text.to_owned()
        } else {
            canonical_expression(invariant)
        };
        if !self.seen.insert(canonical.clone()) {
            return;
        }
        let fingerprint = structural_fingerprint(invariant_text, self.system_type);
        let mut metadata = metadata;
        metadata.insert("structural_fingerprint".to_owned(), json!(fingerprint));
        self.candidates.push(CandidateResult {
            id: candidate_id(&fingerprint, title),
            title: title.to_owned(),
            domain: self.system_type.to_owned(),
            expression: invariant_text.to_owned(),
            canonical_form: canonical,
            score,
            verification_status: status,
            holding_conditions: holding,
            formalizable_lean: Some(lean),
            metadata,
        });
    }

    fn evidence(
        &mut self,
        kind: &str,
        description: String,
        symbolic_check: Option<bool>,
        trials: Option<u64>,
        counterexample: Option<JsonMap>,
        data: BTreeMap<String, Value>,
    ) {
        self.evidence.push(EvidenceItem {
            kind: kind.to_owned(),
            description,
            symbolic_check,
            numerical_trials: trials,
            counterexample,
            data,
        });
    }
}

// ---------------------------------------------------------------------------
// Monotone / Lyapunov quantities
// ---------------------------------------------------------------------------

/// Maximum number of state variables considered by the monotone-quantity
/// search (the quadratic ansatz has `n(n+1)/2` monomials).
pub const MAX_LYAPUNOV_VARIABLES: usize = 6;

/// Maximum number of monotone/Lyapunov candidates emitted per system.
const MAX_LYAPUNOV_CANDIDATES: usize = 10;

fn quadratic_monomials(variables: &[String]) -> Vec<Expr> {
    let mut basis = Vec::new();
    for (index, variable) in variables.iter().enumerate() {
        let symbol = Expr::symbol(variable.clone());
        basis.push(Expr::binary(BinaryOp::Mul, symbol.clone(), symbol).simplify());
        for other in &variables[index + 1..] {
            basis.push(
                Expr::binary(
                    BinaryOp::Mul,
                    Expr::symbol(variable.clone()),
                    Expr::symbol(other.clone()),
                )
                .simplify(),
            );
        }
    }
    basis
}

fn quantity_from_coefficients(coefficients: &[BigRational], basis: &[Expr]) -> Expr {
    let mut total = Expr::int(0);
    for (coefficient, monomial) in coefficients.iter().zip(basis) {
        if coefficient.is_zero() {
            continue;
        }
        total = Expr::binary(
            BinaryOp::Add,
            total,
            Expr::binary(
                BinaryOp::Mul,
                Expr::Number(coefficient.clone()),
                monomial.clone(),
            ),
        )
        .simplify();
    }
    total
}

/// Deterministic coefficient vectors for linear/quadratic candidate quantities.
fn quantity_candidates(variable_count: usize, degree: usize) -> Vec<Vec<BigRational>> {
    let basis_len = if degree == 1 {
        variable_count
    } else {
        variable_count
            .saturating_mul(variable_count + 1)
            .div_ceil(2)
    };
    if basis_len == 0 {
        return Vec::new();
    }
    let one = BigRational::one();
    let zero = BigRational::zero();
    let unit = |index: usize| {
        let mut vector = vec![zero.clone(); basis_len];
        vector[index] = one.clone();
        vector
    };
    let mut candidates: Vec<Vec<BigRational>> = (0..basis_len).map(unit).collect();
    candidates.push(vec![one.clone(); basis_len]);
    if degree == 1 {
        for i in 0..variable_count {
            for j in i + 1..variable_count {
                let mut sum = vec![zero.clone(); basis_len];
                sum[i] = one.clone();
                sum[j] = one.clone();
                candidates.push(sum);
                let mut difference = vec![zero.clone(); basis_len];
                difference[i] = one.clone();
                difference[j] = -one.clone();
                candidates.push(difference);
            }
        }
    } else {
        // Sum of squares (the first `n` basis entries are x_i^2).
        let mut squares = vec![zero.clone(); basis_len];
        for value in squares.iter_mut().take(variable_count) {
            *value = one.clone();
        }
        candidates.push(squares);
        // (x_i - x_j)^2 = x_i^2 - 2 x_i x_j + x_j^2.
        let two = BigRational::from_integer(BigInt::from(2));
        let mut offset = variable_count;
        for i in 0..variable_count {
            for j in i + 1..variable_count {
                let mut vector = vec![zero.clone(); basis_len];
                vector[i] = one.clone();
                vector[j] = one.clone();
                vector[offset] = -two.clone();
                offset += 1;
                candidates.push(vector);
            }
        }
    }
    candidates
}

/// Exact sign certificate for a symbolic difference.
///
/// Returns `(holding conditions, certificate kind, globally strict)`. A
/// certificate is only produced when the sign is mathematically justified:
/// a non-zero constant, an even-degree polynomial with one-signed
/// coefficients (global non-strict sign), or a one-signed polynomial on the
/// non-negative orthant.
fn sign_certificate(
    difference: &Expr,
    want_positive: bool,
) -> Option<(Vec<String>, &'static str, bool)> {
    let difference = difference.expand().simplify();
    if let Expr::Number(value) = &difference {
        if value.is_zero() || value.is_positive() != want_positive {
            return None;
        }
        return Some((Vec::new(), "constant", true));
    }
    let poly = Poly::from_expr_auto(&difference)?;
    if poly.is_zero() {
        return None;
    }
    let desired_sign = |coefficient: &BigRational| {
        if want_positive {
            coefficient.is_positive()
        } else {
            coefficient.is_negative()
        }
    };
    if !poly
        .terms()
        .all(|(_, coefficient)| desired_sign(coefficient))
    {
        return None;
    }
    let all_even = poly
        .terms()
        .all(|(exponents, _)| exponents.iter().all(|exponent| exponent % 2 == 0));
    let has_constant = poly
        .terms()
        .any(|(exponents, _)| exponents.iter().all(|exponent| *exponent == 0));
    if all_even {
        return Some((Vec::new(), "global_even_degree", has_constant));
    }
    let conditions = poly
        .vars()
        .iter()
        .map(|variable| format!("{variable} >= 0"))
        .collect();
    Some((conditions, "nonnegative_orthant", false))
}

fn point_satisfies_conditions(
    conditions: &[String],
    point: &BTreeMap<String, BigRational>,
) -> bool {
    conditions.iter().all(|condition| {
        let Some((lhs, op, rhs)) = crate::counterexample::split_relation(condition) else {
            return true;
        };
        let (Ok(lhs), Ok(rhs)) = (lhs.parse::<Expr>(), rhs.parse::<Expr>()) else {
            return true;
        };
        match (
            crate::support::eval_at(&lhs, point),
            crate::support::eval_at(&rhs, point),
        ) {
            (Some(left), Some(right)) => op.evaluate(&left, &right),
            _ => true,
        }
    })
}

/// Detect strictly monotone linear/quadratic quantities (Lyapunov candidates).
///
/// A candidate is `CANDIDATE` only when the symbolic difference has an exact
/// sign certificate; otherwise it is `EXPERIMENTAL` and rests solely on the
/// simulated trajectories. Every accepted candidate was additionally probed
/// against the diverse initial states and survived (a failure discards it).
fn detect_monotone_quantities(
    variable_names: &[String],
    transition_map: &BTreeMap<String, Expr>,
    trajectories: &[Vec<BTreeMap<String, Expr>>],
    collector: &mut Collector<'_>,
) {
    if variable_names.is_empty() || variable_names.len() > MAX_LYAPUNOV_VARIABLES {
        return;
    }
    let mut seen: BTreeSet<Vec<BigRational>> = BTreeSet::new();
    let mut emitted = 0usize;
    for degree in [1usize, 2] {
        let basis = if degree == 1 {
            variable_names
                .iter()
                .map(|name| Expr::symbol(name.clone()))
                .collect()
        } else {
            quadratic_monomials(variable_names)
        };
        for raw in quantity_candidates(variable_names.len(), degree) {
            if emitted >= MAX_LYAPUNOV_CANDIDATES {
                return;
            }
            let normalized = clear_rational_denominators(&raw);
            if !seen.insert(normalized.clone()) {
                continue;
            }
            let quantity = quantity_from_coefficients(&normalized, &basis);
            if expression_is_zero(&quantity) {
                continue;
            }
            // Direction from the primary trajectory: this is the actual
            // system trajectory, so a mixed or flat difference disqualifies
            // the quantity outright.
            let Some(primary) = trajectories.first() else {
                return;
            };
            let mut increasing: Option<bool> = None;
            let mut transitions = 0usize;
            let mut rejected = false;
            for window in primary.windows(2) {
                let (Some(previous), Some(next)) = (
                    map_state_to_point(&window[0]),
                    map_state_to_point(&window[1]),
                ) else {
                    continue;
                };
                let (Some(previous_value), Some(next_value)) = (
                    crate::support::eval_at(&quantity, &previous),
                    crate::support::eval_at(&quantity, &next),
                ) else {
                    continue;
                };
                let difference = next_value - previous_value;
                transitions += 1;
                if difference.is_zero() {
                    rejected = true;
                    break;
                }
                let positive = difference.is_positive();
                match increasing {
                    None => increasing = Some(positive),
                    Some(existing) if existing == positive => {}
                    _ => {
                        rejected = true;
                        break;
                    }
                }
            }
            let Some(increasing) = increasing.filter(|_| !rejected) else {
                continue;
            };
            if transitions < 2 {
                continue;
            }
            let next_quantity = substitute_symbols(&quantity, transition_map);
            let symbolic_difference = subtract(&next_quantity, &quantity).expand().simplify();
            let certificate = sign_certificate(&symbolic_difference, increasing);
            let conditions = certificate
                .as_ref()
                .map(|(conditions, _, _)| conditions.clone())
                .unwrap_or_default();
            // Counterexample probes. A conditional certificate is only
            // responsible for states satisfying its conditions; an
            // uncertified quantity must survive every probe. Deterministic
            // orthant points are added so conditional candidates are still
            // tested on more than the (possibly all-negative) random probes.
            let mut probe_points: Vec<BTreeMap<String, BigRational>> = Vec::new();
            if certificate.is_some() {
                probe_points.push(
                    variable_names
                        .iter()
                        .map(|name| (name.clone(), BigRational::one()))
                        .collect(),
                );
                probe_points.push(
                    variable_names
                        .iter()
                        .enumerate()
                        .map(|(index, name)| {
                            (
                                name.clone(),
                                BigRational::from_integer(BigInt::from(index as i64 + 1)),
                            )
                        })
                        .collect(),
                );
            }
            for trajectory in trajectories.iter().skip(1) {
                for state in trajectory {
                    if let Some(point) = map_state_to_point(state) {
                        probe_points.push(point);
                    }
                }
            }
            let mut probe_failures = 0usize;
            let mut probes = 0usize;
            for point in probe_points {
                if certificate.is_some() && !point_satisfies_conditions(&conditions, &point) {
                    continue;
                }
                let Some(value) = crate::support::eval_at(&quantity, &point) else {
                    continue;
                };
                let next_point: Option<BTreeMap<String, BigRational>> = variable_names
                    .iter()
                    .map(|name| {
                        crate::support::eval_at(&transition_map[name], &point)
                            .map(|entry| (name.clone(), entry))
                    })
                    .collect();
                let Some(next_point) = next_point else {
                    continue;
                };
                let Some(next_value) = crate::support::eval_at(&quantity, &next_point) else {
                    continue;
                };
                probes += 1;
                let difference = next_value - value;
                if difference.is_zero() || difference.is_positive() != increasing {
                    probe_failures += 1;
                    break;
                }
            }
            if probe_failures > 0 {
                continue;
            }
            let certified = certificate.is_some();
            let certificate_kind = certificate
                .as_ref()
                .map(|(_, kind, _)| *kind)
                .unwrap_or("sampled_only");
            let globally_strict = certificate.as_ref().is_some_and(|(_, _, strict)| *strict);
            let direction = if increasing {
                "increasing"
            } else {
                "decreasing"
            };
            let canonical = canonical_expression(&quantity);
            let status = if certified {
                VerificationStatus::Candidate
            } else {
                VerificationStatus::Experimental
            };
            let mut holding = conditions.clone();
            holding.push("step >= 0".to_owned());
            holding.push(format!(
                "sign certificate: {certificate_kind}{}",
                if globally_strict {
                    ""
                } else {
                    "; strictness checked on the sampled trajectory"
                }
            ));
            let parameters = variable_names
                .iter()
                .map(|variable| format!("({variable} : Int)"))
                .collect::<Vec<_>>()
                .join(" ");
            let relation = if increasing { ">" } else { "<" };
            let lean = format!(
                "theorem lyap_{degree}_{emitted} {parameters} : ({next_quantity}) {relation} ({quantity})"
            );
            collector.add(
                &format!("Monotone/Lyapunov quantity (CANDIDATE, degree {degree}, {direction})"),
                &quantity,
                &format!("{canonical} is strictly {direction} under the step map"),
                status,
                if certified { 0.9 } else { 0.6 },
                holding,
                lean,
                json_map([
                    ("kind", json!("monotone_lyapunov")),
                    ("direction", json!(direction)),
                    ("degree", json!(degree)),
                    ("certified", json!(certified)),
                    ("certificate", json!(certificate_kind)),
                    ("globally_strict", json!(globally_strict)),
                    ("counterexample_probes_passed", json!(probes)),
                    (
                        "coefficients",
                        json!(
                            normalized
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                        ),
                    ),
                ]),
            );
            collector.evidence(
                "monotone_lyapunov",
                format!(
                    "Quantity '{canonical}' is strictly {direction} on every sampled transition \
                     ({transitions} steps); certificate={certificate_kind}, probes passed={probes}."
                ),
                Some(certified),
                Some(transitions as u64),
                None,
                json_map([
                    ("direction", json!(direction)),
                    ("certificate", json!(certificate_kind)),
                    ("probes", json!(probes)),
                ]),
            );
            emitted += 1;
        }
    }
}

// ---------------------------------------------------------------------------
// Transition/recurrence invariants
// ---------------------------------------------------------------------------

fn discover_transition_invariants(
    input: &DiscoverInvariantsInput,
) -> Result<DiscoveryBundle, MathMindError> {
    let mut transitions_raw = input.transitions.clone();
    let mut initial_raw = input.initial_state.clone();
    if input.system_type == InvariantSystemType::Recurrence
        && transitions_raw.is_empty()
        && input.expression.is_some()
    {
        let expression = input.expression.as_deref().unwrap_or_default();
        let (transitions, initial) = recurrence_expr_to_transitions(expression, &initial_raw)?;
        transitions_raw = transitions;
        initial_raw = initial;
    }
    if transitions_raw.is_empty() {
        return Err(MathMindError::unsupported_notation(
            "Transition/recurrence invariant discovery requires 'transitions' mapping or \
             recurrence 'expression'",
        ));
    }
    let var_names: Vec<String> = transitions_raw.keys().cloned().collect();
    let mut transition_map: BTreeMap<String, Expr> = BTreeMap::new();
    for name in &var_names {
        let rhs: Expr = transitions_raw[name].parse()?;
        transition_map.insert(name.clone(), rhs);
    }

    // Primary initial state plus deterministic diverse probes.
    let mut primary_state: BTreeMap<String, Expr> = BTreeMap::new();
    for (index, variable) in var_names.iter().enumerate() {
        let value = match initial_raw.get(variable) {
            Some(raw) => parse_scalar_json(raw)?,
            None => Expr::int(index as i64 + 1),
        };
        primary_state.insert(variable.clone(), value);
    }
    let mut probe_states = vec![primary_state.clone()];
    for trial in 0..3i64 {
        let mut state = BTreeMap::new();
        for (index, variable) in var_names.iter().enumerate() {
            let mut value = (trial * 7 + index as i64 * 5 + 3) % 13 - 6;
            if value == 0 {
                value = trial + 2;
            }
            state.insert(variable.clone(), Expr::int(value));
        }
        probe_states.push(state);
    }
    let trajectories: Vec<Vec<BTreeMap<String, Expr>>> = probe_states
        .iter()
        .map(|state| simulate_trajectory(&var_names, &transition_map, state, TRAJECTORY_STEPS))
        .collect();
    let primary_trajectory = &trajectories[0];

    let mut collector = Collector::new(match input.system_type {
        InvariantSystemType::Recurrence => "recurrence",
        InvariantSystemType::Transition => "transition",
        InvariantSystemType::Matrix => "matrix",
        InvariantSystemType::Graph => "graph",
        InvariantSystemType::Algebraic => "algebraic",
    });
    let vars: Vec<Expr> = var_names
        .iter()
        .map(|name| Expr::symbol(name.clone()))
        .collect();

    // 1. Exact linear nullspace: c^T (x_{t+1} - x_t) = 0.
    let deltas: Vec<Expr> = var_names
        .iter()
        .map(|name| {
            Expr::binary(
                BinaryOp::Sub,
                transition_map[name].clone(),
                Expr::symbol(name.clone()),
            )
        })
        .collect();
    let delta_polys: Vec<Option<Poly>> = deltas
        .iter()
        .map(|delta| Poly::from_expr(delta, &var_names))
        .collect();
    let all_polynomial = delta_polys.iter().all(Option::is_some);
    let mut linear_null_vectors: Vec<Vec<BigRational>> = Vec::new();
    let mut exact_linear_ansatz = false;
    let mut ansatz_too_large = false;
    if all_polynomial {
        let polys: Vec<Poly> = delta_polys.into_iter().flatten().collect();
        let mut monomial_index: BTreeMap<Vec<u32>, usize> = BTreeMap::new();
        for poly in &polys {
            for (exponents, _) in poly.terms() {
                let next = monomial_index.len();
                monomial_index.entry(exponents.to_vec()).or_insert(next);
            }
        }
        // The monomial-by-variable matrix can be enormous for wide systems;
        // fall back to trajectory rows when it exceeds the budget.
        if monomial_index.len().saturating_mul(var_names.len()) <= MAX_LINEAR_ANSATZ_ENTRIES {
            exact_linear_ansatz = true;
            if monomial_index.is_empty() {
                // Identity transition: every coordinate is invariant.
                for i in 0..var_names.len() {
                    let mut vector = vec![BigRational::zero(); var_names.len()];
                    vector[i] = BigRational::one();
                    linear_null_vectors.push(vector);
                }
            } else {
                let mut matrix =
                    vec![vec![BigRational::zero(); var_names.len()]; monomial_index.len()];
                for (column, poly) in polys.iter().enumerate() {
                    for (exponents, coefficient) in poly.terms() {
                        let row = monomial_index[exponents];
                        matrix[row][column] = coefficient.clone();
                    }
                }
                linear_null_vectors = linalg::nullspace(&matrix);
            }
        } else {
            ansatz_too_large = true;
        }
    }
    if !exact_linear_ansatz && !ansatz_too_large {
        let mut difference_rows: Vec<Vec<BigRational>> = Vec::new();
        for trajectory in &trajectories {
            for window in trajectory.windows(2) {
                let Some(previous) = map_state_to_point(&window[0]) else {
                    continue;
                };
                let Some(next) = map_state_to_point(&window[1]) else {
                    continue;
                };
                let row: Vec<BigRational> = var_names
                    .iter()
                    .map(|variable| &next[variable] - &previous[variable])
                    .collect();
                difference_rows.push(row);
            }
        }
        if !difference_rows.is_empty() {
            linear_null_vectors = linalg::nullspace(&difference_rows);
        }
    }
    let total_steps: u64 = trajectories
        .iter()
        .map(|trajectory| trajectory.len().saturating_sub(1) as u64)
        .sum();
    for (index, vector) in linear_null_vectors.iter().enumerate() {
        let cleared = clear_rational_denominators(vector);
        let invariant = combine_linear(&cleared, &vars);
        if expression_is_zero(&invariant) {
            continue;
        }
        let next_invariant = substitute_symbols(&invariant, &transition_map);
        let symbolic_difference = subtract(&next_invariant, &invariant).expand().simplify();
        let is_symbolic = expression_is_zero(&symbolic_difference);
        let numerical_values: Vec<String> = primary_trajectory
            .iter()
            .map(|state| canonical_expression(&substitute_symbols(&invariant, state)))
            .collect();
        let numerical_constant = numerical_values
            .iter()
            .all(|value| *value == numerical_values[0]);
        let status = if is_symbolic {
            VerificationStatus::Candidate
        } else {
            VerificationStatus::Experimental
        };
        let holding = infer_holding_conditions(&transition_map, &var_names, &invariant);
        collector.add(
            &format!("Linear invariant #{}", index + 1),
            &invariant,
            &format!("{} = const", canonical_expression(&invariant)),
            status,
            if is_symbolic { 0.95 } else { 0.65 },
            holding,
            lean_invariant_skeleton(
                &format!("inv_linear_{index}"),
                &var_names,
                &invariant,
                &transition_map,
                None,
            ),
            json_map([
                ("kind", json!("linear_nullspace")),
                (
                    "coefficients",
                    json!(cleared.iter().map(ToString::to_string).collect::<Vec<_>>()),
                ),
                ("initial_value", json!(numerical_values.first().cloned())),
            ]),
        );
        collector.evidence(
            "linear_nullspace",
            format!(
                "Linear nullspace invariant '{invariant}': symbolic_check={is_symbolic}, \
                 trajectory_constant={numerical_constant}"
            ),
            Some(is_symbolic),
            Some(total_steps),
            None,
            json_map([
                ("invariant", json!(invariant.to_string())),
                ("initial_value", json!(numerical_values.first().cloned())),
            ]),
        );
    }

    // 2. Degree-2/3 polynomial ansatz. Polynomial transitions use the
    // exact monomial-coefficient nullspace (invariants hold for every
    // state); anything else falls back to the trajectory Vandermonde
    // ansatz, whose survivors are only probe-checked.
    let max_degree = input.max_degree.min(3);
    if max_degree >= 2 && var_names.len() <= 5 {
        let basis = monomial_basis(&var_names, max_degree);
        let exact = exact_polynomial_invariant_vectors(&var_names, &transition_map, &basis);
        let (polynomial_null_vectors, ansatz_kind, ansatz_trials): (
            Vec<Vec<BigRational>>,
            &str,
            u64,
        ) = match &exact {
            Some((vectors, equation_count)) => (
                vectors.clone(),
                "exact_monomial_nullspace",
                *equation_count as u64,
            ),
            None => {
                let mut rows: Vec<Vec<BigRational>> = Vec::new();
                for trajectory in &trajectories {
                    for window in trajectory.windows(2) {
                        let (Some(previous), Some(next)) = (
                            map_state_to_point(&window[0]),
                            map_state_to_point(&window[1]),
                        ) else {
                            continue;
                        };
                        let row: Vec<BigRational> = basis
                            .iter()
                            .map(|monomial| {
                                let at_next = crate::support::eval_at(monomial, &next)
                                    .unwrap_or_else(BigRational::zero);
                                let at_previous = crate::support::eval_at(monomial, &previous)
                                    .unwrap_or_else(BigRational::zero);
                                at_next - at_previous
                            })
                            .collect();
                        rows.push(row);
                    }
                }
                let trials = rows.len() as u64;
                let vectors = if rows.is_empty() {
                    Vec::new()
                } else {
                    linalg::nullspace(&rows)
                };
                (vectors, "vandermonde_polynomial_nullspace", trials)
            }
        };
        let mut degree_count = 0;
        for vector in polynomial_null_vectors.iter().take(16) {
            let cleared = clear_rational_denominators(vector);
            let mut invariant = Expr::int(0);
            for (coefficient, monomial) in cleared.iter().zip(&basis) {
                if coefficient.is_zero() {
                    continue;
                }
                invariant = Expr::binary(
                    BinaryOp::Add,
                    invariant,
                    Expr::binary(
                        BinaryOp::Mul,
                        Expr::Number(coefficient.clone()),
                        monomial.clone(),
                    ),
                )
                .simplify();
            }
            if expression_is_zero(&invariant) {
                continue;
            }
            if let Some(poly) = Poly::from_expr_auto(&invariant) {
                if poly.total_degree() < 2 {
                    continue;
                }
            }
            let next_invariant = substitute_symbols(&invariant, &transition_map);
            let symbolic_difference = subtract(&next_invariant, &invariant).expand().simplify();
            let is_symbolic = expression_is_zero(&symbolic_difference);
            if !is_symbolic {
                // Counterexample probe: reject trajectory-only ansätze.
                let mut counterexample: Option<JsonMap> = None;
                for state in probe_states.iter().skip(1) {
                    let current_value = substitute_symbols(&invariant, state);
                    let next_value = substitute_symbols(&next_invariant, state);
                    let difference = subtract(&next_value, &current_value).expand().simplify();
                    if !expression_is_zero(&difference) {
                        let mut witness = json_map([
                            ("I_curr", json!(canonical_expression(&current_value))),
                            ("I_next", json!(canonical_expression(&next_value))),
                        ]);
                        for (variable, value) in state {
                            witness.insert(variable.clone(), json!(value.to_string()));
                        }
                        counterexample = Some(witness);
                        break;
                    }
                }
                if let Some(witness) = counterexample {
                    collector.evidence(
                        "counterexample",
                        format!(
                            "Polynomial ansatz '{invariant}' held on the primary trajectory but \
                             failed the counterexample probe"
                        ),
                        Some(false),
                        None,
                        Some(witness),
                        BTreeMap::new(),
                    );
                    continue;
                }
            }
            degree_count += 1;
            let status = if is_symbolic {
                VerificationStatus::Candidate
            } else {
                VerificationStatus::Experimental
            };
            let holding = infer_holding_conditions(&transition_map, &var_names, &invariant);
            collector.add(
                &format!("Polynomial invariant (degree <= {max_degree}) #{degree_count}"),
                &invariant,
                &format!("{} = const", canonical_expression(&invariant)),
                status,
                if is_symbolic { 0.92 } else { 0.6 },
                holding,
                lean_invariant_skeleton(
                    &format!("inv_poly_{degree_count}"),
                    &var_names,
                    &invariant,
                    &transition_map,
                    None,
                ),
                json_map([
                    ("kind", json!(ansatz_kind)),
                    ("max_degree", json!(max_degree)),
                    ("basis_size", json!(basis.len())),
                    ("ansatz_equations_or_rows", json!(ansatz_trials)),
                    ("nullity", json!(polynomial_null_vectors.len())),
                ]),
            );
            collector.evidence(
                ansatz_kind,
                format!(
                    "Polynomial ansatz ({ansatz_kind}) degree<={max_degree} invariant \
                     '{invariant}': symbolic_check={is_symbolic}"
                ),
                Some(is_symbolic),
                Some(ansatz_trials),
                None,
                BTreeMap::new(),
            );
        }
    }

    // 2b. Monotone / Lyapunov quantities (linear and quadratic).
    detect_monotone_quantities(&var_names, &transition_map, &trajectories, &mut collector);

    // 3. Modular congruences.
    let moduli: Vec<i64> = match input.modulus {
        Some(modulus) => vec![i64::from(modulus)],
        None => vec![2, 3, 5],
    };
    let mut integer_difference_rows: Vec<Vec<i64>> = Vec::new();
    for trajectory in &trajectories {
        for window in trajectory.windows(2) {
            let mut row = Vec::new();
            let mut valid = true;
            for variable in &var_names {
                let difference = subtract(&window[1][variable], &window[0][variable]).simplify();
                match difference.evaluate() {
                    Ok(value) if value.is_integer() => match value.to_integer().to_i64() {
                        Some(integer) => row.push(integer),
                        None => {
                            valid = false;
                            break;
                        }
                    },
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid && row.len() == var_names.len() {
                integer_difference_rows.push(row);
            }
        }
    }
    if !integer_difference_rows.is_empty() {
        for modulus in moduli {
            if modulus < 2 {
                continue;
            }
            let mut basis_vectors: Vec<Vec<i64>> = if is_prime(modulus) {
                linalg::gf_p_nullspace(&integer_difference_rows, modulus)
            } else {
                let mut found = Vec::new();
                let bound = (modulus - 1).min(4) as usize;
                let width = var_names.len().min(4);
                let mut counters = vec![0usize; width];
                'search: loop {
                    if counters.iter().any(|&value| value != 0) {
                        let mut padded = counters.clone();
                        padded.resize(var_names.len(), 0);
                        if integer_difference_rows.iter().all(|row| {
                            row.iter()
                                .zip(&padded)
                                .map(|(entry, coefficient)| {
                                    i128::from(*entry) * (*coefficient as i128)
                                })
                                .sum::<i128>()
                                .rem_euclid(i128::from(modulus))
                                == 0
                        }) {
                            found.push(padded.iter().map(|&value| value as i64).collect());
                            if found.len() >= 3 {
                                break 'search;
                            }
                        }
                    }
                    let mut position = 0;
                    loop {
                        if position == width {
                            break 'search;
                        }
                        counters[position] += 1;
                        if counters[position] <= bound {
                            break;
                        }
                        counters[position] = 0;
                        position += 1;
                    }
                }
                found
            };
            basis_vectors.truncate(3);
            for (index, vector) in basis_vectors.iter().enumerate() {
                let invariant = var_names.iter().zip(vector).fold(
                    Expr::int(0),
                    |accumulated, (variable, coefficient)| {
                        if *coefficient == 0 {
                            accumulated
                        } else {
                            Expr::binary(
                                BinaryOp::Add,
                                accumulated,
                                Expr::binary(
                                    BinaryOp::Mul,
                                    Expr::int(*coefficient),
                                    Expr::symbol(variable.clone()),
                                ),
                            )
                            .simplify()
                        }
                    },
                );
                if expression_is_zero(&invariant) {
                    continue;
                }
                let next_invariant = substitute_symbols(&invariant, &transition_map);
                let difference = subtract(&next_invariant, &invariant).expand();
                let symbolic_modular = match Poly::from_expr_auto(&difference) {
                    Some(poly) => poly.terms().all(|(_, coefficient)| {
                        coefficient.is_integer()
                            && (coefficient.to_integer() % BigInt::from(modulus)).is_zero()
                    }),
                    None => match difference.evaluate() {
                        Ok(value) if value.is_integer() => {
                            (value.to_integer() % BigInt::from(modulus)).is_zero()
                        }
                        _ => false,
                    },
                };
                let status = if symbolic_modular {
                    VerificationStatus::Candidate
                } else {
                    VerificationStatus::Experimental
                };
                collector.add(
                    &format!(
                        "Modular congruence invariant (mod {modulus}) #{}",
                        index + 1
                    ),
                    &Expr::call("mod", vec![invariant.clone(), Expr::int(modulus)]),
                    &format!(
                        "({}) mod {modulus} = const",
                        canonical_expression(&invariant)
                    ),
                    status,
                    if symbolic_modular { 0.88 } else { 0.58 },
                    var_names
                        .iter()
                        .map(|variable| format!("{variable} in Z"))
                        .collect(),
                    lean_invariant_skeleton(
                        &format!("inv_mod_{modulus}_{index}"),
                        &var_names,
                        &invariant,
                        &transition_map,
                        Some(modulus),
                    ),
                    json_map([
                        ("kind", json!("modular_congruence")),
                        ("modulus", json!(modulus)),
                        ("coefficients", json!(vector)),
                    ]),
                );
                collector.evidence(
                    "modular_congruence",
                    format!(
                        "Modular invariant ({invariant}) mod {modulus}: \
                         symbolic_divisibility={symbolic_modular}"
                    ),
                    Some(symbolic_modular),
                    Some(integer_difference_rows.len() as u64),
                    None,
                    BTreeMap::new(),
                );
            }
        }
    }

    let candidates = collector.candidates;
    let evidence = collector.evidence;
    let mut explanations = Vec::new();
    if ansatz_too_large {
        explanations.push(format!(
            "Exact linear-invariant ansatz skipped: the monomial x variable matrix exceeds \
             {MAX_LINEAR_ANSATZ_ENTRIES} entries."
        ));
    }
    if !candidates.is_empty() {
        explanations.push(format!(
            "Discovered {} invariant candidate(s) over {} state variable(s).",
            candidates.len(),
            var_names.len()
        ));
    } else {
        explanations.push(format!(
            "No polynomial (degree <= {max_degree}) or modular invariants were found in the system."
        ));
    }
    let overall = if candidates
        .iter()
        .any(|candidate| candidate.verification_status == VerificationStatus::Candidate)
    {
        VerificationStatus::Candidate
    } else if candidates.is_empty() {
        VerificationStatus::Inconclusive
    } else {
        VerificationStatus::Experimental
    };
    Ok((
        candidates,
        evidence,
        explanations,
        overall,
        json_map([
            ("state_variables", json!(var_names)),
            ("trajectory_steps_sampled", json!(total_steps)),
        ]),
    ))
}

fn combine_linear(coefficients: &[BigRational], variables: &[Expr]) -> Expr {
    let mut total = Expr::int(0);
    for (coefficient, variable) in coefficients.iter().zip(variables) {
        if coefficient.is_zero() {
            continue;
        }
        total = Expr::binary(
            BinaryOp::Add,
            total,
            Expr::binary(
                BinaryOp::Mul,
                Expr::Number(coefficient.clone()),
                variable.clone(),
            ),
        )
        .simplify();
    }
    total
}

// ---------------------------------------------------------------------------
// Matrix invariants
// ---------------------------------------------------------------------------

fn discover_matrix_invariants(
    input: &DiscoverInvariantsInput,
) -> Result<DiscoveryBundle, MathMindError> {
    let Some(raw_matrix) = &input.matrix else {
        return Err(MathMindError::unsupported_notation(
            "Matrix invariant discovery requires non-empty 2D 'matrix'",
        ));
    };
    if raw_matrix.is_empty() {
        return Err(MathMindError::unsupported_notation(
            "Matrix invariant discovery requires non-empty 2D 'matrix'",
        ));
    }
    let matrix: Vec<Vec<Expr>> = raw_matrix
        .iter()
        .map(|row| row.iter().map(scalar_expr).collect::<Result<_, _>>())
        .collect::<Result<_, _>>()?;
    let rows = matrix.len();
    let cols = matrix.first().map_or(0, Vec::len);
    if cols == 0 {
        return Err(MathMindError::unsupported_notation(
            "Matrix invariant discovery requires non-empty rows",
        ));
    }
    if matrix.iter().any(|row| row.len() != cols) {
        return Err(MathMindError::unsupported_notation(
            "Matrix rows must all have equal length",
        ));
    }
    let rational = rational_entries(&matrix);
    let mut candidates: Vec<CandidateResult> = Vec::new();
    let mut evidence: Vec<EvidenceItem> = Vec::new();

    let mut emit = |title: &str,
                    text: String,
                    score: f64,
                    metadata: BTreeMap<String, Value>,
                    lean: Option<String>| {
        let fingerprint = structural_fingerprint(&text, "matrix");
        let mut metadata = metadata;
        metadata.insert("structural_fingerprint".to_owned(), json!(fingerprint));
        candidates.push(CandidateResult {
            id: candidate_id(&fingerprint, title),
            title: title.to_owned(),
            domain: "matrix".to_owned(),
            expression: text.clone(),
            canonical_form: text,
            score,
            verification_status: VerificationStatus::Candidate,
            holding_conditions: Vec::new(),
            formalizable_lean: lean,
            metadata,
        });
    };

    let frobenius_squared = matrix
        .iter()
        .flatten()
        .fold(Expr::int(0), |accumulated, entry| {
            Expr::binary(
                BinaryOp::Add,
                accumulated,
                Expr::pow(entry.clone(), Expr::int(2)),
            )
            .simplify()
        });
    emit(
        "Frobenius norm squared",
        format!("||A||_F^2 = {}", canonical_expression(&frobenius_squared)),
        0.9,
        json_map([("group", json!("orthogonal"))]),
        None,
    );
    if let Some(rational) = &rational {
        emit(
            "Matrix rank",
            format!("rank(A) = {}", linalg::rank(rational)),
            0.92,
            json_map([("group", json!("equivalence_GL"))]),
            None,
        );
    }
    if rows == cols && rows > 0 {
        let trace = matrix
            .iter()
            .enumerate()
            .fold(Expr::int(0), |accumulated, (index, row)| {
                Expr::binary(BinaryOp::Add, accumulated, row[index].clone()).simplify()
            });
        emit(
            "Matrix trace",
            format!("tr(A) = {}", canonical_expression(&trace)),
            0.96,
            json_map([("group", json!("similarity"))]),
            Some(
                "theorem mat_trace_similarity_inv (A P : Matrix) : trace (P⁻¹ * A * P) = trace A"
                    .to_owned(),
            ),
        );
        if let Some(rational) = &rational {
            if rows <= 6 {
                if let Some(determinant) = linalg::determinant(rational) {
                    emit(
                        "Matrix determinant",
                        format!("det(A) = {determinant}"),
                        0.96,
                        json_map([("group", json!("similarity"))]),
                        Some(
                            "theorem mat_det_similarity_inv (A P : Matrix) : det (P⁻¹ * A * P) = det A"
                                .to_owned(),
                        ),
                    );
                }
                if let Some(coefficients) = linalg::charpoly(rational) {
                    let text = format!(
                        "charpoly(A) = {}",
                        coefficients
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    emit(
                        "Characteristic polynomial",
                        text,
                        0.95,
                        json_map([
                            ("group", json!("similarity")),
                            (
                                "coefficients",
                                json!(
                                    coefficients
                                        .iter()
                                        .map(ToString::to_string)
                                        .collect::<Vec<_>>()
                                ),
                            ),
                        ]),
                        None,
                    );
                    if is_symmetric(rational) {
                        let eigenvalues = linalg::jacobi_eigenvalues(rational);
                        if eigenvalues.len() == rows {
                            let formatted: Vec<String> = eigenvalues
                                .iter()
                                .map(|value| format!("{value:.6}"))
                                .collect();
                            emit(
                                "Eigenvalue spectrum (symmetric, approximate)",
                                format!("spec(A) ≈ {formatted:?}"),
                                0.9,
                                json_map([
                                    ("group", json!("similarity")),
                                    ("eigenvalues", json!(formatted)),
                                    ("exact", json!(false)),
                                ]),
                                None,
                            );
                        }
                    }
                }
            }
        }
    }
    evidence.push(EvidenceItem {
        kind: "matrix_invariants".to_owned(),
        description: format!(
            "Computed {} exact/spectral invariants for {rows}x{cols} matrix",
            candidates.len()
        ),
        symbolic_check: Some(true),
        numerical_trials: None,
        counterexample: None,
        data: json_map([("shape", json!([rows, cols]))]),
    });
    let explanations = vec![format!(
        "Extracted {} matrix invariants for {rows}x{cols} matrix.",
        candidates.len()
    )];
    Ok((
        candidates,
        evidence,
        explanations,
        VerificationStatus::Candidate,
        json_map([("shape", json!([rows, cols]))]),
    ))
}

fn is_symmetric(matrix: &Matrix) -> bool {
    let n = matrix.len();
    n > 0
        && matrix.iter().all(|row| row.len() == n)
        && (0..n).all(|i| (0..n).all(|j| matrix[i][j] == matrix[j][i]))
}

// ---------------------------------------------------------------------------
// Graph invariants
// ---------------------------------------------------------------------------

fn discover_graph_invariants(
    input: &DiscoverInvariantsInput,
) -> Result<DiscoveryBundle, MathMindError> {
    let Some(edges) = &input.edges else {
        return Err(MathMindError::unsupported_notation(
            "Graph invariant discovery requires 'edges' list",
        ));
    };
    let mut graph = Graph::new(false);
    if let Some(Value::Array(nodes)) = input.initial_state.get("nodes") {
        for node in nodes {
            graph.add_node(crate::support::json_label(node));
        }
    }
    for (u, v) in edges {
        graph.add_unweighted_edge(u.to_string(), v.to_string());
    }
    let n = graph.node_count();
    let m = graph.edge_count();
    let degree_sequence = graph.degree_sequence();
    let degree_sum: usize = degree_sequence.iter().sum();
    let components = graph.components().len();
    let cyclomatic = m as i64 - n as i64 + components as i64;
    let bipartite = graph.is_bipartite();

    let mut candidates: Vec<CandidateResult> = Vec::new();
    let mut emit = |title: &str,
                    text: String,
                    score: f64,
                    metadata: BTreeMap<String, Value>,
                    lean: Option<String>| {
        let fingerprint = structural_fingerprint(&text, "graph");
        let mut metadata = metadata;
        metadata.insert("structural_fingerprint".to_owned(), json!(fingerprint));
        candidates.push(CandidateResult {
            id: candidate_id(&fingerprint, title),
            title: title.to_owned(),
            domain: "graph".to_owned(),
            expression: text.clone(),
            canonical_form: text,
            score,
            verification_status: VerificationStatus::Candidate,
            holding_conditions: vec!["Invariant under graph isomorphism".to_owned()],
            formalizable_lean: lean,
            metadata,
        });
    };
    emit(
        "Vertex and edge counts",
        format!("|V| = {n}, |E| = {m}"),
        0.95,
        json_map([("V", json!(n)), ("E", json!(m))]),
        None,
    );
    emit(
        "Handshaking degree-sum parity",
        format!("sum(deg) = {degree_sum} = 2*|E| (mod 2 == 0)"),
        0.96,
        json_map([
            ("degree_sum", json!(degree_sum)),
            ("parity", json!(degree_sum % 2)),
        ]),
        Some("theorem graph_handshaking_parity : (sum_degrees % 2) = 0".to_owned()),
    );
    emit(
        "Connected components",
        format!("c(G) = {components}"),
        0.94,
        json_map([("components", json!(components))]),
        None,
    );
    emit(
        "Cyclomatic number",
        format!("mu(G) = |E| - |V| + c(G) = {cyclomatic}"),
        0.92,
        json_map([("cyclomatic", json!(cyclomatic))]),
        None,
    );
    emit(
        "Bipartiteness",
        format!("is_bipartite = {bipartite}"),
        0.92,
        json_map([("is_bipartite", json!(bipartite))]),
        None,
    );
    emit(
        "Degree sequence",
        format!("deg_seq = {degree_sequence:?}"),
        0.9,
        json_map([("degree_sequence", json!(degree_sequence))]),
        None,
    );
    let mut algebraic_connectivity: Option<f64> = None;
    let spectral_bounded = n <= MAX_SPECTRAL_GRAPH_NODES;
    if n >= 2 && spectral_bounded {
        let laplacian = graph.laplacian_matrix();
        let eigenvalues = linalg::jacobi_eigenvalues(&laplacian);
        if eigenvalues.len() == n {
            let fiedler = eigenvalues[1].max(0.0);
            algebraic_connectivity = Some((fiedler * 1e6).round() / 1e6);
            emit(
                "Algebraic connectivity (Fiedler value, approximate)",
                format!("lambda_2(L) ≈ {fiedler:.6}"),
                0.88,
                json_map([
                    ("algebraic_connectivity", json!(algebraic_connectivity)),
                    (
                        "laplacian_spectrum",
                        json!(
                            eigenvalues
                                .iter()
                                .map(|value| (value * 1e6).round() / 1e6)
                                .collect::<Vec<_>>()
                        ),
                    ),
                    ("exact", json!(false)),
                ]),
                None,
            );
        }
        if let Some(spanning_trees) = crate::graph::spanning_tree_count(&graph) {
            emit(
                "Spanning tree count (Matrix-Tree)",
                format!("tau(G) = {spanning_trees}"),
                0.93,
                json_map([("spanning_trees", json!(spanning_trees.to_string()))]),
                Some("theorem matrix_tree : tau(G) = det(L_11)".to_owned()),
            );
        }
    }
    let evidence = vec![EvidenceItem {
        kind: "graph_invariants".to_owned(),
        description: format!(
            "Computed {} graph isomorphism invariants for |V|={n}, |E|={m}",
            candidates.len()
        ),
        symbolic_check: Some(true),
        numerical_trials: None,
        counterexample: None,
        data: json_map([
            ("V", json!(n)),
            ("E", json!(m)),
            ("components", json!(components)),
            ("bipartite", json!(bipartite)),
            ("algebraic_connectivity", json!(algebraic_connectivity)),
            ("spectral_analysis_skipped", json!(!spectral_bounded)),
        ]),
    }];
    let explanations = vec![format!(
        "Extracted {} topological and spectral graph invariants.",
        candidates.len()
    )];
    Ok((
        candidates,
        evidence,
        explanations,
        VerificationStatus::Candidate,
        json_map([("num_nodes", json!(n)), ("num_edges", json!(m))]),
    ))
}

// ---------------------------------------------------------------------------
// Algebraic invariants
// ---------------------------------------------------------------------------

fn discover_algebraic_invariants(
    input: &DiscoverInvariantsInput,
) -> Result<DiscoveryBundle, MathMindError> {
    let Some(expression) = input.expression.as_deref() else {
        return Err(MathMindError::unsupported_notation(
            "Algebraic invariant discovery requires 'expression'",
        ));
    };
    let (lhs_text, rhs_text) = split_equation(expression)?;
    let lhs: Expr = lhs_text.parse()?;
    let residual = match rhs_text {
        Some(rhs_text) => {
            let rhs: Expr = rhs_text.parse()?;
            subtract(&lhs, &rhs).simplify()
        }
        None => lhs,
    };
    let symbols: Vec<String> = expr_symbols(&residual).into_iter().collect();
    let mut candidates: Vec<CandidateResult> = Vec::new();
    let mut evidence: Vec<EvidenceItem> = Vec::new();

    let mut emit = |title: &str,
                    text: String,
                    canonical: String,
                    score: f64,
                    holding: Vec<String>,
                    metadata: BTreeMap<String, Value>| {
        let fingerprint = structural_fingerprint(&text, "algebraic");
        let mut metadata = metadata;
        metadata.insert("structural_fingerprint".to_owned(), json!(fingerprint));
        candidates.push(CandidateResult {
            id: candidate_id(&fingerprint, title),
            title: title.to_owned(),
            domain: "algebraic".to_owned(),
            expression: text,
            canonical_form: canonical,
            score,
            verification_status: VerificationStatus::Candidate,
            holding_conditions: holding,
            formalizable_lean: None,
            metadata,
        });
    };

    let symmetry_generators = compute_variable_symmetries(&residual);
    for (index, generator) in symmetry_generators.iter().enumerate() {
        let text = format!("Invariant under permutation {generator:?}");
        emit(
            &format!("Permutation symmetry #{}", index + 1),
            text,
            canonical_expression(&residual),
            0.92,
            Vec::new(),
            json_map([("permutation", json!(generator))]),
        );
    }
    if let Some(poly) = Poly::from_expr_auto(&residual) {
        if let Some(degree) = poly.homogeneous_degree() {
            if !symbols.is_empty() && degree > 0 {
                emit(
                    "Scaling homogeneity invariant",
                    format!("Homogeneous of degree {degree}: f(t*x) = t^({degree}) * f(x)"),
                    canonical_expression(&residual),
                    0.9,
                    vec!["t > 0".to_owned()],
                    json_map([("homogeneity_degree", json!(degree))]),
                );
            }
        }
    }
    if symbols.len() >= 2 {
        let gradients: Vec<Expr> = symbols
            .iter()
            .map(|symbol| {
                residual
                    .differentiate(symbol)
                    .unwrap_or_else(|_| Expr::int(0))
                    .simplify()
            })
            .collect();
        for i in 0..symbols.len() {
            for j in i + 1..symbols.len() {
                let combined =
                    Expr::binary(BinaryOp::Add, gradients[i].clone(), gradients[j].clone())
                        .simplify();
                if expression_is_zero(&combined) {
                    emit(
                        &format!("Translation invariance ({}, {})", symbols[i], symbols[j]),
                        format!(
                            "Shift invariant along {} -> {} + c, {} -> {} + c",
                            symbols[i], symbols[i], symbols[j], symbols[j]
                        ),
                        canonical_expression(&residual),
                        0.9,
                        Vec::new(),
                        json_map([("variables", json!([symbols[i], symbols[j]]))]),
                    );
                }
            }
        }
    }
    evidence.push(EvidenceItem {
        kind: "algebraic_invariants".to_owned(),
        description: format!(
            "Checked permutation, scaling, and translation invariances; found {} invariant(s).",
            candidates.len()
        ),
        symbolic_check: Some(true),
        numerical_trials: None,
        counterexample: None,
        data: BTreeMap::new(),
    });
    let status = if candidates.is_empty() {
        VerificationStatus::Inconclusive
    } else {
        VerificationStatus::Candidate
    };
    let explanations = vec![format!(
        "Found {} algebraic invariance property/properties.",
        candidates.len()
    )];
    Ok((
        candidates,
        evidence,
        explanations,
        status,
        json_map([("variables", json!(symbols))]),
    ))
}

// ---------------------------------------------------------------------------
// Entrypoint
// ---------------------------------------------------------------------------

/// Discover mathematical invariants across supported system types (Module C).
pub fn discover_invariants(
    input: &DiscoverInvariantsInput,
) -> Result<InvariantDiscoveryResult, MathMindError> {
    let (candidates, evidence, explanations, status, metadata) = match input.system_type {
        InvariantSystemType::Transition | InvariantSystemType::Recurrence => {
            discover_transition_invariants(input)?
        }
        InvariantSystemType::Matrix => discover_matrix_invariants(input)?,
        InvariantSystemType::Graph => discover_graph_invariants(input)?,
        InvariantSystemType::Algebraic => discover_algebraic_invariants(input)?,
    };
    let mut candidates = candidates;
    candidates.sort_by(|left, right| {
        right
            .score
            .total_cmp(&left.score)
            .then(left.title.cmp(&right.title))
    });
    let known_limitations = vec![
        "Symbolic invariants are tagged CANDIDATE (requiring Lean 4 kernel verification for \
         VERIFIED); trajectory-only or numerical invariants are tagged EXPERIMENTAL."
            .to_owned(),
    ];
    let suggested = candidates
        .first()
        .map(|top| {
            vec![SuggestedOperation {
                operator_name: "attack_conjecture".to_owned(),
                reason: "Stress-test discovered invariant with bounded counterexample search"
                    .to_owned(),
                suggested_parameters: json_map([("conjecture", json!(top.expression))]),
            }]
        })
        .unwrap_or_default();
    Ok(InvariantDiscoveryResult {
        system_type: match input.system_type {
            InvariantSystemType::Recurrence => "recurrence",
            InvariantSystemType::Transition => "transition",
            InvariantSystemType::Matrix => "matrix",
            InvariantSystemType::Graph => "graph",
            InvariantSystemType::Algebraic => "algebraic",
        }
        .to_owned(),
        candidates,
        evidence,
        mathematical_explanations: explanations,
        verification_status: status,
        known_limitations,
        suggested_next_operations: suggested,
        metadata,
    })
}

/// Alias entrypoint for Module C.
pub fn run_invariant_discovery(
    input: &DiscoverInvariantsInput,
) -> Result<InvariantDiscoveryResult, MathMindError> {
    discover_invariants(input)
}

/// Convenience wrapper that runs Module A first and keeps its parse available.
pub fn discover_from_expression(
    expression: &str,
    system_type: InvariantSystemType,
) -> Result<InvariantDiscoveryResult, MathMindError> {
    let parsed: StructureResult = parse_and_analyze(&AnalyzeStructureInput {
        expression: Some(expression.to_owned()),
        ..Default::default()
    })?;
    if let ParsedStructure::Expr(expr) = &parsed.parsed {
        let _ = expr;
    }
    discover_invariants(&DiscoverInvariantsInput {
        system_type,
        expression: Some(expression.to_owned()),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transition_input(
        transitions: &[(&str, &str)],
        initial: &[(&str, i64)],
    ) -> DiscoverInvariantsInput {
        DiscoverInvariantsInput {
            system_type: InvariantSystemType::Transition,
            transitions: transitions
                .iter()
                .map(|(name, rhs)| ((*name).to_owned(), (*rhs).to_owned()))
                .collect(),
            initial_state: initial
                .iter()
                .map(|(name, value)| ((*name).to_owned(), json!(value)))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn linear_invariants_of_a_swap_system() {
        let result = discover_invariants(&transition_input(
            &[("x", "y"), ("y", "x")],
            &[("x", 1), ("y", 2)],
        ))
        .unwrap();
        assert_eq!(result.system_type, "transition");
        assert_eq!(result.verification_status, VerificationStatus::Candidate);
        let expressions: Vec<&str> = result
            .candidates
            .iter()
            .map(|candidate| candidate.expression.as_str())
            .collect();
        assert!(expressions.contains(&"x + y = const"), "{expressions:?}");
        // x - y is anti-invariant under the swap, so it must not be reported.
        assert!(
            !expressions.iter().any(|text| text.starts_with("x - y")),
            "{expressions:?}"
        );
        assert!(
            result
                .candidates
                .iter()
                .all(|candidate| candidate.verification_status == VerificationStatus::Candidate)
        );
        assert!(
            result
                .candidates
                .iter()
                .all(|candidate| candidate.formalizable_lean.is_some())
        );
    }

    #[test]
    fn quadratic_energy_invariant_of_the_harmonic_oscillator() {
        let result = discover_invariants(&transition_input(
            &[("x", "y"), ("y", "-x")],
            &[("x", 1), ("y", 0)],
        ))
        .unwrap();
        let energy = result
            .candidates
            .iter()
            .find(|candidate| candidate.metadata["kind"] == json!("exact_monomial_nullspace"));
        let energy = energy.expect("expected a polynomial invariant");
        assert!(energy.expression.contains("x^2"), "{}", energy.expression);
        assert!(energy.expression.contains("y^2"), "{}", energy.expression);
        assert_eq!(energy.verification_status, VerificationStatus::Candidate);
    }

    #[test]
    fn exact_polynomial_invariants_hold_symbolically_at_degree_three() {
        // Rotation in (x, y) with a frozen z: x^2+y^2 and z*(x^2+y^2) are
        // exact degree-2/3 invariants of this polynomial transition.
        let result = discover_invariants(&DiscoverInvariantsInput {
            max_degree: 3,
            ..transition_input(
                &[("x", "y"), ("y", "-x"), ("z", "z")],
                &[("x", 1), ("y", 2), ("z", 3)],
            )
        })
        .unwrap();
        let exact: Vec<_> = result
            .candidates
            .iter()
            .filter(|candidate| candidate.metadata["kind"] == json!("exact_monomial_nullspace"))
            .collect();
        assert!(!exact.is_empty(), "{:?}", result.candidates);
        // Exact-nullspace survivors are symbolic identities, so they are
        // CANDIDATE (never EXPERIMENTAL) and carry derivation metadata.
        assert!(
            exact
                .iter()
                .all(|candidate| candidate.verification_status == VerificationStatus::Candidate),
            "{exact:?}"
        );
        assert!(
            exact
                .iter()
                .all(|candidate| candidate.metadata["basis_size"].is_number())
        );
        assert!(exact.iter().any(|candidate| {
            candidate.expression.contains("x^2") && candidate.expression.contains("y^2")
        }));
    }

    #[test]
    fn exact_polynomial_path_falls_back_for_rational_transitions() {
        // x -> 1/x is not a polynomial transition, so the exact path must
        // abstain (no exact-kind candidates) and the caller must not fail.
        let result = discover_invariants(&transition_input(&[("x", "1/x")], &[("x", 1)])).unwrap();
        assert!(
            result
                .candidates
                .iter()
                .all(|candidate| candidate.metadata["kind"] != json!("exact_monomial_nullspace")),
            "{:?}",
            result.candidates
        );
    }

    #[test]
    fn exact_polynomial_identity_transition_keeps_every_monomial() {
        let result = discover_invariants(&transition_input(
            &[("x", "x"), ("y", "y")],
            &[("x", 2), ("y", 3)],
        ))
        .unwrap();
        assert!(
            result.candidates.iter().any(|candidate| {
                candidate.metadata["kind"] == json!("exact_monomial_nullspace")
                    && candidate.expression.contains("x^2")
            }),
            "{:?}",
            result.candidates
        );
    }

    #[test]
    fn modular_invariants_are_discovered() {
        let result = discover_invariants(&DiscoverInvariantsInput {
            modulus: Some(2),
            ..transition_input(&[("x", "x + 2"), ("y", "y + 3")], &[("x", 0), ("y", 0)])
        })
        .unwrap();
        assert!(!result.candidates.is_empty());
        assert!(result.candidates.iter().any(|candidate| {
            candidate.metadata["kind"] == json!("modular_congruence")
                && candidate.metadata["modulus"] == json!(2)
        }));
    }

    #[test]
    fn monotone_lyapunov_quantities_are_detected() {
        // Contraction: x -> x/2, y -> y/2. V = x^2 + y^2 strictly decreases.
        let result = discover_invariants(&transition_input(
            &[("x", "x/2"), ("y", "y/2")],
            &[("x", 2), ("y", -3)],
        ))
        .unwrap();
        let monotone: Vec<_> = result
            .candidates
            .iter()
            .filter(|candidate| candidate.metadata["kind"] == json!("monotone_lyapunov"))
            .collect();
        assert!(!monotone.is_empty());
        assert!(
            monotone.iter().any(
                |candidate| candidate.metadata["direction"] == json!("decreasing")
                    && candidate.metadata["certified"] == json!(true)
            ),
            "{monotone:?}"
        );
        assert!(monotone.iter().all(|candidate| matches!(
            candidate.verification_status,
            VerificationStatus::Candidate | VerificationStatus::Experimental
        )));

        // x -> 2x + 1: x is strictly increasing on the non-negative orthant,
        // which must be recorded as an explicit holding condition.
        let result =
            discover_invariants(&transition_input(&[("x", "2*x + 1")], &[("x", 1)])).unwrap();
        let monotone: Vec<_> = result
            .candidates
            .iter()
            .filter(|candidate| candidate.metadata["kind"] == json!("monotone_lyapunov"))
            .collect();
        assert!(
            monotone.iter().any(|candidate| {
                candidate.metadata["direction"] == json!("increasing")
                    && candidate.metadata["certified"] == json!(true)
                    && candidate
                        .holding_conditions
                        .iter()
                        .any(|condition| condition == "x >= 0")
            }),
            "{monotone:?}"
        );

        // Rotation: x^2 + y^2 is invariant, so no strictly monotone
        // linear/quadratic quantity should be reported.
        let result = discover_invariants(&transition_input(
            &[("x", "y"), ("y", "-x")],
            &[("x", 1), ("y", 0)],
        ))
        .unwrap();
        assert!(
            result
                .candidates
                .iter()
                .all(|candidate| candidate.metadata["kind"] != json!("monotone_lyapunov")),
            "{:?}",
            result.candidates
        );
    }

    #[test]
    fn large_graphs_skip_spectral_work() {
        let edges: Vec<(usize, usize)> = (1..130).map(|node| (0, node)).collect();
        let result = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Graph,
            edges: Some(edges),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(result.metadata["num_nodes"], json!(130));
        assert_eq!(
            result.evidence[0].data["spectral_analysis_skipped"],
            json!(true)
        );
    }

    #[test]
    fn monotone_lyapunov_quantities_of_a_recurrence() {
        let result = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Recurrence,
            expression: Some("a(n+1) = a(n)/2".to_owned()),
            initial_state: JsonMap::from([("a_0".to_owned(), json!(4))]),
            ..Default::default()
        })
        .unwrap();
        let monotone: Vec<_> = result
            .candidates
            .iter()
            .filter(|candidate| candidate.metadata["kind"] == json!("monotone_lyapunov"))
            .collect();
        assert!(
            monotone
                .iter()
                .any(|candidate| candidate.metadata["direction"] == json!("decreasing")),
            "{monotone:?}"
        );
        assert!(monotone.iter().all(|candidate| {
            matches!(
                candidate.verification_status,
                VerificationStatus::Candidate | VerificationStatus::Experimental
            )
        }));
    }

    #[test]
    fn wide_systems_skip_the_exact_linear_ansatz() {
        let width = 96usize;
        let names: Vec<String> = (0..width).map(|index| format!("x{index}")).collect();
        let total = names.join(" + ");
        let transitions: BTreeMap<String, String> = names
            .iter()
            .map(|name| (name.clone(), format!("{name} * ({total})")))
            .collect();
        let result = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Transition,
            transitions,
            initial_state: BTreeMap::new(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            result.metadata["state_variables"].as_array().map(Vec::len),
            Some(width)
        );
        assert!(
            result
                .mathematical_explanations
                .iter()
                .any(|text| text.contains("Exact linear-invariant ansatz skipped")),
            "{:?}",
            result.mathematical_explanations
        );
    }

    #[test]
    fn matrix_invariants_are_exact() {
        let result = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Matrix,
            matrix: Some(vec![
                vec![ScalarValue::Integer(1), ScalarValue::Integer(2)],
                vec![ScalarValue::Integer(3), ScalarValue::Integer(4)],
            ]),
            ..Default::default()
        })
        .unwrap();
        let expressions: Vec<&str> = result
            .candidates
            .iter()
            .map(|candidate| candidate.expression.as_str())
            .collect();
        assert!(expressions.contains(&"tr(A) = 5"), "{expressions:?}");
        assert!(expressions.contains(&"det(A) = -2"), "{expressions:?}");
        assert!(expressions.contains(&"rank(A) = 2"), "{expressions:?}");
        assert!(
            expressions
                .iter()
                .any(|text| text.starts_with("charpoly(A)"))
        );
    }

    #[test]
    fn ragged_matrix_invariants_are_rejected() {
        let result = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Matrix,
            matrix: Some(vec![
                vec![ScalarValue::Integer(1), ScalarValue::Integer(2)],
                vec![ScalarValue::Integer(3)],
            ]),
            ..Default::default()
        });
        let Err(error) = result else {
            panic!("ragged matrix should be rejected");
        };
        assert!(error.to_string().contains("equal length"), "{error}");

        let empty_rows = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Matrix,
            matrix: Some(vec![Vec::new()]),
            ..Default::default()
        });
        assert!(empty_rows.is_err());
    }

    #[test]
    fn graph_invariants_include_matrix_tree_count() {
        let result = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Graph,
            edges: Some(vec![(0, 1), (1, 2), (2, 0)]),
            ..Default::default()
        })
        .unwrap();
        let expressions: Vec<&str> = result
            .candidates
            .iter()
            .map(|candidate| candidate.expression.as_str())
            .collect();
        assert!(expressions.contains(&"|V| = 3, |E| = 3"), "{expressions:?}");
        assert!(
            expressions.contains(&"is_bipartite = false"),
            "{expressions:?}"
        );
        assert!(
            expressions
                .iter()
                .any(|text| text.starts_with("tau(G) = 3")),
            "{expressions:?}"
        );
        assert!(
            expressions
                .iter()
                .any(|text| text.starts_with("lambda_2(L)"))
        );
    }

    #[test]
    fn algebraic_invariants_cover_symmetry_homogeneity_and_translation() {
        let symmetric = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Algebraic,
            expression: Some("x + y".to_owned()),
            ..Default::default()
        })
        .unwrap();
        let titles: Vec<&str> = symmetric
            .candidates
            .iter()
            .map(|candidate| candidate.title.as_str())
            .collect();
        assert!(
            titles
                .iter()
                .any(|title| title.contains("Permutation symmetry")),
            "{titles:?}"
        );
        assert!(
            titles
                .iter()
                .any(|title| title.contains("Scaling homogeneity")),
            "{titles:?}"
        );
        assert!(
            !titles
                .iter()
                .any(|title| title.contains("Translation invariance")),
            "{titles:?}"
        );

        let antisymmetric = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Algebraic,
            expression: Some("x - y".to_owned()),
            ..Default::default()
        })
        .unwrap();
        assert!(
            antisymmetric
                .candidates
                .iter()
                .any(|candidate| candidate.title.contains("Translation invariance"))
        );

        let asymmetric = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Algebraic,
            expression: Some("x^2 + y".to_owned()),
            ..Default::default()
        })
        .unwrap();
        assert!(
            asymmetric
                .candidates
                .iter()
                .all(|candidate| !candidate.title.contains("Permutation"))
        );
    }

    #[test]
    fn recurrence_expression_is_converted_to_state_space() {
        let (transitions, initial) =
            recurrence_expr_to_transitions("a(n+2) = a(n+1) + a(n)", &JsonMap::new()).unwrap();
        assert_eq!(transitions.len(), 2);
        assert_eq!(transitions["a_0"], "a_1");
        assert_eq!(transitions["a_1"], "a_0 + a_1");
        assert_eq!(initial["a_0"], json!("a_0"));
        assert_eq!(initial["a_1"], json!("a_1"));

        let result = discover_invariants(&DiscoverInvariantsInput {
            system_type: InvariantSystemType::Recurrence,
            expression: Some("a(n+2) = a(n+1) + a(n)".to_owned()),
            initial_state: JsonMap::from([
                ("a_0".to_owned(), json!(0)),
                ("a_1".to_owned(), json!(1)),
            ]),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(result.metadata["state_variables"], json!(["a_0", "a_1"]));
    }

    #[test]
    fn invalid_inputs_are_rejected() {
        assert!(discover_invariants(&DiscoverInvariantsInput::default()).is_err());
        assert!(
            discover_invariants(&DiscoverInvariantsInput {
                system_type: InvariantSystemType::Graph,
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            discover_invariants(&DiscoverInvariantsInput {
                system_type: InvariantSystemType::Algebraic,
                ..Default::default()
            })
            .is_err()
        );
        assert!(recurrence_expr_to_transitions("a(n+1) + a(n)", &JsonMap::new()).is_err());
        assert!(recurrence_expr_to_transitions("a(n+1) = sin(a(n))", &JsonMap::new()).is_err());
    }
}
