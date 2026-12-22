//! Module B: representation discovery.
//!
//! Discovers alternative formulations of a parsed object and records them in a
//! typed [`RepresentationGraph`] with fingerprint-keyed cycle avoidance and
//! `EQUIVALENT` / `IMPLIES` / `APPROXIMATION` provenance edges.
//!
//! Transform families:
//!
//! - algebraic: expansion, bounded factorization, Horner form, partial
//!   fractions, symmetric elementary basis, quadratic-form diagonalization;
//! - variable changes: linear centering, sum/product substitution, logarithmic
//!   linearization (with explicit positivity conditions);
//! - optimization: gradient/KKT system with exact Hessian definiteness and a
//!   truncated Maclaurin approximation for smooth non-polynomial expressions;
//! - recurrence/matrix: companion matrix and rational generating function from
//!   constant linear recurrences, RREF and characteristic polynomial;
//! - graph: adjacency matrix, Laplacian, and complement.
//!
//! Every node carries a tractability score, and every edge records the transform
//! that produced it. Results are `CANDIDATE` representations only.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use mathmind_core::MathMindError;
use mathmind_core::VerificationStatus;
use mathmind_core::expr::{BinaryOp, Expr};
use mathmind_core::schemas::{
    AnalyzeDomain, AnalyzeStructureInput, CandidateResult, EvidenceItem, JsonMap,
    SearchRepresentationsInput, SuggestedOperation,
};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, Zero};
use serde_json::{Value, json};

use crate::linalg::{self, Matrix};
use crate::polynomial::Poly;
use crate::structure::{ParsedStructure, StructureResult, parse_and_analyze, rational_entries};
use crate::support::{
    candidate_id, expr_symbols, json_map, recurrence_calls, structural_fingerprint,
    substitute_symbols,
};

/// Provenance relation: the two forms denote the same object.
pub const RELATION_EQUIVALENT: &str = "EQUIVALENT";
/// Provenance relation: the target is a derived consequence of the source.
pub const RELATION_IMPLIES: &str = "IMPLIES";
/// Provenance relation: the target approximates the source.
pub const RELATION_APPROXIMATION: &str = "APPROXIMATION";

/// Maximum number of representation nodes explored per search.
pub const MAX_REPRESENTATION_NODES: usize = 128;

/// A node in the representation discovery graph.
#[derive(Clone, Debug, PartialEq)]
pub struct RepresentationNode {
    /// SHA-256 structural fingerprint (cycle-avoidance key).
    pub fingerprint: String,
    /// Transform family name, e.g. `expanded`.
    pub form_name: String,
    /// Mathematical domain of the form.
    pub domain: String,
    /// Rendered expression.
    pub expression: String,
    /// Canonical form.
    pub canonical_form: String,
    /// Deterministic tractability score in `[0.01, 1]`.
    pub tractability_score: f64,
    /// AST node count.
    pub ast_node_count: usize,
    /// Polynomial degree (or matrix order).
    pub degree: u32,
    /// Coefficient sparsity in `[0, 1]`.
    pub sparsity: f64,
    /// Transform provenance chain.
    pub provenance: Vec<String>,
    /// Conditions under which the form is valid.
    pub holding_conditions: Vec<String>,
    /// Structured metadata.
    pub metadata: BTreeMap<String, Value>,
}

/// Typed edge between two representation nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepresentationEdge {
    /// Source fingerprint.
    pub source: String,
    /// Target fingerprint.
    pub target: String,
    /// One of the `RELATION_*` constants.
    pub relation: String,
    /// Transform that produced the edge.
    pub transform_name: String,
    /// Human-readable description.
    pub description: String,
}

/// Representation graph with fingerprint-based cycle avoidance.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepresentationGraph {
    nodes: BTreeMap<String, RepresentationNode>,
    edges: Vec<RepresentationEdge>,
}

impl RepresentationGraph {
    /// Empty graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a fingerprint has already been visited.
    pub fn has_fingerprint(&self, fingerprint: &str) -> bool {
        self.nodes.contains_key(fingerprint)
    }

    /// Add a node unless its fingerprint was visited; returns whether it was added.
    pub fn add_node(&mut self, node: RepresentationNode) -> bool {
        if self.nodes.contains_key(&node.fingerprint) {
            return false;
        }
        self.nodes.insert(node.fingerprint.clone(), node);
        true
    }

    /// Add a typed edge, ignoring self-loops and duplicate pairs.
    pub fn add_edge(
        &mut self,
        source: &str,
        target: &str,
        relation: &str,
        transform_name: &str,
        description: &str,
    ) {
        if source == target {
            return;
        }
        if self
            .edges
            .iter()
            .any(|edge| edge.source == source && edge.target == target)
        {
            return;
        }
        self.edges.push(RepresentationEdge {
            source: source.to_owned(),
            target: target.to_owned(),
            relation: relation.to_owned(),
            transform_name: transform_name.to_owned(),
            description: description.to_owned(),
        });
    }

    /// Nodes in fingerprint order.
    pub fn nodes(&self) -> impl Iterator<Item = &RepresentationNode> {
        self.nodes.values()
    }

    /// Look up a node.
    pub fn node(&self, fingerprint: &str) -> Option<&RepresentationNode> {
        self.nodes.get(fingerprint)
    }

    /// Edges in insertion order.
    pub fn edges(&self) -> &[RepresentationEdge] {
        &self.edges
    }

    /// Number of unique nodes.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Number of typed edges.
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// JSON view mirroring the Python `to_dict` contract.
    pub fn to_json(&self) -> Value {
        json!({
            "nodes": self.nodes.values().map(node_to_json).collect::<Vec<_>>(),
            "edges": self.edges.iter().map(|edge| json!({
                "source": edge.source,
                "target": edge.target,
                "relation": edge.relation,
                "transform_name": edge.transform_name,
                "description": edge.description,
            })).collect::<Vec<_>>(),
        })
    }
}

fn node_to_json(node: &RepresentationNode) -> Value {
    json!({
        "fingerprint": node.fingerprint,
        "form_name": node.form_name,
        "domain": node.domain,
        "expression": node.expression,
        "canonical_form": node.canonical_form,
        "tractability_score": node.tractability_score,
        "ast_node_count": node.ast_node_count,
        "degree": node.degree,
        "sparsity": node.sparsity,
        "provenance": node.provenance,
        "holding_conditions": node.holding_conditions,
        "metadata": node.metadata,
    })
}

/// Result returned by the representation discovery engine.
#[derive(Clone, Debug, PartialEq)]
pub struct RepresentationSearchResult {
    /// Fingerprint of the root representation.
    pub root_fingerprint: String,
    /// Domain of the root object.
    pub domain: String,
    /// Discovered representation graph.
    pub representation_graph: RepresentationGraph,
    /// Ranked candidates.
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
}

// ---------------------------------------------------------------------------
// Scoring and node construction
// ---------------------------------------------------------------------------

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn additive_term_count(expr: &Expr) -> usize {
    match expr {
        Expr::Binary {
            op: BinaryOp::Add | BinaryOp::Sub,
            lhs,
            rhs,
        } => additive_term_count(lhs) + additive_term_count(rhs),
        _ => 1,
    }
}

fn score_expression(expr: &Expr, bonus: f64) -> (f64, usize, u32, f64) {
    let ast_nodes = expr.node_count();
    let symbols = expr_symbols(expr);
    let mut degree = 1u32;
    let mut sparsity = 1.0f64;
    if !symbols.is_empty() {
        if let Some(poly) = Poly::from_expr_auto(expr) {
            degree = poly.total_degree().max(1);
            let terms = poly.len() as f64;
            let max_possible = f64::from(degree + 1).powi(symbols.len().min(4) as i32);
            sparsity = (1.0 - terms / (max_possible + 1.0)).clamp(0.0, 1.0);
        } else {
            sparsity = 1.0 / additive_term_count(expr).max(1) as f64;
        }
    }
    let raw = 1.0 / (1.0 + 0.05 * ast_nodes as f64 + 0.08 * f64::from(degree.saturating_sub(1)))
        + 0.15 * sparsity
        + bonus;
    (
        round4((raw / 1.2).clamp(0.01, 1.0)),
        ast_nodes,
        degree,
        round4(sparsity),
    )
}

fn score_matrix(matrix: &Matrix) -> (f64, usize, u32, f64) {
    let rows = matrix.len();
    let cols = matrix.first().map_or(0, Vec::len);
    let total = rows.saturating_mul(cols).max(1);
    let zeros = matrix
        .iter()
        .flatten()
        .filter(|value| value.is_zero())
        .count();
    let sparsity = round4(zeros as f64 / total as f64);
    let score = round4(((0.5 + 0.5 * sparsity) / (1.0 + 0.03 * total as f64)).clamp(0.05, 1.0));
    (
        score,
        total,
        u32::try_from(rows).unwrap_or(u32::MAX),
        sparsity,
    )
}

#[allow(clippy::too_many_arguments)]
fn make_expression_node(
    form_name: &str,
    domain: &str,
    expr: &Expr,
    expr_str: Option<String>,
    provenance: &[String],
    holding_conditions: Vec<String>,
    bonus: f64,
    metadata: BTreeMap<String, Value>,
) -> RepresentationNode {
    let text = expr_str.unwrap_or_else(|| expr.to_string());
    let fingerprint = structural_fingerprint(&text, domain);
    let (score, ast_nodes, degree, sparsity) = score_expression(expr, bonus);
    RepresentationNode {
        fingerprint,
        form_name: form_name.to_owned(),
        domain: domain.to_owned(),
        expression: text.clone(),
        canonical_form: text,
        tractability_score: score,
        ast_node_count: ast_nodes,
        degree,
        sparsity,
        provenance: provenance.to_vec(),
        holding_conditions,
        metadata,
    }
}

fn make_matrix_node(
    form_name: &str,
    matrix: &Matrix,
    provenance: &[String],
    holding_conditions: Vec<String>,
    metadata: BTreeMap<String, Value>,
) -> RepresentationNode {
    let text = matrix_json(matrix);
    let fingerprint = structural_fingerprint(&text, "matrix");
    let (score, ast_nodes, degree, sparsity) = score_matrix(matrix);
    RepresentationNode {
        fingerprint,
        form_name: form_name.to_owned(),
        domain: "matrix".to_owned(),
        expression: text.clone(),
        canonical_form: text,
        tractability_score: score,
        ast_node_count: ast_nodes,
        degree,
        sparsity,
        provenance: provenance.to_vec(),
        holding_conditions,
        metadata,
    }
}

fn matrix_json(matrix: &Matrix) -> String {
    let rows: Vec<Vec<String>> = matrix
        .iter()
        .map(|row| row.iter().map(ToString::to_string).collect())
        .collect();
    serde_json::to_string(&rows).unwrap_or_default()
}
fn fresh_symbol(base: &str, taken: &BTreeSet<String>) -> String {
    if !taken.contains(base) {
        return base.to_owned();
    }
    let mut candidate = format!("{base}_");
    while taken.contains(&candidate) {
        candidate.push('_');
    }
    candidate
}

// ---------------------------------------------------------------------------
// Algebraic transforms
// ---------------------------------------------------------------------------

fn integer_sqrt(value: &BigInt) -> Option<BigInt> {
    if value.is_negative() {
        return None;
    }
    if value.is_zero() {
        return Some(BigInt::zero());
    }
    let bits = value.bits();
    let mut guess = BigInt::one() << bits.div_ceil(2);
    loop {
        let next = (&guess + value / &guess) >> 1;
        if next >= guess {
            return if &guess * &guess == *value {
                Some(guess)
            } else {
                None
            };
        }
        guess = next;
    }
}

fn rational_sqrt(value: &BigRational) -> Option<BigRational> {
    if value.is_negative() {
        return None;
    }
    let numerator = integer_sqrt(value.numer())?;
    let denominator = integer_sqrt(value.denom())?;
    if denominator.is_zero() {
        return None;
    }
    Some(BigRational::new(numerator, denominator))
}

/// Extract the common rational content and monomial of a polynomial.
fn extract_common(poly: &Poly) -> (Expr, Poly) {
    if poly.is_zero() {
        return (Expr::int(1), poly.clone());
    }
    let mut min_exponents = vec![u32::MAX; poly.vars().len()];
    let mut content_numerator = BigInt::zero();
    let mut content_denominator = BigInt::one();
    for (exponents, coefficient) in poly.terms() {
        for (minimum, &exponent) in min_exponents.iter_mut().zip(exponents) {
            *minimum = (*minimum).min(exponent);
        }
        content_numerator = crate::support::gcd_of(&content_numerator, coefficient.numer());
        content_denominator = crate::support::lcm_of(&content_denominator, coefficient.denom());
    }
    for minimum in &mut min_exponents {
        if *minimum == u32::MAX {
            *minimum = 0;
        }
    }
    let content = BigRational::new(content_numerator, content_denominator);
    let mut common = Expr::Number(content.clone());
    for (position, &exponent) in min_exponents.iter().enumerate() {
        if exponent == 0 {
            continue;
        }
        let symbol = Expr::symbol(poly.vars()[position].clone());
        let factor = if exponent == 1 {
            symbol
        } else {
            Expr::pow(symbol, Expr::int(i64::from(exponent)))
        };
        common = Expr::binary(BinaryOp::Mul, common, factor);
    }
    let scaled = poly.scale(&content.recip());
    let mut residual = Poly::zero(poly.vars());
    let terms: Vec<(Vec<u32>, BigRational)> = scaled
        .terms()
        .map(|(exponents, coefficient)| (exponents.to_vec(), coefficient.clone()))
        .collect();
    for (exponents, coefficient) in terms {
        let mut monomial = Poly::constant(coefficient, poly.vars());
        for (position, &exponent) in exponents.iter().enumerate() {
            let Some(minimum) = min_exponents.get(position).copied() else {
                continue;
            };
            let reduced = exponent.saturating_sub(minimum);
            for _ in 0..reduced {
                let Some(name) = poly.vars().get(position) else {
                    break;
                };
                let Some(variable) = Poly::variable(name, poly.vars()) else {
                    break;
                };
                monomial = monomial
                    .mul(&variable)
                    .unwrap_or_else(|| Poly::zero(poly.vars()));
            }
        }
        residual = residual.add(&monomial);
    }
    (common, residual)
}

fn polynomial_product(factors: &[Expr]) -> Expr {
    let mut product: Option<Expr> = None;
    for factor in factors {
        product = Some(match product {
            None => factor.clone(),
            Some(accumulated) => Expr::binary(BinaryOp::Mul, accumulated, factor.clone()),
        });
    }
    product.unwrap_or_else(|| Expr::int(1))
}

fn factor_residual(poly: &Poly) -> Option<Expr> {
    if poly.len() <= 1 {
        return None;
    }
    let active: Vec<usize> = poly
        .vars()
        .iter()
        .enumerate()
        .filter(|(position, _)| poly.terms().any(|(exponents, _)| exponents[*position] > 0))
        .map(|(position, _)| position)
        .collect();
    if active.len() == 1 {
        let position = active[0];
        let degree = poly.degree_in(&poly.vars()[position]);
        let coefficients: Vec<BigRational> = (0..=degree)
            .rev()
            .map(|exponent| {
                let mut exponents = vec![0u32; poly.vars().len()];
                exponents[position] = exponent;
                poly.coefficient(&exponents)
            })
            .collect();
        if coefficients.first().is_some_and(Zero::is_zero) {
            return None;
        }
        let roots = linalg::rational_roots(&coefficients)?;
        if roots.is_empty() {
            return None;
        }
        let variable = Expr::symbol(poly.vars()[position].clone());
        let mut factors: Vec<Expr> = Vec::new();
        if !coefficients[0].is_one() {
            factors.push(Expr::Number(coefficients[0].clone()));
        }
        for (root, multiplicity) in roots {
            let factor = if root.is_zero() {
                variable.clone()
            } else {
                Expr::binary(BinaryOp::Sub, variable.clone(), Expr::Number(root))
            };
            for _ in 0..multiplicity {
                factors.push(factor.clone());
            }
        }
        if factors.len() <= 1 {
            return None;
        }
        return Some(polynomial_product(&factors));
    }
    if poly.len() == 2 {
        return difference_of_squares(poly);
    }
    None
}

fn monomial_sqrt(exponents: &[u32], coefficient: &BigRational) -> Option<(Vec<u32>, BigRational)> {
    if exponents.iter().any(|exponent| exponent % 2 != 0) {
        return None;
    }
    let coefficient = rational_sqrt(coefficient)?;
    Some((
        exponents.iter().map(|exponent| exponent / 2).collect(),
        coefficient,
    ))
}

fn difference_of_squares(poly: &Poly) -> Option<Expr> {
    let terms: Vec<(Vec<u32>, BigRational)> = poly
        .terms()
        .map(|(exponents, coefficient)| (exponents.to_vec(), coefficient.clone()))
        .collect();
    let (first_exp, first_coeff) = &terms[0];
    let (second_exp, second_coeff) = &terms[1];
    let (positive_exp, positive_coeff, negative_exp, negative_coeff) =
        if first_coeff.is_positive() && second_coeff.is_negative() {
            (first_exp, first_coeff, second_exp, -second_coeff.clone())
        } else if first_coeff.is_negative() && second_coeff.is_positive() {
            (second_exp, second_coeff, first_exp, -first_coeff.clone())
        } else {
            return None;
        };
    let (positive_exp, positive_root) = monomial_sqrt(positive_exp, positive_coeff)?;
    let (negative_exp, negative_root) = monomial_sqrt(negative_exp, &negative_coeff)?;
    if positive_exp.len() != negative_exp.len() {
        return None;
    }
    let build_monomial = |exponents: &[u32], coefficient: &BigRational| -> Expr {
        let mut expr = Expr::Number(coefficient.clone());
        for (position, &exponent) in exponents.iter().enumerate() {
            if exponent == 0 {
                continue;
            }
            let symbol = Expr::symbol(poly.vars()[position].clone());
            let factor = if exponent == 1 {
                symbol
            } else {
                Expr::pow(symbol, Expr::int(i64::from(exponent)))
            };
            expr = Expr::binary(BinaryOp::Mul, expr, factor);
        }
        expr
    };
    let left = build_monomial(&positive_exp, &positive_root);
    let right = build_monomial(&negative_exp, &negative_root);
    Some(Expr::binary(
        BinaryOp::Mul,
        Expr::binary(BinaryOp::Sub, left.clone(), right.clone()),
        Expr::binary(BinaryOp::Add, left, right),
    ))
}

/// Bounded exact factorization: common content/monomial, univariate rational
/// roots when the polynomial splits completely, and difference of squares.
pub fn factor_expression(expr: &Expr) -> Option<Expr> {
    let poly = Poly::from_expr_auto(expr)?;
    let (common, residual) = extract_common(&poly);
    let mut factors: Vec<Expr> = Vec::new();
    if !matches!(&common, Expr::Number(value) if value.is_one()) {
        factors.push(common);
    }
    if let Some(factored) = factor_residual(&residual) {
        factors.push(factored);
    }
    if factors.is_empty() {
        return None;
    }
    let product = polynomial_product(&factors);
    if product.to_string() == expr.to_string() {
        return None;
    }
    Some(product)
}

fn univariate_coefficients(poly: &Poly, position: usize) -> Vec<BigRational> {
    let degree = poly.degree_in(&poly.vars()[position]);
    (0..=degree)
        .rev()
        .map(|exponent| {
            let mut exponents = vec![0u32; poly.vars().len()];
            exponents[position] = exponent;
            poly.coefficient(&exponents)
        })
        .collect()
}

/// Horner nested evaluation form for a univariate polynomial of degree >= 2.
pub fn horner_form(expr: &Expr) -> Option<Expr> {
    let poly = Poly::from_expr_auto(expr)?;
    let active: Vec<usize> = poly
        .vars()
        .iter()
        .enumerate()
        .filter(|(position, _)| poly.terms().any(|(exponents, _)| exponents[*position] > 0))
        .map(|(position, _)| position)
        .collect();
    if active.len() != 1 {
        return None;
    }
    let position = active[0];
    let coefficients = univariate_coefficients(&poly, position);
    if coefficients.len() < 3 {
        return None;
    }
    let variable = Expr::symbol(poly.vars()[position].clone());
    let mut accumulator = Expr::Number(coefficients[0].clone());
    for coefficient in &coefficients[1..] {
        accumulator = Expr::binary(
            BinaryOp::Add,
            Expr::binary(BinaryOp::Mul, accumulator, variable.clone()),
            Expr::Number(coefficient.clone()),
        )
        .simplify();
    }
    if accumulator.to_string() == expr.to_string() {
        return None;
    }
    Some(accumulator)
}

/// Partial fractions for a proper univariate rational function with a
/// denominator splitting into distinct rational linear factors.
pub fn partial_fractions(expr: &Expr) -> Option<Expr> {
    let Expr::Binary {
        op: BinaryOp::Div,
        lhs,
        rhs,
    } = expr
    else {
        return None;
    };
    let numerator = Poly::from_expr_auto(lhs)?;
    let denominator = Poly::from_expr_auto(rhs)?;
    if denominator.vars().len() != 1 {
        return None;
    }
    let variable_name = denominator.vars()[0].clone();
    if !numerator.vars().iter().all(|var| *var == variable_name) {
        return None;
    }
    let denominator_coefficients = univariate_coefficients(&denominator, 0);
    if denominator_coefficients.len() < 3 {
        return None;
    }
    let roots = linalg::rational_roots(&denominator_coefficients)?;
    if roots.is_empty() || roots.iter().any(|(_, multiplicity)| *multiplicity != 1) {
        return None;
    }
    let numerator_coefficients = if numerator.vars() == denominator.vars() {
        univariate_coefficients(&numerator, 0)
    } else {
        vec![numerator.constant_value().unwrap_or_else(BigRational::zero)]
    };
    if numerator_coefficients.len() >= denominator_coefficients.len() {
        return None;
    }
    let derivative: Vec<BigRational> = denominator_coefficients
        .iter()
        .enumerate()
        .take(denominator_coefficients.len().saturating_sub(1))
        .map(|(index, coefficient)| {
            let degree = denominator_coefficients.len() - 1 - index;
            BigRational::from(BigInt::from(degree)) * coefficient
        })
        .collect();
    let variable = Expr::symbol(variable_name);
    let mut total: Option<Expr> = None;
    for (root, _) in roots {
        let numerator_value = linalg::poly_eval(&numerator_coefficients, &root);
        let derivative_value = linalg::poly_eval(&derivative, &root);
        if derivative_value.is_zero() {
            return None;
        }
        let coefficient = numerator_value / derivative_value;
        if coefficient.is_zero() {
            continue;
        }
        let term = Expr::binary(
            BinaryOp::Div,
            Expr::Number(coefficient),
            Expr::binary(BinaryOp::Sub, variable.clone(), Expr::Number(root)),
        );
        total = Some(match total {
            None => term,
            Some(accumulated) => Expr::binary(BinaryOp::Add, accumulated, term),
        });
    }
    let total = total?;
    if total.to_string() == expr.to_string() {
        return None;
    }
    Some(total)
}

/// Express a symmetric bivariate polynomial in the elementary symmetric
/// basis `e1 = x + y`, `e2 = x*y`.
pub fn symmetric_elementary_basis(expr: &Expr) -> Option<(Expr, BTreeMap<String, String>)> {
    let poly = Poly::from_expr_auto(expr)?;
    if poly.vars().len() != 2 {
        return None;
    }
    let x = poly.vars()[0].clone();
    let y = poly.vars()[1].clone();
    let swapped = {
        let mapping: BTreeMap<String, Expr> = BTreeMap::from([
            (x.clone(), Expr::symbol(y.clone())),
            (y.clone(), Expr::symbol(x.clone())),
        ]);
        let swapped_expr = substitute_symbols(&poly.to_expr(), &mapping);
        Poly::from_expr(&swapped_expr, poly.vars())
    };
    if swapped.as_ref() != Some(&poly) {
        return None;
    }
    let mut taken = expr_symbols(expr);
    let e1 = fresh_symbol("e1", &taken);
    taken.insert(e1.clone());
    let e2 = fresh_symbol("e2", &taken);
    taken.insert(e2.clone());
    let t = fresh_symbol("t", &taken);
    let substituted = {
        let mapping: BTreeMap<String, Expr> = BTreeMap::from([
            (
                x.clone(),
                Expr::binary(
                    BinaryOp::Sub,
                    Expr::symbol(e1.clone()),
                    Expr::symbol(t.clone()),
                ),
            ),
            (y.clone(), Expr::symbol(t.clone())),
        ]);
        substitute_symbols(&poly.to_expr(), &mapping)
    };
    let reduction_vars = vec![e1.clone(), e2.clone(), t.clone()];
    let mut reduced = Poly::from_expr(&substituted, &reduction_vars)?;
    // t^2 = e1*t - e2, applied term by term until no t-power >= 2 remains.
    let variable = |name: &str| -> Option<Poly> { Poly::variable(name, &reduction_vars) };
    for _ in 0..512 {
        let pending: Vec<(Vec<u32>, BigRational)> = reduced
            .terms()
            .filter(|(exponents, _)| exponents[2] >= 2)
            .map(|(exponents, coefficient)| (exponents.to_vec(), coefficient.clone()))
            .collect();
        if pending.is_empty() {
            break;
        }
        for (exponents, coefficient) in pending {
            // Remove the term.
            let mut term = Poly::constant(coefficient.clone(), &reduction_vars);
            for (position, &exponent) in exponents.iter().enumerate() {
                for _ in 0..exponent {
                    term = term.mul(&variable(&reduction_vars[position])?)?;
                }
            }
            reduced = reduced.sub(&term);
            // Add coefficient * e1 * t^(k-1) * rest.
            let mut e1_term = Poly::constant(coefficient.clone(), &reduction_vars);
            e1_term = e1_term.mul(&variable(&e1)?)?;
            for (position, &exponent) in exponents.iter().enumerate() {
                let exponent = if position == 2 {
                    exponent - 1
                } else {
                    exponent
                };
                for _ in 0..exponent {
                    e1_term = e1_term.mul(&variable(&reduction_vars[position])?)?;
                }
            }
            reduced = reduced.add(&e1_term);
            // Add -coefficient * e2 * t^(k-2) * rest.
            let mut e2_term = Poly::constant(-coefficient, &reduction_vars);
            e2_term = e2_term.mul(&variable(&e2)?)?;
            for (position, &exponent) in exponents.iter().enumerate() {
                let exponent = if position == 2 {
                    exponent - 2
                } else {
                    exponent
                };
                for _ in 0..exponent {
                    e2_term = e2_term.mul(&variable(&reduction_vars[position])?)?;
                }
            }
            reduced = reduced.add(&e2_term);
        }
    }
    // Symmetry implies the t-coefficient vanishes.
    let mut residual_t = vec![0u32; 3];
    residual_t[2] = 1;
    if !reduced.coefficient(&residual_t).is_zero() {
        return None;
    }
    let elementary_vars = [e1.clone(), e2.clone()];
    let mut result = Poly::zero(&elementary_vars);
    for (exponents, coefficient) in reduced.terms() {
        if exponents[2] != 0 {
            return None;
        }
        let mut term = Poly::constant(coefficient.clone(), &elementary_vars);
        for (position, &exponent) in exponents[..2].iter().enumerate() {
            for _ in 0..exponent {
                term = term.mul(&Poly::variable(
                    &elementary_vars[position],
                    &elementary_vars,
                )?)?;
            }
        }
        result = result.add(&term);
    }
    let mapping = BTreeMap::from([
        (e1, format!("{} + {}", poly.vars()[0], poly.vars()[1])),
        (e2, format!("{} * {}", poly.vars()[0], poly.vars()[1])),
    ]);
    Some((result.to_expr(), mapping))
}

/// Diagonalize a homogeneous quadratic form exactly via `LDL^T`.
pub fn quadratic_form_diagonal(
    expr: &Expr,
) -> Option<(Expr, Vec<String>, BTreeMap<String, Value>)> {
    let poly = Poly::from_expr_auto(expr)?;
    let n = poly.vars().len();
    if !(2..=6).contains(&n) {
        return None;
    }
    let matrix = poly.quadratic_matrix()?;
    let (lower, diagonal) = linalg::ldl(&matrix)?;
    let mut taken: BTreeSet<String> = expr_symbols(expr);
    let mut y_symbols = Vec::with_capacity(n);
    for index in 0..n {
        let name = fresh_symbol(&format!("y_{}", index + 1), &taken);
        taken.insert(name.clone());
        y_symbols.push(name);
    }
    let mut diagonal_expr = Expr::int(0);
    for (index, value) in diagonal.iter().enumerate() {
        if value.is_zero() {
            continue;
        }
        diagonal_expr = Expr::binary(
            BinaryOp::Add,
            diagonal_expr,
            Expr::binary(
                BinaryOp::Mul,
                Expr::Number(value.clone()),
                Expr::pow(Expr::symbol(y_symbols[index].clone()), Expr::int(2)),
            ),
        )
        .simplify();
    }
    let matrix_q: Vec<Vec<String>> = matrix
        .iter()
        .map(|row| row.iter().map(ToString::to_string).collect())
        .collect();
    let matrix_l: Vec<Vec<String>> = lower
        .iter()
        .map(|row| row.iter().map(ToString::to_string).collect())
        .collect();
    let metadata = json_map([
        ("method", json!("LDLdecomposition")),
        ("matrix_Q", json!(matrix_q)),
        ("matrix_L", json!(matrix_l)),
        (
            "diagonal",
            json!(diagonal.iter().map(ToString::to_string).collect::<Vec<_>>()),
        ),
    ]);
    Some((
        diagonal_expr,
        vec!["Diagonalized under upper-triangular change of basis y = L^T * x".to_owned()],
        metadata,
    ))
}

/// Depress the sub-leading term of a univariate polynomial by centering.
pub fn linear_centering(expr: &Expr) -> Option<(Expr, String)> {
    let poly = Poly::from_expr_auto(expr)?;
    if poly.vars().len() != 1 {
        return None;
    }
    let degree = poly.total_degree();
    if degree < 2 {
        return None;
    }
    let leading = poly.coefficient(&[degree]);
    let sub_leading = poly.coefficient(&[degree - 1]);
    if leading.is_zero() || sub_leading.is_zero() {
        return None;
    }
    let shift = sub_leading / (BigRational::from(BigInt::from(degree)) * leading);
    let variable = poly.vars()[0].clone();
    let mut taken = expr_symbols(expr);
    let u = fresh_symbol("u", &taken);
    taken.insert(u.clone());
    let substitution = Expr::binary(
        BinaryOp::Sub,
        Expr::symbol(u.clone()),
        Expr::Number(shift.clone()),
    );
    let centered = substitute_symbols(expr, &BTreeMap::from([(variable.clone(), substitution)]))
        .expand()
        .simplify();
    Some((centered, format!("{variable} = {u} - ({shift})")))
}

fn multiplicative_factors(expr: &Expr) -> Vec<Expr> {
    match expr {
        Expr::Binary {
            op: BinaryOp::Mul,
            lhs,
            rhs,
        } => {
            let mut factors = multiplicative_factors(lhs);
            factors.extend(multiplicative_factors(rhs));
            factors
        }
        Expr::Binary {
            op: BinaryOp::Pow,
            lhs,
            ..
        } => multiplicative_factors(lhs),
        other => vec![other.clone()],
    }
}

fn log_expand(expr: &Expr) -> Expr {
    match expr {
        Expr::Binary {
            op: BinaryOp::Mul,
            lhs,
            rhs,
        } => Expr::binary(BinaryOp::Add, log_expand(lhs), log_expand(rhs)).simplify(),
        Expr::Binary {
            op: BinaryOp::Pow,
            lhs,
            rhs,
        } => Expr::binary(BinaryOp::Mul, rhs.as_ref().clone(), log_expand(lhs)).simplify(),
        other => Expr::call("log", vec![other.clone()]),
    }
}

fn log_transform(expr: &Expr) -> Option<(Expr, Vec<String>)> {
    if !matches!(
        expr,
        Expr::Binary {
            op: BinaryOp::Mul | BinaryOp::Pow,
            ..
        }
    ) {
        return None;
    }
    let mut conditions = Vec::new();
    for factor in multiplicative_factors(expr) {
        if expr_symbols(&factor).is_empty() {
            if let Ok(value) = factor.evaluate() {
                if value.is_positive() {
                    continue;
                }
                return None;
            }
        }
        conditions.push(format!("{factor} > 0"));
    }
    conditions.dedup();
    let transformed = log_expand(expr);
    if transformed.to_string() == format!("log({expr})") {
        return None;
    }
    Some((transformed, conditions))
}

fn maclaurin_order3(expr: &Expr, variable: &str) -> Option<Expr> {
    let x = Expr::symbol(variable);
    let point = mathmind_core::EvalContext::new().bind(variable, BigRational::zero());
    let value = |expr: &Expr| expr.evaluate_with(&point).ok();
    let f0 = value(expr)?;
    let d1 = expr.differentiate(variable).ok()?;
    let f1 = value(&d1)?;
    let d2 = d1.differentiate(variable).ok()?;
    let f2 = value(&d2)?;
    let d3 = d2.differentiate(variable).ok()?;
    let f3 = value(&d3)?;
    if f1.is_zero() && f2.is_zero() && f3.is_zero() {
        return None;
    }
    let two = BigRational::from_integer(BigInt::from(2));
    let six = BigRational::from_integer(BigInt::from(6));
    let mut total = Expr::Number(f0);
    let coefficients = [f1, f2 / two, f3 / six];
    for (coefficient, power) in coefficients.iter().zip([1i64, 2, 3]) {
        if coefficient.is_zero() {
            continue;
        }
        total = Expr::binary(
            BinaryOp::Add,
            total,
            Expr::binary(
                BinaryOp::Mul,
                Expr::Number(coefficient.clone()),
                Expr::pow(x.clone(), Expr::int(power)),
            ),
        )
        .simplify();
    }
    Some(total)
}

fn hessian_definiteness(hessian: &[Vec<Expr>]) -> String {
    match rational_entries(hessian) {
        Some(matrix) => linalg::definiteness(&matrix).as_str().to_owned(),
        None => {
            if hessian
                .iter()
                .flatten()
                .all(|entry| matches!(entry, Expr::Number(value) if value.is_zero()))
            {
                "zero_hessian".to_owned()
            } else {
                "symbolic_point_dependent".to_owned()
            }
        }
    }
}

fn expand_expression_node(
    node: &RepresentationNode,
    expr: &Expr,
    graph: &mut RepresentationGraph,
    allow_optimization: bool,
) -> Vec<(RepresentationNode, Expr, String, String)> {
    let mut discovered: Vec<(RepresentationNode, Expr, String, String)> = Vec::new();
    let provenance = node.provenance.clone();

    // A macro (not a closure) so `graph` is only borrowed during each call.
    macro_rules! emit {
        ($form_name:expr, $new_expr:expr, $relation:expr, $description:expr, $expr_str:expr, $holding:expr, $bonus:expr, $metadata:expr, $discovered:expr $(,)?) => {
            emit_expression(
                graph,
                $discovered,
                &node.fingerprint,
                &node.domain,
                &provenance,
                $form_name,
                $new_expr,
                $relation,
                $description,
                $expr_str,
                $holding,
                $bonus,
                $metadata,
            )
        };
    }

    // 1. Algebraic expansion.
    let expanded = expr.expand();
    if expanded.to_string() != expr.to_string() && expanded.node_count() <= 512 {
        emit!(
            "expanded",
            &expanded,
            RELATION_EQUIVALENT,
            "Algebraic expansion",
            None,
            Vec::new(),
            0.0,
            BTreeMap::new(),
            &mut discovered,
        );
    }

    // 2. Bounded factorization.
    if let Some(factored) = factor_expression(expr) {
        emit!(
            "factored",
            &factored,
            RELATION_EQUIVALENT,
            "Polynomial/rational factorization",
            None,
            Vec::new(),
            0.06,
            BTreeMap::new(),
            &mut discovered,
        );
    }

    // 3. Horner form.
    if let Some(horner) = horner_form(expr) {
        emit!(
            "horner",
            &horner,
            RELATION_EQUIVALENT,
            "Horner nested evaluation form",
            None,
            Vec::new(),
            0.04,
            BTreeMap::new(),
            &mut discovered,
        );
    }

    // 4. Partial fractions.
    if let Some(apart) = partial_fractions(expr) {
        emit!(
            "partial_fractions",
            &apart,
            RELATION_EQUIVALENT,
            "Partial fraction decomposition",
            None,
            Vec::new(),
            0.05,
            BTreeMap::new(),
            &mut discovered,
        );
    }

    // 5. Symmetric elementary basis.
    if let Some((symmetric, basis)) = symmetric_elementary_basis(expr) {
        let basis_text = basis
            .iter()
            .map(|(symbol, value)| format!("{symbol} = {value}"))
            .collect::<Vec<_>>()
            .join(", ");
        emit!(
            "symmetric_elementary_basis",
            &symmetric,
            RELATION_EQUIVALENT,
            &format!("Elementary symmetric polynomial basis ({basis_text})"),
            None,
            vec![format!("Basis mapping: {basis_text}")],
            0.08,
            json_map([("elementary_basis", json!(basis))]),
            &mut discovered,
        );
    }

    // 6. Quadratic form diagonalization.
    if let Some((diagonal, conditions, metadata)) = quadratic_form_diagonal(expr) {
        emit!(
            "quadratic_form_diagonal",
            &diagonal,
            RELATION_EQUIVALENT,
            "Diagonalized quadratic form in canonical orthogonal/LDL coordinates",
            Some(diagonal.to_string()),
            conditions,
            0.08,
            metadata,
            &mut discovered,
        );
    }

    // 7. Variable changes.
    if let Some((centered, condition)) = linear_centering(expr) {
        emit!(
            "variable_change_linear_centering",
            &centered,
            RELATION_EQUIVALENT,
            &format!("Linear centering substitution {condition}"),
            None,
            vec![condition],
            0.07,
            BTreeMap::new(),
            &mut discovered,
        );
    }

    // 7b. Sum/product substitution for symmetric bivariate expressions.
    if let Some((symmetric, basis)) = symmetric_elementary_basis(expr) {
        let mut taken = expr_symbols(expr);
        let u = fresh_symbol("u", &taken);
        taken.insert(u.clone());
        let v = fresh_symbol("v", &taken);
        let symbols: Vec<String> = basis.keys().cloned().collect();
        let renamed = substitute_symbols(
            &symmetric,
            &BTreeMap::from([
                (symbols[0].clone(), Expr::symbol(u.clone())),
                (symbols[1].clone(), Expr::symbol(v.clone())),
            ]),
        );
        let variables = Poly::from_expr_auto(expr)
            .map(|poly| poly.vars().to_vec())
            .unwrap_or_default();
        let (x, y) = if variables.len() == 2 {
            (variables[0].clone(), variables[1].clone())
        } else {
            ("x".to_owned(), "y".to_owned())
        };
        emit!(
            "variable_change_sum_product",
            &renamed,
            RELATION_EQUIVALENT,
            &format!("Symmetric sum-product substitution u = {x} + {y}, v = {x} * {y}"),
            None,
            vec![format!("u = {x} + {y}"), format!("v = {x} * {y}")],
            0.08,
            json_map([(
                "substitution",
                json!({"u": format!("{x} + {y}"), "v": format!("{x} * {y}")})
            )]),
            &mut discovered,
        );
    }

    // 7c. Logarithmic linearization.
    if let Some((log_expr, conditions)) = log_transform(expr) {
        emit!(
            "variable_change_log_transform",
            &log_expr,
            RELATION_IMPLIES,
            "Logarithmic linearization of multiplicative expression (real principal log)",
            None,
            conditions.clone(),
            0.05,
            json_map([
                ("log_branch", json!("real principal branch")),
                ("positivity_conditions", json!(conditions)),
            ]),
            &mut discovered,
        );
    }

    // 8. Optimization: gradient/KKT system with Hessian classification.
    let symbols: Vec<String> = expr_symbols(expr).into_iter().collect();
    if allow_optimization && (1..=5).contains(&symbols.len()) {
        let gradient: Vec<Expr> = symbols
            .iter()
            .map(|symbol| {
                expr.differentiate(symbol)
                    .unwrap_or_else(|_| Expr::int(0))
                    .simplify()
            })
            .collect();
        if gradient
            .iter()
            .any(|entry| !matches!(entry, Expr::Number(value) if value.is_zero()))
        {
            let hessian: Vec<Vec<Expr>> = gradient
                .iter()
                .map(|entry| {
                    symbols
                        .iter()
                        .map(|symbol| {
                            entry
                                .differentiate(symbol)
                                .unwrap_or_else(|_| Expr::int(0))
                                .simplify()
                        })
                        .collect()
                })
                .collect();
            let definiteness = hessian_definiteness(&hessian);
            let gradient_system = format!(
                "[{}]",
                gradient
                    .iter()
                    .map(|entry| format!("{entry} = 0"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let fingerprint = structural_fingerprint(&gradient_system, "optimization");
            let metadata = json_map([
                (
                    "gradient",
                    json!(gradient.iter().map(ToString::to_string).collect::<Vec<_>>()),
                ),
                (
                    "hessian",
                    json!(
                        hessian
                            .iter()
                            .map(|row| row.iter().map(ToString::to_string).collect::<Vec<_>>())
                            .collect::<Vec<_>>()
                    ),
                ),
                ("hessian_definiteness", json!(definiteness)),
            ]);
            let gradient_node = RepresentationNode {
                fingerprint: fingerprint.clone(),
                form_name: "optimization_gradient_kkt".to_owned(),
                domain: "optimization".to_owned(),
                expression: gradient_system.clone(),
                canonical_form: gradient_system,
                tractability_score: 0.72,
                ast_node_count: gradient.iter().map(Expr::node_count).sum(),
                degree: node.degree.saturating_sub(1).max(1),
                sparsity: 0.5,
                provenance: {
                    let mut chain = provenance.clone();
                    chain.push("optimization_gradient_kkt".to_owned());
                    chain
                },
                holding_conditions: vec![
                    "Smooth unconstrained stationary point necessary condition (grad(f) = 0)"
                        .to_owned(),
                ],
                metadata,
            };
            if graph.add_node(gradient_node.clone()) {
                discovered.push((
                    gradient_node,
                    expr.clone(),
                    "optimization_gradient_kkt".to_owned(),
                    RELATION_IMPLIES.to_owned(),
                ));
            }
            graph.add_edge(
                &node.fingerprint,
                &fingerprint,
                RELATION_IMPLIES,
                "optimization_gradient_kkt",
                &format!(
                    "First-order stationarity grad(f) = 0 with Hessian classification '{definiteness}'"
                ),
            );
        }

        // 8b. Maclaurin approximation for non-polynomial univariate expressions.
        if symbols.len() == 1 && Poly::from_expr_auto(expr).is_none() {
            if let Some(taylor) = maclaurin_order3(expr, &symbols[0]) {
                emit!(
                    "taylor_approximation_order3",
                    &taylor,
                    RELATION_APPROXIMATION,
                    &format!(
                        "Order-3 Maclaurin polynomial approximation around {} = 0",
                        symbols[0]
                    ),
                    None,
                    vec![format!("|{}| << 1", symbols[0])],
                    0.02,
                    BTreeMap::new(),
                    &mut discovered,
                );
            }
        }
    }

    discovered
}

#[allow(clippy::too_many_arguments)]
fn emit_expression(
    graph: &mut RepresentationGraph,
    discovered: &mut Vec<(RepresentationNode, Expr, String, String)>,
    source_fingerprint: &str,
    domain: &str,
    provenance: &[String],
    form_name: &str,
    new_expr: &Expr,
    relation: &str,
    description: &str,
    expr_str: Option<String>,
    holding: Vec<String>,
    bonus: f64,
    metadata: BTreeMap<String, Value>,
) {
    let mut child_provenance = provenance.to_vec();
    child_provenance.push(form_name.to_owned());
    let child = make_expression_node(
        form_name,
        domain,
        new_expr,
        expr_str,
        &child_provenance,
        holding,
        bonus,
        metadata,
    );
    let added = graph.add_node(child.clone());
    graph.add_edge(
        source_fingerprint,
        &child.fingerprint,
        relation,
        form_name,
        description,
    );
    if added {
        discovered.push((
            child,
            new_expr.clone(),
            form_name.to_owned(),
            relation.to_owned(),
        ));
    }
}

// ---------------------------------------------------------------------------
// Recurrence transforms
// ---------------------------------------------------------------------------

fn recurrence_initial_values(payload: &JsonMap, order: usize) -> Option<Vec<Expr>> {
    match payload.get("initial_conditions") {
        Some(Value::Array(items)) if items.len() >= order => items
            .iter()
            .take(order)
            .map(|item| match item {
                Value::Number(_) | Value::String(_) => {
                    crate::structure::parse_scalar_json(item).ok()
                }
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

fn recurrence_coefficients(
    parsed: &ParsedStructure,
    expression: Option<&str>,
    payload: &JsonMap,
) -> Option<(Vec<Expr>, Option<Vec<Expr>>)> {
    if let ParsedStructure::Recurrence {
        coefficients,
        lhs,
        rhs,
        ..
    } = parsed
    {
        if let Some(coefficients) = coefficients {
            return Some((
                coefficients.clone(),
                recurrence_initial_values(payload, coefficients.len()),
            ));
        }
        if let (Some(source), Some(rhs)) = (expression, rhs.as_ref()) {
            let calls = recurrence_calls(source);
            let first = calls.first()?;
            let offsets: Vec<i64> = calls
                .iter()
                .filter(|call| call.func == first.func && call.index_var == first.index_var)
                .map(|call| call.offset)
                .collect();
            if offsets.len() < 2 {
                return None;
            }
            let min_offset = *offsets.iter().min()?;
            let max_offset = *offsets.iter().max()?;
            let order = usize::try_from(max_offset - min_offset).ok()?;
            if !(1..=12).contains(&order) {
                return None;
            }
            let residual = Expr::binary(BinaryOp::Sub, lhs.clone(), rhs.clone()).expand();
            let index = Expr::symbol(first.index_var.clone());
            let mut mapping: Vec<(Expr, Expr)> = Vec::new();
            for offset in min_offset..=max_offset {
                let argument = match offset.cmp(&0) {
                    std::cmp::Ordering::Equal => index.clone(),
                    std::cmp::Ordering::Greater => {
                        Expr::binary(BinaryOp::Add, index.clone(), Expr::int(offset))
                    }
                    std::cmp::Ordering::Less => {
                        Expr::binary(BinaryOp::Sub, index.clone(), Expr::int(-offset))
                    }
                };
                let atom = Expr::call(first.func.clone(), vec![argument]);
                mapping.push((atom, Expr::symbol(format!("__rec_{offset}"))));
            }
            let substituted = crate::support::substitute_many(&residual, &mapping);
            let rec_symbols: Vec<String> = (min_offset..=max_offset)
                .map(|offset| format!("__rec_{offset}"))
                .collect();
            let poly = Poly::from_expr(&substituted, &rec_symbols)?;
            // Require a genuinely linear, homogeneous recurrence in the shifted terms.
            for (exponents, _) in poly.terms() {
                let total: u32 = exponents.iter().sum();
                if total == 0 || total > 1 {
                    return None;
                }
            }
            let lead_exponents = {
                let mut exponents = vec![0u32; rec_symbols.len()];
                exponents[order] = 1;
                exponents
            };
            let lead = poly.coefficient(&lead_exponents);
            if lead.is_zero() {
                return None;
            }
            let mut coefficients = Vec::with_capacity(order);
            for step in 1..=order {
                let mut exponents = vec![0u32; rec_symbols.len()];
                exponents[order - step] = 1;
                let coefficient = -poly.coefficient(&exponents) / &lead;
                coefficients.push(Expr::Number(coefficient));
            }
            return Some((coefficients, recurrence_initial_values(payload, order)));
        }
    }
    None
}

fn companion_matrix(coefficients: &[Expr]) -> Vec<Vec<Expr>> {
    let order = coefficients.len();
    let mut matrix = vec![vec![Expr::int(0); order]; order];
    for (column, coefficient) in coefficients.iter().enumerate() {
        matrix[0][column] = coefficient.clone();
    }
    for row in 1..order {
        matrix[row][row - 1] = Expr::int(1);
    }
    matrix
}

fn generating_function(
    coefficients: &[Expr],
    initial_values: Option<&[Expr]>,
) -> Option<(Expr, Expr, Expr)> {
    let order = coefficients.len();
    let rational_coefficients: Vec<BigRational> = coefficients
        .iter()
        .map(|coefficient| coefficient.evaluate().ok())
        .collect::<Option<Vec<_>>>()?;
    let variables = vec!["x".to_owned()];
    let mut q = Poly::constant(BigRational::one(), &variables);
    for (index, coefficient) in rational_coefficients.iter().enumerate() {
        let mut term = Poly::constant(coefficient.clone(), &variables);
        for _ in 0..index + 1 {
            term = term.mul(&Poly::variable("x", &variables)?)?;
        }
        q = q.sub(&term);
    }
    let initial: Vec<Expr> = match initial_values {
        Some(values) if values.len() >= order => values[..order].to_vec(),
        _ => (0..order)
            .map(|index| Expr::symbol(format!("a_{index}")))
            .collect(),
    };
    let rational_initial: Vec<BigRational> = initial
        .iter()
        .map(|value| value.evaluate().ok())
        .collect::<Option<Vec<_>>>()?;
    let mut p = Poly::zero(&variables);
    for m in 0..order {
        let mut coefficient = rational_initial[m].clone();
        for j in 1..=m {
            coefficient -= &rational_coefficients[j - 1] * &rational_initial[m - j];
        }
        let mut term = Poly::constant(coefficient, &variables);
        for _ in 0..m {
            term = term.mul(&Poly::variable("x", &variables)?)?;
        }
        p = p.add(&term);
    }
    let ogf = Expr::binary(BinaryOp::Div, p.to_expr(), q.to_expr());
    Some((ogf, p.to_expr(), q.to_expr()))
}

// ---------------------------------------------------------------------------
// Entrypoint
// ---------------------------------------------------------------------------

fn analyze_domain(hint: &str) -> Result<AnalyzeDomain, MathMindError> {
    match hint.trim().to_lowercase().as_str() {
        "" | "auto" => Ok(AnalyzeDomain::Auto),
        "expression" => Ok(AnalyzeDomain::Expression),
        "equation" => Ok(AnalyzeDomain::Equation),
        "sequence" => Ok(AnalyzeDomain::Sequence),
        "recurrence" => Ok(AnalyzeDomain::Recurrence),
        "matrix" => Ok(AnalyzeDomain::Matrix),
        "graph" => Ok(AnalyzeDomain::Graph),
        "set_relation" => Ok(AnalyzeDomain::SetRelation),
        "combinatorics" => Ok(AnalyzeDomain::Combinatorics),
        other => Err(MathMindError::unsupported_notation(format!(
            "Unsupported domain hint {other:?}"
        ))),
    }
}

/// Discover alternative representations using breadth-first search over the
/// Module A parse of the input.
pub fn discover_representations(
    input: &SearchRepresentationsInput,
) -> Result<RepresentationSearchResult, MathMindError> {
    let targets: Vec<String> = input
        .target_forms
        .iter()
        .map(|target| target.trim().to_lowercase())
        .filter(|target| !target.is_empty())
        .collect();
    let depth_limit = usize::from(input.max_depth.clamp(1, 6));

    let base = parse_and_analyze(&AnalyzeStructureInput {
        expression: input.expression.clone(),
        domain: analyze_domain(&input.domain)?,
        payload: input.payload.clone(),
        compare_with: None,
    })?;

    let mut graph = RepresentationGraph::new();
    let mut explanations: Vec<String> = Vec::new();
    let mut evidence: Vec<EvidenceItem> = Vec::new();
    let mut known_limitations: Vec<String> = Vec::new();
    let mut suggested: Vec<SuggestedOperation> = Vec::new();

    match &base.parsed {
        ParsedStructure::Expr(root_expr) => {
            let root_node = make_expression_node(
                "original",
                &base.domain,
                root_expr,
                Some(root_expr.to_string()),
                &["original".to_owned()],
                Vec::new(),
                0.0,
                BTreeMap::new(),
            );
            graph.add_node(root_node.clone());
            let mut queue: VecDeque<(String, Expr, usize)> =
                VecDeque::from([(root_node.fingerprint.clone(), root_expr.clone(), 0)]);
            while let Some((fingerprint, expr, depth)) = queue.pop_front() {
                if depth >= depth_limit || graph.node_count() >= MAX_REPRESENTATION_NODES {
                    continue;
                }
                let Some(node) = graph.node(&fingerprint).cloned() else {
                    continue;
                };
                let children = expand_expression_node(&node, &expr, &mut graph, depth == 0);
                for (child, child_expr, form_name, relation) in children {
                    if relation == RELATION_EQUIVALENT
                        && form_name != "symmetric_elementary_basis"
                        && form_name != "quadratic_form_diagonal"
                        && graph.node_count() < MAX_REPRESENTATION_NODES
                    {
                        queue.push_back((child.fingerprint, child_expr, depth + 1));
                    }
                }
            }
        }
        ParsedStructure::Equation { lhs, rhs } => {
            let Some(rhs) = rhs else {
                return Err(MathMindError::unsupported_notation(
                    "Equation representation search requires '=' between LHS and RHS",
                ));
            };
            let residual = Expr::binary(BinaryOp::Sub, lhs.clone(), rhs.clone()).expand();
            let root_node = RepresentationNode {
                fingerprint: base.structural_fingerprint.clone(),
                form_name: "original_equation".to_owned(),
                domain: "equation".to_owned(),
                expression: input
                    .expression
                    .clone()
                    .unwrap_or_else(|| base.canonical_form.clone()),
                canonical_form: base.canonical_form.clone(),
                tractability_score: 0.65,
                ast_node_count: lhs.node_count() + rhs.node_count(),
                degree: 1,
                sparsity: 0.5,
                provenance: vec!["original_equation".to_owned()],
                holding_conditions: Vec::new(),
                metadata: BTreeMap::new(),
            };
            graph.add_node(root_node.clone());
            let normalized = make_expression_node(
                "normalized_equation",
                "equation",
                &residual,
                Some(format!("{residual} = 0")),
                &[
                    "original_equation".to_owned(),
                    "normalized_equation".to_owned(),
                ],
                Vec::new(),
                0.05,
                BTreeMap::new(),
            );
            graph.add_node(normalized.clone());
            graph.add_edge(
                &root_node.fingerprint,
                &normalized.fingerprint,
                RELATION_EQUIVALENT,
                "normalized_equation",
                "Normalize equation to lhs - rhs = 0",
            );
            let children = expand_expression_node(&normalized, &residual, &mut graph, false);
            // Same depth-limited BFS as the expression domain (the
            // normalized residual counts as depth 0, so max_depth=2
            // reproduces the previous two-level behaviour and larger
            // depths now genuinely search deeper, bounded by the node cap).
            let mut queue: VecDeque<(String, Expr, usize)> = VecDeque::new();
            for (child, child_expr, form_name, relation) in children {
                if relation == RELATION_EQUIVALENT
                    && form_name != "symmetric_elementary_basis"
                    && form_name != "quadratic_form_diagonal"
                    && graph.node_count() < MAX_REPRESENTATION_NODES
                {
                    queue.push_back((child.fingerprint, child_expr, 1));
                }
            }
            while let Some((fingerprint, expr, depth)) = queue.pop_front() {
                if depth >= depth_limit || graph.node_count() >= MAX_REPRESENTATION_NODES {
                    continue;
                }
                let Some(node) = graph.node(&fingerprint).cloned() else {
                    continue;
                };
                let grandchildren = expand_expression_node(&node, &expr, &mut graph, false);
                for (child, child_expr, form_name, relation) in grandchildren {
                    if relation == RELATION_EQUIVALENT
                        && form_name != "symmetric_elementary_basis"
                        && form_name != "quadratic_form_diagonal"
                        && graph.node_count() < MAX_REPRESENTATION_NODES
                    {
                        queue.push_back((child.fingerprint, child_expr, depth + 1));
                    }
                }
            }
        }
        ParsedStructure::Recurrence { .. } | ParsedStructure::Sequence(_) => {
            let root_node = RepresentationNode {
                fingerprint: base.structural_fingerprint.clone(),
                form_name: format!("original_{}", base.domain),
                domain: base.domain.clone(),
                expression: input
                    .expression
                    .clone()
                    .unwrap_or_else(|| base.canonical_form.clone()),
                canonical_form: base.canonical_form.clone(),
                tractability_score: 0.6,
                ast_node_count: base.ast_tokens.len().max(1),
                degree: 1,
                sparsity: 0.5,
                provenance: vec![format!("original_{}", base.domain)],
                holding_conditions: Vec::new(),
                metadata: BTreeMap::new(),
            };
            graph.add_node(root_node.clone());

            // Multiplicative recurrence log-transform.
            if let ParsedStructure::Recurrence {
                lhs,
                rhs: Some(rhs),
                ..
            } = &base.parsed
            {
                if matches!(
                    rhs,
                    Expr::Binary {
                        op: BinaryOp::Mul | BinaryOp::Pow,
                        ..
                    }
                ) {
                    if let Some((log_rhs, conditions)) = log_transform(rhs) {
                        let log_form = format!("log({lhs}) = {log_rhs}");
                        let log_node = RepresentationNode {
                            fingerprint: structural_fingerprint(&log_form, "recurrence"),
                            form_name: "variable_change_log_transform".to_owned(),
                            domain: "recurrence".to_owned(),
                            expression: log_form.clone(),
                            canonical_form: log_form,
                            tractability_score: 0.8,
                            ast_node_count: log_rhs.node_count().max(2),
                            degree: 1,
                            sparsity: 0.6,
                            provenance: vec![
                                format!("original_{}", base.domain),
                                "variable_change_log_transform".to_owned(),
                            ],
                            holding_conditions: if conditions.is_empty() {
                                vec!["Positivity of recurrence terms (> 0) required".to_owned()]
                            } else {
                                conditions
                            },
                            metadata: BTreeMap::new(),
                        };
                        if graph.add_node(log_node.clone()) {
                            graph.add_edge(
                                &root_node.fingerprint,
                                &log_node.fingerprint,
                                RELATION_IMPLIES,
                                "variable_change_log_transform",
                                "Logarithmic substitution linearizes multiplicative recurrence",
                            );
                        }
                    }
                }
            }

            if let Some((coefficients, inits)) =
                recurrence_coefficients(&base.parsed, input.expression.as_deref(), &input.payload)
            {
                let order = coefficients.len();
                let companion = companion_matrix(&coefficients);
                if let Some(rational) = rational_entries(&companion) {
                    let companion_node = make_matrix_node(
                        "recurrence_companion_matrix",
                        &rational,
                        &[
                            format!("original_{}", base.domain),
                            "recurrence_companion_matrix".to_owned(),
                        ],
                        Vec::new(),
                        json_map([(
                            "companion_matrix",
                            json!(
                                companion
                                    .iter()
                                    .map(|row| row
                                        .iter()
                                        .map(ToString::to_string)
                                        .collect::<Vec<_>>())
                                    .collect::<Vec<_>>()
                            ),
                        )]),
                    );
                    if graph.add_node(companion_node.clone()) {
                        graph.add_edge(
                            &root_node.fingerprint,
                            &companion_node.fingerprint,
                            RELATION_EQUIVALENT,
                            "recurrence_companion_matrix",
                            &format!("Order-{order} linear recurrence companion matrix operator"),
                        );
                    }
                }
                if let Some((ogf, numerator, denominator)) =
                    generating_function(&coefficients, inits.as_deref())
                {
                    let ogf_node = make_expression_node(
                        "generating_function_rational",
                        "expression",
                        &ogf,
                        Some(ogf.to_string()),
                        &[
                            format!("original_{}", base.domain),
                            "generating_function_rational".to_owned(),
                        ],
                        Vec::new(),
                        0.1,
                        json_map([
                            ("numerator", json!(numerator.to_string())),
                            ("denominator", json!(denominator.to_string())),
                        ]),
                    );
                    if graph.add_node(ogf_node.clone()) {
                        graph.add_edge(
                            &root_node.fingerprint,
                            &ogf_node.fingerprint,
                            RELATION_EQUIVALENT,
                            "generating_function_rational",
                            "Ordinary rational generating function G(x) = P(x) / Q(x)",
                        );
                    }
                }
            } else {
                known_limitations.push(
                    "A companion matrix / rational generating function was not derived: the \
                     recurrence is not a constant-coefficient linear recurrence that this port \
                     can extract exactly."
                        .to_owned(),
                );
            }
        }
        ParsedStructure::Graph(graph_object) => {
            let root_node = RepresentationNode {
                fingerprint: base.structural_fingerprint.clone(),
                form_name: "original_graph".to_owned(),
                domain: "graph".to_owned(),
                expression: base.canonical_form.clone(),
                canonical_form: base.canonical_form.clone(),
                tractability_score: 0.65,
                ast_node_count: (graph_object.node_count() + graph_object.edge_count()).max(1),
                degree: u32::try_from(
                    graph_object
                        .degree_sequence()
                        .into_iter()
                        .max()
                        .unwrap_or(0),
                )
                .unwrap_or(0),
                sparsity: 0.5,
                provenance: vec!["original_graph".to_owned()],
                holding_conditions: Vec::new(),
                metadata: BTreeMap::new(),
            };
            graph.add_node(root_node.clone());
            let nodes = graph_object.nodes();
            let adjacency = graph_object.adjacency_matrix(&nodes);
            let adjacency_node = make_matrix_node(
                "graph_adjacency_matrix",
                &adjacency,
                &[
                    "original_graph".to_owned(),
                    "graph_adjacency_matrix".to_owned(),
                ],
                Vec::new(),
                json_map([
                    ("nodelist", json!(nodes)),
                    (
                        "matrix",
                        json!(
                            adjacency
                                .iter()
                                .map(|row| row.iter().map(ToString::to_string).collect::<Vec<_>>())
                                .collect::<Vec<_>>()
                        ),
                    ),
                ]),
            );
            if graph.add_node(adjacency_node.clone()) {
                graph.add_edge(
                    &root_node.fingerprint,
                    &adjacency_node.fingerprint,
                    RELATION_EQUIVALENT,
                    "graph_adjacency_matrix",
                    "Adjacency matrix representation A(G)",
                );
            }
            if !graph_object.is_directed() {
                let laplacian = graph_object.laplacian_matrix();
                let laplacian_node = make_matrix_node(
                    "graph_laplacian",
                    &laplacian,
                    &["original_graph".to_owned(), "graph_laplacian".to_owned()],
                    Vec::new(),
                    json_map([
                        ("nodelist", json!(nodes)),
                        (
                            "matrix",
                            json!(
                                laplacian
                                    .iter()
                                    .map(|row| row
                                        .iter()
                                        .map(ToString::to_string)
                                        .collect::<Vec<_>>())
                                    .collect::<Vec<_>>()
                            ),
                        ),
                    ]),
                );
                if graph.add_node(laplacian_node.clone()) {
                    graph.add_edge(
                        &root_node.fingerprint,
                        &laplacian_node.fingerprint,
                        RELATION_EQUIVALENT,
                        "graph_laplacian",
                        "Graph Laplacian matrix L = D - A",
                    );
                }
            }
            let complement = graph_object.complement();
            let complement_node = RepresentationNode {
                fingerprint: complement.fingerprint(),
                form_name: "graph_complement".to_owned(),
                domain: "graph".to_owned(),
                expression: complement.canonical_form(),
                canonical_form: complement.canonical_form(),
                tractability_score: 0.6,
                ast_node_count: (complement.node_count() + complement.edge_count()).max(1),
                degree: u32::try_from(complement.degree_sequence().into_iter().max().unwrap_or(0))
                    .unwrap_or(0),
                sparsity: 0.5,
                provenance: vec!["original_graph".to_owned(), "graph_complement".to_owned()],
                holding_conditions: vec!["G^c = complement(G)".to_owned()],
                metadata: json_map([(
                    "relation_note",
                    json!("Complementation changes the object (involution, not equivalence)"),
                )]),
            };
            if graph.add_node(complement_node.clone()) {
                graph.add_edge(
                    &root_node.fingerprint,
                    &complement_node.fingerprint,
                    RELATION_IMPLIES,
                    "graph_complement",
                    "Complement graph G^c = complement(G) (derived form, not equivalent)",
                );
            }
        }
        ParsedStructure::Matrix(matrix) => {
            let rational = rational_entries(matrix);
            let (score, ast_nodes, degree, sparsity) = match &rational {
                Some(rational) => score_matrix(rational),
                None => (
                    0.5,
                    matrix
                        .iter()
                        .flatten()
                        .map(Expr::node_count)
                        .sum::<usize>()
                        .max(1),
                    1,
                    0.5,
                ),
            };
            let root_node = RepresentationNode {
                fingerprint: base.structural_fingerprint.clone(),
                form_name: "original_matrix".to_owned(),
                domain: "matrix".to_owned(),
                expression: base.canonical_form.clone(),
                canonical_form: base.canonical_form.clone(),
                tractability_score: score,
                ast_node_count: ast_nodes,
                degree,
                sparsity,
                provenance: vec!["original_matrix".to_owned()],
                holding_conditions: Vec::new(),
                metadata: BTreeMap::new(),
            };
            graph.add_node(root_node.clone());
            match rational {
                Some(rational) => {
                    let (reduced, pivots) = linalg::rref(&rational);
                    let rref_node = make_matrix_node(
                        "matrix_rref",
                        &reduced,
                        &["original_matrix".to_owned(), "matrix_rref".to_owned()],
                        Vec::new(),
                        json_map([("pivots", json!(pivots))]),
                    );
                    if graph.add_node(rref_node.clone()) {
                        graph.add_edge(
                            &root_node.fingerprint,
                            &rref_node.fingerprint,
                            RELATION_IMPLIES,
                            "matrix_rref",
                            "Reduced row echelon form preserving row space and kernel",
                        );
                    }
                    let order = rational.len();
                    if order > 0 && rational.first().map_or(0, Vec::len) == order && order <= 6 {
                        if let Some(coefficients) = linalg::charpoly(&rational) {
                            let poly_degree = coefficients.len().saturating_sub(1);
                            let poly = {
                                let vars = vec!["lambda".to_owned()];
                                let mut poly = Poly::zero(&vars);
                                for (index, coefficient) in coefficients.iter().enumerate() {
                                    let exponent = u32::try_from(poly_degree.saturating_sub(index))
                                        .unwrap_or(0);
                                    let mut term = Poly::constant(coefficient.clone(), &vars);
                                    let mut valid = true;
                                    for _ in 0..exponent {
                                        let Some(product) = Poly::variable("lambda", &vars)
                                            .and_then(|lambda| term.mul(&lambda))
                                        else {
                                            valid = false;
                                            break;
                                        };
                                        term = product;
                                    }
                                    if valid {
                                        poly = poly.add(&term);
                                    }
                                }
                                poly
                            };
                            let charpoly_text = poly.to_canonical_string();
                            let charpoly_node = RepresentationNode {
                                fingerprint: structural_fingerprint(&charpoly_text, "expression"),
                                form_name: "characteristic_polynomial".to_owned(),
                                domain: "expression".to_owned(),
                                expression: charpoly_text.clone(),
                                canonical_form: charpoly_text,
                                tractability_score: 0.8,
                                ast_node_count: coefficients.len(),
                                degree: u32::try_from(poly_degree).unwrap_or(u32::MAX),
                                sparsity: 0.5,
                                provenance: vec![
                                    "original_matrix".to_owned(),
                                    "characteristic_polynomial".to_owned(),
                                ],
                                holding_conditions: Vec::new(),
                                metadata: json_map([(
                                    "coefficients",
                                    json!(
                                        coefficients
                                            .iter()
                                            .map(ToString::to_string)
                                            .collect::<Vec<_>>()
                                    ),
                                )]),
                            };
                            if graph.add_node(charpoly_node.clone()) {
                                graph.add_edge(
                                    &root_node.fingerprint,
                                    &charpoly_node.fingerprint,
                                    RELATION_IMPLIES,
                                    "characteristic_polynomial",
                                    "Characteristic polynomial det(lambda*I - A)",
                                );
                            }
                        }
                    }
                }
                None => known_limitations.push(
                    "Symbolic matrix entries are kept exactly but RREF and characteristic \
                     polynomial are only computed for constant rational matrices in this port."
                        .to_owned(),
                ),
            }
        }
        ParsedStructure::SetRelation { .. } => {
            let root_node = RepresentationNode {
                fingerprint: base.structural_fingerprint.clone(),
                form_name: "original_set_relation".to_owned(),
                domain: "set_relation".to_owned(),
                expression: base.canonical_form.clone(),
                canonical_form: base.canonical_form.clone(),
                tractability_score: 0.5,
                ast_node_count: base.ast_tokens.len().max(1),
                degree: 1,
                sparsity: 0.5,
                provenance: vec!["original_set_relation".to_owned()],
                holding_conditions: Vec::new(),
                metadata: BTreeMap::new(),
            };
            graph.add_node(root_node);
        }
    }

    // Filter and rank nodes deterministically.
    let mut selected: Vec<RepresentationNode> = graph
        .nodes()
        .filter(|node| {
            targets.is_empty()
                || targets.iter().any(|target| {
                    node.form_name.to_lowercase().contains(target)
                        || node.domain.to_lowercase().contains(target)
                })
        })
        .cloned()
        .collect();
    if selected.is_empty() {
        selected = graph.nodes().cloned().collect();
    }
    selected.sort_by(|left, right| {
        right
            .tractability_score
            .total_cmp(&left.tractability_score)
            .then(left.ast_node_count.cmp(&right.ast_node_count))
            .then(left.form_name.cmp(&right.form_name))
    });

    let candidates: Vec<CandidateResult> = selected
        .iter()
        .map(|node| CandidateResult {
            id: candidate_id(&node.fingerprint, &node.form_name),
            title: format!("{} representation", node.form_name),
            domain: node.domain.clone(),
            expression: node.expression.clone(),
            canonical_form: node.canonical_form.clone(),
            score: node.tractability_score,
            verification_status: VerificationStatus::Candidate,
            holding_conditions: node.holding_conditions.clone(),
            formalizable_lean: None,
            metadata: {
                let mut map = json_map([
                    ("form_name", json!(node.form_name)),
                    ("structural_fingerprint", json!(node.fingerprint)),
                    ("ast_node_count", json!(node.ast_node_count)),
                    ("degree", json!(node.degree)),
                    ("sparsity", json!(node.sparsity)),
                    ("provenance", json!(node.provenance)),
                ]);
                map.extend(node.metadata.clone());
                map
            },
        })
        .collect();

    evidence.push(EvidenceItem {
        kind: "representation_graph".to_owned(),
        description: format!(
            "Constructed RepresentationGraph with {} unique node(s) and {} typed relation \
             edge(s) (cycle-avoidance active).",
            graph.node_count(),
            graph.edge_count()
        ),
        symbolic_check: Some(true),
        numerical_trials: None,
        counterexample: None,
        data: json_map([
            ("node_count", json!(graph.node_count())),
            ("edge_count", json!(graph.edge_count())),
        ]),
    });
    if let Some(top) = selected.first() {
        explanations.push(format!(
            "Discovered {} distinct representation(s) across max_depth={depth_limit}; top \
             tractable form is '{}' (score={}).",
            graph.node_count(),
            top.form_name,
            top.tractability_score
        ));
        suggested.push(SuggestedOperation {
            operator_name: "discover_invariants".to_owned(),
            reason: "Search for invariant quantities in discovered forms".to_owned(),
            suggested_parameters: json_map([("expression", json!(top.expression))]),
        });
    } else {
        explanations.push("No representations were discovered.".to_owned());
    }
    known_limitations.push(
        "Generated representations carry symbolic/structural provenance (CANDIDATE); \
         equivalence in restricted domains (e.g. log transforms) carries explicit holding \
         conditions."
            .to_owned(),
    );

    Ok(RepresentationSearchResult {
        root_fingerprint: base.structural_fingerprint.clone(),
        domain: base.domain.clone(),
        representation_graph: graph,
        candidates,
        evidence,
        mathematical_explanations: explanations,
        verification_status: VerificationStatus::Candidate,
        known_limitations,
        suggested_next_operations: suggested,
    })
}

/// Alias entrypoint for Module B.
pub fn run_representation_search(
    input: &SearchRepresentationsInput,
) -> Result<RepresentationSearchResult, MathMindError> {
    discover_representations(input)
}

/// Convenience wrapper returning the Module A result alongside the search.
pub fn discover_from_structure(
    structure: &StructureResult,
    target_forms: &[String],
    max_depth: u8,
) -> Result<RepresentationSearchResult, MathMindError> {
    discover_representations(&SearchRepresentationsInput {
        expression: Some(structure.canonical_form.clone()),
        target_forms: target_forms.to_vec(),
        max_depth,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(expression: &str, max_depth: u8) -> RepresentationSearchResult {
        discover_representations(&SearchRepresentationsInput {
            expression: Some(expression.to_owned()),
            max_depth,
            ..Default::default()
        })
        .unwrap()
    }

    fn form_names(result: &RepresentationSearchResult) -> Vec<String> {
        result
            .representation_graph
            .nodes()
            .map(|node| node.form_name.clone())
            .collect()
    }

    #[test]
    fn graph_cycle_avoidance_and_typed_edges() {
        let mut graph = RepresentationGraph::new();
        let node = make_expression_node(
            "root",
            "expression",
            &"x + 1".parse().unwrap(),
            None,
            &["root".to_owned()],
            Vec::new(),
            0.0,
            BTreeMap::new(),
        );
        assert!(graph.add_node(node.clone()));
        assert!(!graph.add_node(node.clone()));
        assert!(graph.has_fingerprint(&node.fingerprint));
        graph.add_edge(
            &node.fingerprint,
            &node.fingerprint,
            RELATION_EQUIVALENT,
            "self",
            "",
        );
        assert_eq!(graph.edge_count(), 0);
        graph.add_edge(&node.fingerprint, "other", RELATION_IMPLIES, "t", "d");
        graph.add_edge(&node.fingerprint, "other", RELATION_IMPLIES, "t", "d");
        assert_eq!(graph.edge_count(), 1);
        let json = graph.to_json();
        assert_eq!(json["edges"][0]["relation"], json!("IMPLIES"));
    }

    #[test]
    fn algebraic_transforms_are_discovered() {
        let result = search("(x + 1)^2", 2);
        let names = form_names(&result);
        for expected in [
            "original",
            "expanded",
            "horner",
            "optimization_gradient_kkt",
        ] {
            assert!(
                names.iter().any(|name| name == expected),
                "missing {expected}: {names:?}"
            );
        }
        assert!(!result.candidates.is_empty());
        assert_eq!(result.verification_status, VerificationStatus::Candidate);
        let top = &result.candidates[0];
        assert!(top.score > 0.0 && top.score <= 1.0);
    }

    #[test]
    fn factoring_partial_fractions_and_centering() {
        assert!(factor_expression(&"x^2 - 1".parse().unwrap()).is_some());
        assert!(factor_expression(&"x^2 + x".parse().unwrap()).is_some());
        assert!(factor_expression(&"x^2 + 1".parse().unwrap()).is_none());
        let apart = partial_fractions(&"(3*x + 1)/(x^2 - 1)".parse().unwrap()).unwrap();
        for x in [2, 3] {
            let point = mathmind_core::EvalContext::new()
                .bind("x", BigRational::from_integer(BigInt::from(x)));
            let original: Expr = "(3*x + 1)/(x^2 - 1)".parse().unwrap();
            assert_eq!(
                original.evaluate_with(&point).unwrap(),
                apart.evaluate_with(&point).unwrap()
            );
        }
        let (centered, condition) = linear_centering(&"x^2 + 2*x + 5".parse().unwrap()).unwrap();
        assert_eq!(condition, "x = u - (1)");
        assert!(!centered.to_string().contains("x"));
    }

    #[test]
    fn symmetric_and_quadratic_forms() {
        let (symmetric, basis) =
            symmetric_elementary_basis(&"x^2 + y^2 + x*y".parse().unwrap()).unwrap();
        assert_eq!(basis.len(), 2);
        assert_eq!(
            Poly::from_expr_auto(&symmetric)
                .unwrap()
                .to_canonical_string(),
            "e1^2 - e2"
        );
        assert!(symmetric_elementary_basis(&"x^2 + 2*y".parse().unwrap()).is_none());
        let (diagonal, conditions, metadata) =
            quadratic_form_diagonal(&"2*x^2 + 2*x*y + 2*y^2".parse().unwrap()).unwrap();
        assert_eq!(conditions.len(), 1);
        assert_eq!(metadata["method"], json!("LDLdecomposition"));
        assert!(diagonal.to_string().contains("y_1"));
        assert!(quadratic_form_diagonal(&"x^2 + 1".parse().unwrap()).is_none());
    }

    #[test]
    fn log_transform_requires_positivity() {
        let (log_expr, conditions) = log_transform(&"x*y".parse().unwrap()).unwrap();
        assert_eq!(conditions, vec!["x > 0", "y > 0"]);
        assert!(log_expr.to_string().contains("log(x)"));
        assert!(log_transform(&"(-2)*x".parse().unwrap()).is_none());
        assert!(log_transform(&"x + 1".parse().unwrap()).is_none());
    }

    #[test]
    fn equation_domain_normalizes_residual() {
        let result = search("x^2 - 1 = 0", 2);
        assert_eq!(result.domain, "equation");
        let names = form_names(&result);
        assert!(names.contains(&"original_equation".to_owned()));
        assert!(names.contains(&"normalized_equation".to_owned()));
        assert!(
            result
                .representation_graph
                .edges()
                .iter()
                .any(|edge| edge.transform_name == "normalized_equation")
        );
    }

    #[test]
    fn equation_domain_depth_is_uniform_and_bounded() {
        // The equation domain now uses the same depth-limited BFS as the
        // expression domain: deeper limits never shrink the graph, and
        // the node cap always terminates the search.
        let counts: Vec<usize> = [1usize, 2, 6]
            .iter()
            .map(|&depth| {
                search("x^2 - 1 = 0", depth as u8)
                    .representation_graph
                    .node_count()
            })
            .collect();
        assert!(
            counts[0] <= counts[1] && counts[1] <= counts[2],
            "{counts:?}"
        );
        assert!(counts[2] <= MAX_REPRESENTATION_NODES, "{counts:?}");
    }

    #[test]
    fn recurrence_domain_builds_companion_and_generating_function() {
        let result = discover_representations(&SearchRepresentationsInput {
            expression: Some("a(n+2) = a(n+1) + a(n)".to_owned()),
            domain: "recurrence".to_owned(),
            payload: JsonMap::from([("initial_conditions".to_owned(), json!([0, 1]))]),
            max_depth: 2,
            ..Default::default()
        })
        .unwrap();
        let names = form_names(&result);
        assert!(
            names.contains(&"recurrence_companion_matrix".to_owned()),
            "{names:?}"
        );
        assert!(
            names.contains(&"generating_function_rational".to_owned()),
            "{names:?}"
        );
        let generating = result
            .representation_graph
            .nodes()
            .find(|node| node.form_name == "generating_function_rational")
            .unwrap();
        assert!(generating.metadata.contains_key("numerator"));
        assert!(generating.metadata.contains_key("denominator"));
    }

    #[test]
    fn graph_domain_builds_adjacency_laplacian_and_complement() {
        let result = discover_representations(&SearchRepresentationsInput {
            domain: "graph".to_owned(),
            payload: JsonMap::from([
                ("edges".to_owned(), json!([[0, 1], [1, 2]])),
                ("nodes".to_owned(), json!([0, 1, 2])),
            ]),
            ..Default::default()
        })
        .unwrap();
        let names = form_names(&result);
        assert!(names.contains(&"graph_adjacency_matrix".to_owned()));
        assert!(names.contains(&"graph_laplacian".to_owned()));
        assert!(names.contains(&"graph_complement".to_owned()));
        let complement_edge = result
            .representation_graph
            .edges()
            .iter()
            .find(|edge| edge.transform_name == "graph_complement")
            .unwrap();
        assert_eq!(complement_edge.relation, RELATION_IMPLIES);
    }

    #[test]
    fn matrix_domain_builds_rref_and_characteristic_polynomial() {
        let result = search("[[1, 2], [3, 4]]", 2);
        let names = form_names(&result);
        assert!(names.contains(&"matrix_rref".to_owned()));
        assert!(names.contains(&"characteristic_polynomial".to_owned()));
        let charpoly = result
            .representation_graph
            .nodes()
            .find(|node| node.form_name == "characteristic_polynomial")
            .unwrap();
        assert_eq!(charpoly.expression, "lambda^2 - 5*lambda - 2");
    }

    #[test]
    fn target_forms_filter_candidates() {
        let result = discover_representations(&SearchRepresentationsInput {
            expression: Some("(x + 1)^2".to_owned()),
            target_forms: vec!["horner".to_owned()],
            ..Default::default()
        })
        .unwrap();
        assert!(!result.candidates.is_empty());
        assert!(result.candidates.iter().all(|candidate| {
            candidate.metadata["form_name"]
                .as_str()
                .unwrap()
                .contains("horner")
        }));
    }

    #[test]
    fn invalid_depth_and_domain_are_clamped_or_rejected() {
        let result = search("x + 1", 0);
        assert_eq!(result.domain, "expression");
        let error = discover_representations(&SearchRepresentationsInput {
            expression: Some("x".to_owned()),
            domain: "topology".to_owned(),
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(error.error_code(), "UNSUPPORTED_NOTATION");
    }
}
