//! Module E: recursive structure discovery.
//!
//! Native port of `backend/mathmind/engines/recursion.py`. The module finds
//! constant-coefficient linear recurrences (exact rational Hankel/RREF solve
//! plus Berlekamp-Massey over `QQ`), finite-difference polynomial closed forms,
//! rational generating functions, fixed points of self-maps, matrix
//! block/Kronecker self-similarity, repeated AST subexpressions, hierarchical
//! graph decomposition, and a non-circularity guard for recursive definitions.
//!
//! Every numeric computation is exact over [`BigRational`]. Nothing is ever
//! reported as `VERIFIED`: the strongest status produced here is
//! `CANDIDATE`, because a pattern fitted to finitely many terms is not a proof.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use mathmind_core::VerificationStatus;
use mathmind_core::expr::{BinaryOp, Expr, split_equation};
use mathmind_core::schemas::{CandidateResult, EvidenceItem, JsonMap};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, Zero};
use serde_json::{Value, json};

use crate::graph::Graph;
use crate::linalg::{self, Matrix};
use crate::polynomial::Poly;
use crate::support::{eval_at, expr_symbols, json_map, recurrence_calls, scalar_rational};

/// Default maximum recurrence order searched by [`analyze_recursion`].
pub const DEFAULT_MAX_ORDER: usize = 6;

/// Hard cap on the recurrence order the exact solvers accept.
pub const MAX_ORDER_CAP: usize = 32;

/// Hard cap on the number of base indices enumerated from one recursive shift.
pub const MAX_RECURSION_STEP: i64 = 1024;

// ---------------------------------------------------------------------------
// Linear recurrences
// ---------------------------------------------------------------------------

/// Detected constant-coefficient linear recurrence
/// `a(n) = sum_{j=1..k} c_j a(n - j)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinearRecurrenceResult {
    /// Number of coefficients `k`.
    pub order: usize,
    /// Coefficients `c_1..c_k`.
    pub coefficients: Vec<BigRational>,
    /// Characteristic polynomial `t^k - c_1 t^(k-1) - ... - c_k`.
    pub characteristic_polynomial: String,
    /// Rank of the Hankel system matrix.
    pub hankel_rank: usize,
    /// Human-readable recurrence, e.g. `a(n) = a(n - 1) + a(n - 2)`.
    pub recurrence_equation: String,
    /// Numerator of the rational generating function, when built.
    pub generating_function_numerator: Option<String>,
    /// Denominator of the rational generating function, when built.
    pub generating_function_denominator: Option<String>,
    /// Base cases `a(i) = sequence[i]`.
    pub base_cases: Vec<String>,
    /// Constant forcing term for a non-homogeneous recurrence
    /// `a(n) = c + sum_j c_j a(n - j)`, when one was detected.
    pub constant_term: Option<BigRational>,
    /// Terms checked against the recurrence.
    pub verified_terms: usize,
    /// Terms supplied.
    pub total_terms: usize,
}

/// Finite-difference table and polynomial closed form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FiniteDifferenceResult {
    /// Degree of the interpolating polynomial, when a constant layer appeared.
    pub degree: Option<usize>,
    /// Forward-difference rows as strings.
    pub difference_table: Vec<Vec<String>>,
    /// `a(n) = ...` polynomial closed form, verified on every supplied term.
    pub polynomial_closed_form: Option<String>,
    /// Number of terms the closed form was verified against.
    pub verified_terms: usize,
}

/// Berlekamp-Massey over the rationals.
///
/// Returns `[c_1, ..., c_L]` with `seq[n] = sum_j c_j seq[n - j]` on the
/// covered prefix.
pub fn berlekamp_massey(sequence: &[BigRational]) -> Vec<BigRational> {
    if sequence.is_empty() {
        return Vec::new();
    }
    let mut connection: Vec<BigRational> = vec![BigRational::one()];
    let mut previous: Vec<BigRational> = vec![BigRational::one()];
    let mut length = 0usize;
    let mut shift = 1usize;
    let mut previous_discrepancy = BigRational::one();

    for index in 0..sequence.len() {
        let mut discrepancy = sequence[index].clone();
        for i in 1..=length {
            if let Some(coefficient) = connection.get(i) {
                discrepancy += coefficient * &sequence[index - i];
            }
        }
        if discrepancy.is_zero() {
            shift += 1;
            continue;
        }
        let saved = connection.clone();
        let factor = &discrepancy / &previous_discrepancy;
        let needed = connection.len().max(previous.len() + shift);
        connection.resize(needed, BigRational::zero());
        for (i, value) in previous.iter().enumerate() {
            connection[i + shift] -= &factor * value;
        }
        if 2 * length <= index {
            length = index + 1 - length;
            previous = saved;
            previous_discrepancy = discrepancy;
            shift = 1;
        } else {
            shift += 1;
        }
    }

    (1..=length)
        .map(|j| -connection.get(j).cloned().unwrap_or_else(BigRational::zero))
        .collect()
}

fn hankel_matrix(sequence: &[BigRational], rows: usize, cols: usize) -> Matrix {
    (0..rows)
        .map(|i| (0..cols).map(|j| sequence[i + j].clone()).collect())
        .collect()
}

fn verifies_recurrence(sequence: &[BigRational], coefficients: &[BigRational]) -> bool {
    verifies_affine_recurrence(sequence, coefficients, &BigRational::zero())
}

fn verifies_affine_recurrence(
    sequence: &[BigRational],
    coefficients: &[BigRational],
    constant: &BigRational,
) -> bool {
    let order = coefficients.len();
    (order..sequence.len()).all(|index| {
        let predicted: BigRational = constant.clone()
            + coefficients
                .iter()
                .enumerate()
                .map(|(j, coefficient)| coefficient * &sequence[index - 1 - j])
                .sum::<BigRational>();
        predicted == sequence[index]
    })
}

/// Solve the Hankel system `sum_j c_j a(n-j) = a(n)` exactly, returning the
/// coefficients and the Hankel rank.
fn solve_recurrence_rref(
    sequence: &[BigRational],
    order: usize,
) -> Option<(Vec<BigRational>, usize)> {
    let rows = sequence.len().checked_sub(order)?;
    if rows == 0 || order == 0 {
        return None;
    }
    let mut system: Matrix = Vec::with_capacity(rows);
    for i in 0..rows {
        let mut row: Vec<BigRational> = (0..order)
            .map(|j| sequence[i + order - 1 - j].clone())
            .collect();
        row.push(sequence[i + order].clone());
        system.push(row);
    }
    let coefficient_matrix: Matrix = system.iter().map(|row| row[..order].to_vec()).collect();
    let hankel_rank = linalg::rank(&coefficient_matrix);
    let (reduced, pivots) = linalg::rref(&system);
    if pivots.contains(&order) {
        return None;
    }
    let mut coefficients = vec![BigRational::zero(); order];
    for (row_index, &pivot) in pivots.iter().enumerate() {
        if pivot < order {
            coefficients[pivot] = reduced[row_index][order].clone();
        }
    }
    if verifies_recurrence(sequence, &coefficients) {
        Some((coefficients, hankel_rank))
    } else {
        None
    }
}

/// Solve the affine system `a(n) = d + sum_j c_j a(n - j)` exactly.
///
/// Returns `(coefficients, d, hankel_rank)` only when `d` is non-zero (a
/// homogeneous recurrence is handled by [`solve_recurrence_rref`]) and the
/// solution verifies every supplied term.
fn solve_affine_recurrence_rref(
    sequence: &[BigRational],
    order: usize,
) -> Option<(Vec<BigRational>, BigRational, usize)> {
    let rows = sequence.len().checked_sub(order)?;
    // At least two more equations than unknowns, otherwise any short prefix
    // would fit an affine recurrence by construction.
    if rows < order + 2 || order == 0 {
        return None;
    }
    let mut system: Matrix = Vec::with_capacity(rows);
    for i in 0..rows {
        let mut row: Vec<BigRational> = (0..order)
            .map(|j| sequence[i + order - 1 - j].clone())
            .collect();
        row.push(BigRational::one());
        row.push(sequence[i + order].clone());
        system.push(row);
    }
    let coefficient_matrix: Matrix = system.iter().map(|row| row[..order].to_vec()).collect();
    let hankel_rank = linalg::rank(&coefficient_matrix);
    let (reduced, pivots) = linalg::rref(&system);
    if pivots.contains(&(order + 1)) {
        return None;
    }
    let mut coefficients = vec![BigRational::zero(); order];
    let mut constant = BigRational::zero();
    for (row_index, &pivot) in pivots.iter().enumerate() {
        match pivot {
            column if column < order => {
                coefficients[column] = reduced[row_index][order + 1].clone();
            }
            column if column == order => {
                constant = reduced[row_index][order + 1].clone();
            }
            _ => {}
        }
    }
    if constant.is_zero() {
        return None;
    }
    if verifies_affine_recurrence(sequence, &coefficients, &constant) {
        Some((coefficients, constant, hankel_rank))
    } else {
        None
    }
}

/// Homogeneous embedding of an affine recurrence
/// `a(n) = d + sum_j c_j a(n - j)`: subtracting the recurrence at `n - 1`
/// cancels `d` and gives order `k + 1` coefficients.
fn affine_homogeneous_embedding(coefficients: &[BigRational]) -> Vec<BigRational> {
    let order = coefficients.len();
    let mut embedded = Vec::with_capacity(order + 1);
    embedded.push(&coefficients[0] + BigRational::one());
    for j in 1..order {
        embedded.push(&coefficients[j] - &coefficients[j - 1]);
    }
    embedded.push(-coefficients[order - 1].clone());
    embedded
}

fn characteristic_polynomial(coefficients: &[BigRational]) -> String {
    let vars = vec!["t".to_owned()];
    let Some(t) = Poly::variable("t", &vars) else {
        return "0".to_owned();
    };
    let order = u32::try_from(coefficients.len()).unwrap_or(u32::MAX);
    let mut poly = t.pow(order).unwrap_or_else(|| Poly::zero(&vars));
    for (j, coefficient) in coefficients.iter().enumerate() {
        let Ok(j) = u32::try_from(j) else {
            continue;
        };
        if let Some(term) = t.pow(order.saturating_sub(1 + j)) {
            poly = poly.sub(&term.scale(coefficient));
        }
    }
    poly.to_canonical_string()
}

fn generating_function(sequence: &[BigRational], coefficients: &[BigRational]) -> (String, String) {
    let vars = vec!["x".to_owned()];
    let Some(x) = Poly::variable("x", &vars) else {
        return ("0".to_owned(), "1".to_owned());
    };
    let mut denominator = Poly::constant(BigRational::one(), &vars);
    for (j, coefficient) in coefficients.iter().enumerate() {
        let Ok(power) = u32::try_from(j + 1) else {
            continue;
        };
        if let Some(term) = x.pow(power) {
            denominator = denominator.sub(&term.scale(coefficient));
        }
    }
    let mut numerator = Poly::zero(&vars);
    for m in 0..coefficients.len().min(sequence.len()) {
        let mut value = sequence[m].clone();
        for j in 0..m.min(coefficients.len()) {
            value -= &coefficients[j] * &sequence[m - 1 - j];
        }
        if value.is_zero() {
            continue;
        }
        let Ok(power) = u32::try_from(m) else {
            continue;
        };
        if let Some(term) = x.pow(power) {
            numerator = numerator.add(&term.scale(&value));
        }
    }
    (
        numerator.to_canonical_string(),
        denominator.to_canonical_string(),
    )
}

fn recurrence_equation_with_constant(
    coefficients: &[BigRational],
    constant: Option<&BigRational>,
) -> String {
    let mut terms = Vec::new();
    for (j, coefficient) in coefficients.iter().enumerate() {
        if coefficient.is_zero() {
            continue;
        }
        let index = j + 1;
        let term = if coefficient.is_one() {
            format!("a(n - {index})")
        } else if coefficient == &-BigRational::one() {
            format!("-a(n - {index})")
        } else {
            format!("({coefficient})*a(n - {index})")
        };
        terms.push(term);
    }
    if let Some(constant) = constant.filter(|value| !value.is_zero()) {
        terms.push(constant.to_string());
    }
    if terms.is_empty() {
        return "a(n) = 0".to_owned();
    }
    let joined = terms.join(" + ").replace("+ -", "- ");
    format!("a(n) = {joined}")
}

fn linear_recurrence_result(
    sequence: &[BigRational],
    coefficients: Vec<BigRational>,
    constant: Option<BigRational>,
    hankel_rank: usize,
) -> LinearRecurrenceResult {
    // A non-homogeneous recurrence is reported with the homogeneous
    // embedding's characteristic polynomial and generating function.
    let embedding = match &constant {
        Some(constant) if !constant.is_zero() => affine_homogeneous_embedding(&coefficients),
        _ => coefficients.clone(),
    };
    let (numerator, denominator) = generating_function(sequence, &embedding);
    let base_cases = (0..coefficients.len().min(sequence.len()))
        .map(|index| format!("a({index}) = {}", sequence[index]))
        .collect();
    LinearRecurrenceResult {
        order: coefficients.len(),
        characteristic_polynomial: characteristic_polynomial(&embedding),
        recurrence_equation: recurrence_equation_with_constant(&coefficients, constant.as_ref()),
        coefficients,
        hankel_rank,
        generating_function_numerator: Some(numerator),
        generating_function_denominator: Some(denominator),
        base_cases,
        constant_term: constant,
        verified_terms: sequence.len(),
        total_terms: sequence.len(),
    }
}

/// Detect the minimal constant-coefficient linear recurrence satisfied by
/// `sequence`.
///
/// The search tries orders `1..=max_order` with exact Gaussian elimination and
/// cross-checks with Berlekamp-Massey. Short sequences are never overfitted:
/// when fewer than `2 * order` terms are available the order is only accepted
/// if Berlekamp-Massey agrees.
pub fn detect_linear_recurrence(
    sequence: &[BigRational],
    max_order: usize,
) -> Option<LinearRecurrenceResult> {
    if sequence.len() < 2 {
        return None;
    }
    let n = sequence.len();
    if sequence.iter().all(Zero::is_zero) {
        return Some(LinearRecurrenceResult {
            order: 1,
            coefficients: vec![BigRational::zero()],
            characteristic_polynomial: "t".to_owned(),
            hankel_rank: 0,
            recurrence_equation: "a(n) = 0".to_owned(),
            generating_function_numerator: Some("0".to_owned()),
            generating_function_denominator: Some("1".to_owned()),
            base_cases: vec!["a(0) = 0".to_owned()],
            constant_term: None,
            verified_terms: n,
            total_terms: n,
        });
    }

    let bm_coefficients = berlekamp_massey(sequence);
    let cap = max_order.clamp(1, MAX_ORDER_CAP);
    let upper = cap.min(n.saturating_sub(1).max(1));

    // Non-homogeneous (affine) recurrences first: `a(n) = d + sum c_j
    // a(n - j)` with `d != 0`. Its homogeneous embedding has order k + 1, so
    // recovering the affine form at order k is strictly more informative.
    // The embedding must stay within the polynomial power cap.
    let affine_upper = upper.min(MAX_ORDER_CAP.saturating_sub(1));
    for order in 1..=affine_upper {
        if n < 2 * order + 2 {
            continue;
        }
        if let Some((coefficients, constant, hankel_rank)) =
            solve_affine_recurrence_rref(sequence, order)
        {
            return Some(linear_recurrence_result(
                sequence,
                coefficients,
                Some(constant),
                hankel_rank,
            ));
        }
    }

    let mut chosen: Option<(Vec<BigRational>, usize)> = None;
    for order in 1..=upper {
        if n - order < 1 {
            continue;
        }
        if n < 2 * order && n >= 3 && bm_coefficients.len() != order {
            continue;
        }
        if let Some(solution) = solve_recurrence_rref(sequence, order) {
            chosen = Some(solution);
            break;
        }
    }

    if chosen.is_none() && !bm_coefficients.is_empty() && bm_coefficients.len() <= cap {
        let order = bm_coefficients.len();
        if n >= (2 * order).max(order + 1) && verifies_recurrence(sequence, &bm_coefficients) {
            let rows = n.saturating_sub(order).max(1);
            let cols = order.min(rows);
            let hankel = hankel_matrix(sequence, rows, cols);
            chosen = Some((bm_coefficients, linalg::rank(&hankel)));
        }
    }

    let (coefficients, hankel_rank) = chosen?;
    Some(linear_recurrence_result(
        sequence,
        coefficients,
        None,
        hankel_rank,
    ))
}

// ---------------------------------------------------------------------------
// Finite differences
// ---------------------------------------------------------------------------

fn newton_polynomial(table: &[Vec<BigRational>], degree: usize) -> Option<Poly> {
    let vars = vec!["n".to_owned()];
    let n = Poly::variable("n", &vars)?;
    let mut result = Poly::zero(&vars);
    let mut binomial = Poly::constant(BigRational::one(), &vars);
    for j in 0..=degree {
        let delta = table.get(j)?.first()?.clone();
        if !delta.is_zero() {
            result = result.add(&binomial.scale(&delta));
        }
        if j == degree {
            break;
        }
        let factor = n.sub(&Poly::constant(
            BigRational::from_integer(BigInt::from(j)),
            &vars,
        ));
        binomial = binomial
            .mul(&factor)?
            .scale(&BigRational::new(BigInt::one(), BigInt::from(j + 1)));
    }
    Some(result)
}

/// Compute the forward-difference table and, when a constant layer appears,
/// the Newton interpolating polynomial verified on every term.
pub fn compute_finite_differences(
    sequence: &[BigRational],
    max_order: usize,
) -> Option<FiniteDifferenceResult> {
    if sequence.len() < 2 {
        return None;
    }
    let mut table: Vec<Vec<BigRational>> = vec![sequence.to_vec()];
    let max_levels = (max_order.clamp(1, MAX_ORDER_CAP) + 1).min(sequence.len() - 1);
    let mut degree: Option<usize> = None;
    for level in 1..=max_levels {
        let previous = table.last()?;
        let differences: Vec<BigRational> = previous
            .windows(2)
            .map(|pair| &pair[1] - &pair[0])
            .collect();
        let all_zero = differences.iter().all(Zero::is_zero);
        table.push(differences);
        if all_zero && degree.is_none() && table[level - 1].len() >= 2 {
            degree = Some(level - 1);
            break;
        }
    }
    let polynomial = degree.and_then(|degree| newton_polynomial(&table, degree));
    let verified = polynomial.as_ref().is_some_and(|poly| {
        (0..sequence.len()).all(|index| {
            let point = BTreeMap::from([(
                "n".to_owned(),
                BigRational::from_integer(BigInt::from(index)),
            )]);
            poly.evaluate(&point) == sequence[index]
        })
    });
    Some(FiniteDifferenceResult {
        degree,
        difference_table: table
            .iter()
            .map(|row| row.iter().map(ToString::to_string).collect())
            .collect(),
        polynomial_closed_form: if verified {
            polynomial.map(|poly| poly.to_canonical_string())
        } else {
            None
        },
        verified_terms: if verified { sequence.len() } else { 0 },
    })
}

// ---------------------------------------------------------------------------
// Fixed points
// ---------------------------------------------------------------------------

/// Fixed-point decomposition `x = f(x)` with local contraction diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixedPointResult {
    /// Fixed variable.
    pub variable: String,
    /// Right-hand side `f`.
    pub rhs_expression: String,
    /// Rendered equation.
    pub equation: String,
    /// Rational fixed points, in rational-root order.
    pub fixed_points: Vec<String>,
    /// Derivative `f'`.
    pub derivative_expression: Option<String>,
    /// `|f'(x*)| < 1` at each fixed point (`None` when undecidable).
    pub contractive_at_fixed_points: Vec<Option<bool>>,
}

fn poly_descending_coefficients(poly: &Poly) -> Vec<BigRational> {
    let degree = poly.total_degree() as usize;
    let mut coefficients = vec![BigRational::zero(); degree + 1];
    for (exponents, coefficient) in poly.terms() {
        let exponent = exponents.first().copied().unwrap_or(0) as usize;
        if exponent <= degree {
            coefficients[degree - exponent] = coefficient.clone();
        }
    }
    coefficients
}

/// Analyze `x = f(x)` for a one-variable expression `f`.
///
/// Returns `None` when `expr` is not a rational polynomial in exactly one
/// free symbol. Rational fixed points are found exactly; contraction is the
/// exact test `|f'(x*)| < 1`.
pub fn analyze_fixed_point(expr: &Expr) -> Option<FixedPointResult> {
    let symbols = expr_symbols(expr);
    if symbols.len() != 1 {
        return None;
    }
    let variable = symbols.into_iter().next()?;
    analyze_fixed_point_in(expr, &variable)
}

/// Analyze `variable = expr` in an explicit variable.
pub fn analyze_fixed_point_in(expr: &Expr, variable: &str) -> Option<FixedPointResult> {
    let vars = vec![variable.to_owned()];
    let rhs = Poly::from_expr(expr, &vars)?;
    let x = Poly::variable(variable, &vars)?;
    let residual = x.sub(&rhs);
    let roots =
        linalg::rational_roots(&poly_descending_coefficients(&residual)).unwrap_or_default();
    let derivative = expr.differentiate(variable).ok();
    let derivative_poly = derivative
        .as_ref()
        .and_then(|derivative| Poly::from_expr(derivative, &vars));
    let mut fixed_points = Vec::new();
    let mut contractive = Vec::new();
    for (root, _multiplicity) in roots {
        let point = BTreeMap::from([(variable.to_owned(), root.clone())]);
        fixed_points.push(root.to_string());
        let derivative_value = derivative_poly
            .as_ref()
            .map(|poly| poly.evaluate(&point))
            .or_else(|| derivative.as_ref().and_then(|d| eval_at(d, &point)));
        contractive.push(derivative_value.map(|value| value.abs() < BigRational::one()));
    }
    Some(FixedPointResult {
        variable: variable.to_owned(),
        rhs_expression: expr.to_string(),
        equation: format!("{variable} = {expr}"),
        fixed_points,
        derivative_expression: derivative.map(|d| d.to_string()),
        contractive_at_fixed_points: contractive,
    })
}

// ---------------------------------------------------------------------------
// Matrix self-similarity
// ---------------------------------------------------------------------------

/// Exact Kronecker factorization `M = A (x) B`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KroneckerFactorization {
    /// Dimension of the outer factor `A`.
    pub outer_dim: usize,
    /// Dimension of the inner factor `B`.
    pub inner_dim: usize,
    /// Outer factor.
    pub outer_matrix: Vec<Vec<BigRational>>,
    /// Inner factor (the reference block).
    pub inner_block: Vec<Vec<BigRational>>,
    /// Position of the reference block in the block grid.
    pub reference_block_index: (usize, usize),
}

/// Block-diagonal / permutation-reducible and Kronecker self-similarity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatrixSelfSimilarityResult {
    /// Number of rows.
    pub rows: usize,
    /// Number of columns.
    pub cols: usize,
    /// Whether the matrix is square and non-empty.
    pub is_square: bool,
    /// Support-graph connected components (sorted index lists).
    pub connected_components: Vec<Vec<usize>>,
    /// More than one support component.
    pub is_block_diagonal_reducible: bool,
    /// Components are contiguous index ranges.
    pub is_strictly_block_diagonal: bool,
    /// All contiguous diagonal blocks are equal.
    pub identical_diagonal_blocks: bool,
    /// Exact Kronecker factorization, when one exists.
    pub kronecker_factorization: Option<KroneckerFactorization>,
    /// Super- or sub-diagonal shift structure.
    pub companion_structure: bool,
}

fn matrix_entry(matrix: &Matrix, row: usize, col: usize) -> BigRational {
    matrix
        .get(row)
        .and_then(|values| values.get(col))
        .cloned()
        .unwrap_or_else(BigRational::zero)
}

fn block_is_zero(matrix: &Matrix, block_row: usize, block_col: usize, size: usize) -> bool {
    (0..size).all(|r| {
        (0..size)
            .all(|c| matrix_entry(matrix, block_row * size + r, block_col * size + c).is_zero())
    })
}

fn extract_block(
    matrix: &Matrix,
    block_row: usize,
    block_col: usize,
    size: usize,
) -> Vec<Vec<BigRational>> {
    (0..size)
        .map(|r| {
            (0..size)
                .map(|c| matrix_entry(matrix, block_row * size + r, block_col * size + c))
                .collect()
        })
        .collect()
}

fn exact_kronecker_factorization(
    matrix: &Matrix,
    dimension: usize,
) -> Option<KroneckerFactorization> {
    for inner in 2..dimension {
        if dimension % inner != 0 {
            continue;
        }
        let outer_dim = dimension / inner;
        let mut reference: Option<(usize, usize)> = None;
        'search: for i in 0..outer_dim {
            for j in 0..outer_dim {
                if !block_is_zero(matrix, i, j, inner) {
                    reference = Some((i, j));
                    break 'search;
                }
            }
        }
        let Some((ref_i, ref_j)) = reference else {
            continue;
        };
        let reference_block = extract_block(matrix, ref_i, ref_j, inner);
        let mut pivot: Option<(usize, usize)> = None;
        'pivot: for (r, row) in reference_block.iter().enumerate() {
            for (c, value) in row.iter().enumerate() {
                if !value.is_zero() {
                    pivot = Some((r, c));
                    break 'pivot;
                }
            }
        }
        let Some((pivot_r, pivot_c)) = pivot else {
            continue;
        };
        let pivot_value = reference_block[pivot_r][pivot_c].clone();
        let mut outer = vec![vec![BigRational::zero(); outer_dim]; outer_dim];
        let mut ok = true;
        'verify: for (i, outer_row) in outer.iter_mut().enumerate() {
            for (j, outer_entry) in outer_row.iter_mut().enumerate() {
                let block = extract_block(matrix, i, j, inner);
                let alpha = &block[pivot_r][pivot_c] / &pivot_value;
                *outer_entry = alpha.clone();
                for r in 0..inner {
                    for c in 0..inner {
                        if block[r][c] != &alpha * &reference_block[r][c] {
                            ok = false;
                            break 'verify;
                        }
                    }
                }
            }
        }
        if ok {
            return Some(KroneckerFactorization {
                outer_dim,
                inner_dim: inner,
                outer_matrix: outer,
                inner_block: reference_block,
                reference_block_index: (ref_i, ref_j),
            });
        }
    }
    None
}

fn companion_structure(matrix: &Matrix, dimension: usize) -> bool {
    if dimension < 2 {
        return false;
    }
    let subdiagonal = (1..dimension).all(|i| {
        matrix_entry(matrix, i, i - 1).is_one()
            && (0..dimension)
                .filter(|&j| j != i - 1)
                .all(|j| matrix_entry(matrix, i, j).is_zero())
    });
    let superdiagonal = (0..dimension - 1).all(|i| {
        matrix_entry(matrix, i, i + 1).is_one()
            && (0..dimension)
                .filter(|&j| j != i + 1)
                .all(|j| matrix_entry(matrix, i, j).is_zero())
    });
    subdiagonal || superdiagonal
}

/// Detect block-diagonal reducibility, Kronecker product structure, and
/// companion shift structure of a square exact matrix.
pub fn analyze_matrix_self_similarity(matrix: &Matrix) -> MatrixSelfSimilarityResult {
    let rows = matrix.len();
    let cols = matrix.first().map_or(0, Vec::len);
    let is_square = rows == cols && rows > 0;

    let mut components: Vec<Vec<usize>> = Vec::new();
    let mut block_reducible = false;
    let mut strictly_block = false;
    let mut identical_blocks = false;
    let mut kronecker = None;
    let mut companion = false;

    if is_square && rows >= 2 {
        let mut visited = vec![false; rows];
        let mut start = 0;
        while start < rows {
            if visited[start] {
                start += 1;
                continue;
            }
            let mut component = Vec::new();
            let mut queue = VecDeque::from([start]);
            visited[start] = true;
            while let Some(u) = queue.pop_front() {
                component.push(u);
                for (v, seen) in visited.iter_mut().enumerate() {
                    if *seen {
                        continue;
                    }
                    if !matrix_entry(matrix, u, v).is_zero()
                        || !matrix_entry(matrix, v, u).is_zero()
                    {
                        *seen = true;
                        queue.push_back(v);
                    }
                }
            }
            component.sort_unstable();
            components.push(component);
            start += 1;
        }

        block_reducible = components.len() > 1;
        if block_reducible {
            strictly_block = components
                .iter()
                .all(|component| component.windows(2).all(|pair| pair[1] == pair[0] + 1));
            if strictly_block {
                let blocks: Vec<Matrix> = components
                    .iter()
                    .map(|component| {
                        component
                            .iter()
                            .map(|&i| {
                                component
                                    .iter()
                                    .map(|&j| matrix_entry(matrix, i, j))
                                    .collect()
                            })
                            .collect()
                    })
                    .collect();
                identical_blocks = blocks.len() >= 2 && blocks[1..].iter().all(|b| b == &blocks[0]);
            }
        }
        kronecker = exact_kronecker_factorization(matrix, rows);
        companion = companion_structure(matrix, rows);
    }

    MatrixSelfSimilarityResult {
        rows,
        cols,
        is_square,
        connected_components: components,
        is_block_diagonal_reducible: block_reducible,
        is_strictly_block_diagonal: strictly_block,
        identical_diagonal_blocks: identical_blocks,
        kronecker_factorization: kronecker,
        companion_structure: companion,
    }
}

// ---------------------------------------------------------------------------
// AST subexpression repetition
// ---------------------------------------------------------------------------

/// Repeated-subexpression statistics of an AST.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubexpressionRepetition {
    /// Total number of subexpression occurrences (equal to the node count).
    pub total_subexpressions: usize,
    /// Number of distinct subexpressions.
    pub unique_subexpressions: usize,
    /// `(rendered subexpression, occurrences)` for every repeated subterm.
    pub repeated: Vec<(String, usize)>,
    /// Largest occurrence count.
    pub max_multiplicity: usize,
}

fn collect_subexpressions(expr: &Expr, counts: &mut BTreeMap<String, usize>) {
    *counts.entry(expr.to_string()).or_insert(0) += 1;
    match expr {
        Expr::Unary { operand, .. } => collect_subexpressions(operand, counts),
        Expr::Binary { lhs, rhs, .. } => {
            collect_subexpressions(lhs, counts);
            collect_subexpressions(rhs, counts);
        }
        Expr::Call { args, .. } => {
            for arg in args {
                collect_subexpressions(arg, counts);
            }
        }
        Expr::Number(_) | Expr::Symbol(_) => {}
    }
}

/// Count repeated subexpressions of `expr` (structural self-similarity).
pub fn analyze_subexpression_repetition(expr: &Expr) -> SubexpressionRepetition {
    let mut counts = BTreeMap::new();
    collect_subexpressions(expr, &mut counts);
    let total_subexpressions: usize = counts.values().sum();
    let repeated: Vec<(String, usize)> = counts
        .iter()
        .filter(|(_, count)| **count > 1)
        .map(|(text, count)| (text.clone(), *count))
        .collect();
    SubexpressionRepetition {
        total_subexpressions,
        unique_subexpressions: counts.len(),
        repeated,
        max_multiplicity: counts.values().copied().max().unwrap_or(0),
    }
}

// ---------------------------------------------------------------------------
// Hierarchical graph decomposition and cycle guard
// ---------------------------------------------------------------------------

/// Hierarchical decomposition of a graph into components and BFS levels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HierarchicalDecomposition {
    /// Weakly connected components.
    pub components: Vec<Vec<String>>,
    /// Whether the graph has more than one component.
    pub is_disconnected: bool,
    /// Distance levels from the root of each component.
    pub levels: Vec<Vec<String>>,
    /// All components are isomorphic to the first one.
    pub isomorphic_components: bool,
}

fn induced_subgraph(graph: &Graph, nodes: &[String]) -> Graph {
    let selected: BTreeSet<&String> = nodes.iter().collect();
    let mut subgraph = Graph::new(graph.is_directed());
    for node in nodes {
        subgraph.add_node(node.clone());
    }
    for (u, v, weight) in graph.edges() {
        if selected.contains(&u) && selected.contains(&v) {
            subgraph.add_edge(u, v, weight);
        }
    }
    subgraph
}

/// Decompose a graph into components, distance levels, and check whether all
/// components are isomorphic (hierarchical self-similarity).
pub fn decompose_graph(graph: &Graph) -> HierarchicalDecomposition {
    let components = graph.components();
    let is_disconnected = components.len() > 1;

    let mut levels: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for component in &components {
        let Some(root) = component.first().cloned() else {
            continue;
        };
        let mut queue = VecDeque::from([(root.clone(), 0usize)]);
        seen.insert(root);
        while let Some((node, depth)) = queue.pop_front() {
            levels.entry(depth).or_default().push(node.clone());
            for neighbor in graph.neighbors(&node) {
                if seen.insert(neighbor.clone()) {
                    queue.push_back((neighbor, depth + 1));
                }
            }
        }
    }

    let isomorphic_components = components.len() >= 2 && {
        let first = induced_subgraph(graph, &components[0]);
        components[1..].iter().all(|component| {
            first
                .is_isomorphic_to(&induced_subgraph(graph, component))
                .is_some()
        })
    };

    HierarchicalDecomposition {
        components,
        is_disconnected,
        levels: levels.into_values().collect(),
        isomorphic_components,
    }
}

/// Find a cycle in a graph (directed dependency edges, or an undirected graph
/// with parent edges excluded). Returns the closed node walk when one exists.
pub fn find_cycle(graph: &Graph) -> Option<Vec<String>> {
    let mut color: BTreeMap<String, u8> = BTreeMap::new();
    for start in graph.nodes() {
        if color.get(&start).copied().unwrap_or(0) != 0 {
            continue;
        }
        color.insert(start.clone(), 1);
        let mut path = vec![start.clone()];
        let mut stack: Vec<(String, usize, Option<String>)> = vec![(start, 0, None)];
        while let Some((node, index, parent)) = stack.last().cloned() {
            let neighbors = graph.neighbors(&node);
            if index >= neighbors.len() {
                color.insert(node, 2);
                stack.pop();
                path.pop();
                continue;
            }
            if let Some(frame) = stack.last_mut() {
                frame.1 += 1;
            }
            let next = neighbors[index].clone();
            if !graph.is_directed() && parent.as_deref() == Some(next.as_str()) {
                continue;
            }
            match color.get(&next).copied().unwrap_or(0) {
                1 => {
                    let position = path.iter().position(|entry| entry == &next).unwrap_or(0);
                    let mut cycle = path[position..].to_vec();
                    cycle.push(next);
                    return Some(cycle);
                }
                0 => {
                    color.insert(next.clone(), 1);
                    path.push(next.clone());
                    stack.push((next, 0, Some(node)));
                }
                _ => {}
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Recursion equation analysis (well-foundedness / circularity guard)
// ---------------------------------------------------------------------------

/// Verdict of the non-circularity guard on a recursive definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CircularityAnalysis {
    /// A cycle, non-decreasing call, or ungrounded recursion was detected.
    pub circular_detected: bool,
    /// The recursion is well founded.
    pub well_founded: bool,
    /// Every required base case is available.
    pub base_cases_verified: bool,
    /// Human-readable verdict.
    pub detail: String,
    /// Base indices required by the deepest recursive call.
    pub required_base_indices: Vec<i64>,
    /// Required base indices that were not supplied.
    pub missing_base_indices: Vec<i64>,
    /// Call shifts (`1` for `a(n-1)`), in discovery order.
    pub shifts: Vec<i64>,
}

impl CircularityAnalysis {
    fn empty() -> Self {
        Self {
            circular_detected: false,
            well_founded: true,
            base_cases_verified: false,
            detail: "No recursive definition detected.".to_owned(),
            required_base_indices: Vec::new(),
            missing_base_indices: Vec::new(),
            shifts: Vec::new(),
        }
    }
}

/// Split comma-separated clauses at top level (outside parentheses/brackets).
pub fn split_top_level_clauses(text: &str) -> Vec<String> {
    let mut clauses = Vec::new();
    let mut depth: i64 = 0;
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                let part = text[start..index].trim();
                if !part.is_empty() {
                    clauses.push(part.to_owned());
                }
                start = index + 1;
            }
            _ => {}
        }
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        clauses.push(tail.to_owned());
    }
    clauses
}

/// Parse `name(<integer>)` used by base-case clauses.
fn parse_indexed_lhs(text: &str) -> Option<(String, i64)> {
    let text = text.trim();
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close <= open {
        return None;
    }
    let name = text[..open].trim();
    if name.is_empty() || !name.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
        return None;
    }
    let index: i64 = text[open + 1..close].trim().parse().ok()?;
    if !text[close + 1..].trim().is_empty() {
        return None;
    }
    Some((name.to_owned(), index))
}

/// Parse `name(<symbol>)` for a recursive left-hand side.
fn parse_symbolic_lhs(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close <= open {
        return None;
    }
    let name = text[..open].trim();
    let argument = text[open + 1..close].trim();
    if name.is_empty()
        || argument.is_empty()
        || !name.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
        || !argument.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
        || !argument.chars().next()?.is_alphabetic()
    {
        return None;
    }
    Some((name.to_owned(), argument.to_owned()))
}

fn explicit_base_cases(clauses: &[String]) -> BTreeMap<(String, i64), BigRational> {
    let mut bases = BTreeMap::new();
    for clause in clauses {
        let Ok((lhs, rhs)) = split_equation(clause) else {
            continue;
        };
        let Some(rhs) = rhs else {
            continue;
        };
        let Some((name, index)) = parse_indexed_lhs(&lhs) else {
            continue;
        };
        if let Ok(value) = scalar_rational(&rhs) {
            bases.insert((name, index), value);
        }
    }
    bases
}

/// Guard a recursive definition against circularity.
///
/// `expression` may be a single equation (`a(n) = a(n-1) + a(n-2)`) or a
/// comma-separated list whose first clause is the definition and whose
/// remaining clauses are explicit base cases. `sequence` supplies the initial
/// terms when no explicit base cases are given.
pub fn analyze_recursion_equation(
    expression: &str,
    sequence: &[BigRational],
    explicit_bases: &BTreeMap<(String, i64), BigRational>,
) -> CircularityAnalysis {
    let clauses = if expression.matches('=').count() > 1 {
        split_top_level_clauses(expression)
    } else {
        vec![expression.trim().to_owned()]
    };
    let Some(main_clause) = clauses.first() else {
        return CircularityAnalysis::empty();
    };
    let Ok((lhs_text, rhs_text)) = split_equation(main_clause) else {
        return CircularityAnalysis::empty();
    };
    let Some(rhs_text) = rhs_text else {
        return CircularityAnalysis::empty();
    };

    let calls = recurrence_calls(&rhs_text);
    if calls.is_empty() {
        return CircularityAnalysis::empty();
    }

    let Some((function, index_variable)) = parse_symbolic_lhs(&lhs_text).or_else(|| {
        calls
            .first()
            .map(|call| (call.func.clone(), call.index_var.clone()))
    }) else {
        return CircularityAnalysis::empty();
    };

    let own_calls: Vec<i64> = calls
        .iter()
        .filter(|call| call.func == function && call.index_var == index_variable)
        .map(|call| call.offset)
        .collect();
    if own_calls.is_empty() {
        return CircularityAnalysis::empty();
    }

    let mut shifts = Vec::new();
    let mut non_decreasing = false;
    for offset in &own_calls {
        shifts.push(offset.saturating_neg());
        if *offset >= 0 {
            non_decreasing = true;
        }
    }
    // A call like `T(n) = T(n - 10^9) + 1` would otherwise materialise a
    // billion-entry base-case list. The shift itself is still reported, but
    // only the first `MAX_RECURSION_STEP` base indices are enumerated.
    let max_step = shifts
        .iter()
        .copied()
        .filter(|shift| *shift > 0)
        .max()
        .unwrap_or(1)
        .min(MAX_RECURSION_STEP);
    let required_base_indices: Vec<i64> = (0..max_step).collect();

    let mut provided: BTreeMap<i64, BigRational> = BTreeMap::new();
    for ((name, index), value) in explicit_bases {
        if name == &function {
            provided.insert(*index, value.clone());
        }
    }
    for (index, value) in sequence.iter().enumerate() {
        provided
            .entry(index as i64)
            .or_insert_with(|| value.clone());
    }
    let missing_base_indices: Vec<i64> = required_base_indices
        .iter()
        .copied()
        .filter(|index| !provided.contains_key(index))
        .collect();

    if non_decreasing {
        return CircularityAnalysis {
            circular_detected: true,
            well_founded: false,
            base_cases_verified: false,
            detail: format!(
                "Circular or non-well-founded definition {main_clause}: a recursive call does not strictly decrease the index."
            ),
            required_base_indices,
            missing_base_indices,
            shifts,
        };
    }
    if !missing_base_indices.is_empty() {
        return CircularityAnalysis {
            circular_detected: true,
            well_founded: false,
            base_cases_verified: false,
            detail: format!(
                "Ungrounded self-reference {main_clause}: missing base case(s) for n = {missing_base_indices:?}."
            ),
            required_base_indices,
            missing_base_indices,
            shifts,
        };
    }
    CircularityAnalysis {
        circular_detected: false,
        well_founded: true,
        base_cases_verified: true,
        detail: format!(
            "Well-founded recursion {main_clause} with base cases {required_base_indices:?} and shifts {shifts:?}."
        ),
        required_base_indices,
        missing_base_indices,
        shifts,
    }
}

// ---------------------------------------------------------------------------
// Aggregated Module E analysis
// ---------------------------------------------------------------------------

/// Inputs accepted by [`analyze_recursion`]. All fields are optional; at
/// least one should be provided.
#[derive(Clone, Debug, Default)]
pub struct RecursionInput {
    /// Sequence terms (exact rationals).
    pub sequence: Option<Vec<BigRational>>,
    /// Recursive equation text (may contain comma-separated base cases).
    pub expression: Option<String>,
    /// Exact matrix for self-similarity analysis.
    pub matrix: Option<Matrix>,
    /// Graph for hierarchical decomposition.
    pub graph: Option<Graph>,
    /// Maximum recurrence order (defaults to [`DEFAULT_MAX_ORDER`]).
    pub max_order: Option<usize>,
}

/// Unified Module E output.
#[derive(Clone, Debug, PartialEq)]
pub struct RecursionAnalysisResult {
    /// Aggregate status (`REFUTED` on circularity, `CANDIDATE` on findings).
    pub verification_status: VerificationStatus,
    /// Circularity guard verdict.
    pub circular_detected: bool,
    /// Well-foundedness verdict.
    pub well_founded: bool,
    /// Base cases verified.
    pub base_cases_verified: bool,
    /// Detailed circularity analysis.
    pub circularity: CircularityAnalysis,
    /// Detected linear recurrence.
    pub linear_recurrence: Option<LinearRecurrenceResult>,
    /// Finite-difference analysis.
    pub finite_differences: Option<FiniteDifferenceResult>,
    /// Fixed-point analysis.
    pub fixed_point: Option<FixedPointResult>,
    /// Matrix self-similarity analysis.
    pub matrix_structure: Option<MatrixSelfSimilarityResult>,
    /// AST subexpression repetition.
    pub subexpression_repetition: Option<SubexpressionRepetition>,
    /// Graph hierarchical decomposition.
    pub graph_decomposition: Option<HierarchicalDecomposition>,
    /// Candidate results (always `CANDIDATE` or lower).
    pub candidates: Vec<CandidateResult>,
    /// Supporting evidence.
    pub evidence: Vec<EvidenceItem>,
    /// Explanations.
    pub explanations: Vec<String>,
    /// Limitations.
    pub limitations: Vec<String>,
    /// Number of evaluated items.
    pub iterations: usize,
}

fn metadata(entries: Vec<(&str, Value)>) -> JsonMap {
    json_map(entries)
}

// A private constructor for the many-field `CandidateResult` DTO; grouping the
// arguments into a spec struct would only move the same data around.
#[allow(clippy::too_many_arguments)]
fn candidate(
    id: &str,
    title: &str,
    domain: &str,
    expression: &str,
    canonical_form: &str,
    score: f64,
    holding_conditions: Vec<String>,
    extra: Vec<(&str, Value)>,
) -> CandidateResult {
    CandidateResult {
        id: id.to_owned(),
        title: title.to_owned(),
        domain: domain.to_owned(),
        expression: expression.to_owned(),
        canonical_form: canonical_form.to_owned(),
        score,
        verification_status: VerificationStatus::Candidate,
        holding_conditions,
        formalizable_lean: None,
        metadata: metadata(extra),
    }
}

fn fixed_point_candidates(fixed_point: &FixedPointResult, out: &mut Vec<CandidateResult>) {
    out.push(candidate(
        "fixed_point_equation",
        &format!("Fixed-Point Equation {}", fixed_point.equation),
        "recursion",
        &fixed_point.equation,
        &fixed_point.rhs_expression,
        0.84,
        vec!["Banach contraction holds where |f'(x)| < 1".to_owned()],
        vec![
            ("fixed_points", json!(fixed_point.fixed_points)),
            (
                "contractive",
                json!(fixed_point.contractive_at_fixed_points),
            ),
        ],
    ));
}

fn sequence_candidates(
    linear: Option<&LinearRecurrenceResult>,
    differences: Option<&FiniteDifferenceResult>,
    out: &mut Vec<CandidateResult>,
    evidence: &mut Vec<EvidenceItem>,
    explanations: &mut Vec<String>,
) {
    if let Some(linear) = linear {
        explanations.push(format!(
            "Detected order-{} linear recurrence: {} (Hankel rank={}).",
            linear.order, linear.recurrence_equation, linear.hankel_rank
        ));
        evidence.push(EvidenceItem {
            kind: "linear_recurrence_hankel_rref".to_owned(),
            description: format!(
                "Exact QQ Hankel/RREF and Berlekamp-Massey verified over {} terms.",
                linear.verified_terms
            ),
            symbolic_check: Some(true),
            numerical_trials: Some(linear.verified_terms as u64),
            counterexample: None,
            data: metadata(vec![
                ("order", json!(linear.order)),
                (
                    "coefficients",
                    json!(
                        linear
                            .coefficients
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                    ),
                ),
                ("hankel_rank", json!(linear.hankel_rank)),
                (
                    "characteristic_polynomial",
                    json!(linear.characteristic_polynomial),
                ),
            ]),
        });
        out.push(candidate(
            "linear_recurrence",
            &format!("Order-{} Linear Recurrence", linear.order),
            "recursion",
            &linear.recurrence_equation,
            &linear.characteristic_polynomial,
            0.95,
            std::iter::once(format!("n >= {}", linear.order))
                .chain(linear.base_cases.iter().cloned())
                .collect(),
            vec![
                (
                    "coefficients",
                    json!(
                        linear
                            .coefficients
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                    ),
                ),
                (
                    "generating_function_numerator",
                    json!(linear.generating_function_numerator),
                ),
                (
                    "generating_function_denominator",
                    json!(linear.generating_function_denominator),
                ),
            ],
        ));
        if let (Some(numerator), Some(denominator)) = (
            &linear.generating_function_numerator,
            &linear.generating_function_denominator,
        ) {
            out.push(candidate(
                "generating_function",
                "Rational Generating Function",
                "recursion",
                &format!("G(x) = ({numerator})/({denominator})"),
                &format!("({numerator})/({denominator})"),
                0.92,
                vec!["formal power series |x| < convergence_radius".to_owned()],
                Vec::new(),
            ));
        }
    }
    if let Some(differences) = differences
        && let Some(closed_form) = &differences.polynomial_closed_form
    {
        let degree = differences.degree.unwrap_or(0);
        explanations.push(format!(
            "Finite-difference table vanishes at order {}; polynomial closed form: a(n) = {closed_form}.",
            degree + 1
        ));
        evidence.push(EvidenceItem {
            kind: "finite_difference_table".to_owned(),
            description: format!(
                "Degree-{degree} polynomial verified over {} terms.",
                differences.verified_terms
            ),
            symbolic_check: Some(true),
            numerical_trials: Some(differences.verified_terms as u64),
            counterexample: None,
            data: metadata(vec![("degree", json!(degree))]),
        });
        out.push(candidate(
            "polynomial_finite_diff",
            &format!("Degree-{degree} Polynomial Closed Form"),
            "recursion",
            &format!("a(n) = {closed_form}"),
            closed_form,
            0.94,
            vec!["n >= 0".to_owned()],
            Vec::new(),
        ));
    }
}

fn matrix_candidates(
    structure: &MatrixSelfSimilarityResult,
    out: &mut Vec<CandidateResult>,
    evidence: &mut Vec<EvidenceItem>,
    explanations: &mut Vec<String>,
) {
    if structure.is_block_diagonal_reducible {
        explanations.push(format!(
            "Matrix decomposes into {} independent block components: {:?}.",
            structure.connected_components.len(),
            structure.connected_components
        ));
        out.push(candidate(
            "matrix_block_decomposition",
            "Block-Diagonal Matrix Decomposition",
            "matrix",
            &format!("blocks={:?}", structure.connected_components),
            &format!("{:?}", structure.connected_components),
            0.88,
            vec!["invariant under block permutation".to_owned()],
            vec![
                (
                    "strictly_block_diagonal",
                    json!(structure.is_strictly_block_diagonal),
                ),
                (
                    "identical_diagonal_blocks",
                    json!(structure.identical_diagonal_blocks),
                ),
            ],
        ));
    }
    if let Some(kronecker) = &structure.kronecker_factorization {
        explanations.push(format!(
            "Matrix admits exact Kronecker self-similar factorization ({}x{}) kron ({}x{}).",
            kronecker.outer_dim, kronecker.outer_dim, kronecker.inner_dim, kronecker.inner_dim
        ));
        out.push(candidate(
            "matrix_kronecker_self_similar",
            "Kronecker Product Self-Similar Structure",
            "matrix",
            &format!(
                "A({}x{}) kron B({}x{})",
                kronecker.outer_dim, kronecker.outer_dim, kronecker.inner_dim, kronecker.inner_dim
            ),
            "kronecker",
            0.92,
            Vec::new(),
            vec![
                ("outer_dim", json!(kronecker.outer_dim)),
                ("inner_dim", json!(kronecker.inner_dim)),
            ],
        ));
    }
    if structure.companion_structure {
        explanations
            .push("Matrix exhibits linear recurrence companion shift structure.".to_owned());
        out.push(candidate(
            "matrix_companion_structure",
            "Recurrence Companion Matrix",
            "matrix",
            &format!("{}x{} companion operator", structure.rows, structure.cols),
            "companion_matrix",
            0.85,
            Vec::new(),
            Vec::new(),
        ));
    }
    evidence.push(EvidenceItem {
        kind: "matrix_self_similarity".to_owned(),
        description:
            "Analyzed matrix support components, Kronecker blocks, and companion structure."
                .to_owned(),
        symbolic_check: Some(true),
        numerical_trials: None,
        counterexample: None,
        data: metadata(vec![
            ("rows", json!(structure.rows)),
            ("cols", json!(structure.cols)),
            (
                "block_diagonal_reducible",
                json!(structure.is_block_diagonal_reducible),
            ),
        ]),
    });
}

/// Run the full Module E analysis over any combination of inputs.
pub fn analyze_recursion(input: &RecursionInput) -> RecursionAnalysisResult {
    let max_order = input
        .max_order
        .unwrap_or(DEFAULT_MAX_ORDER)
        .clamp(1, MAX_ORDER_CAP);
    let sequence = input.sequence.clone().unwrap_or_default();
    let mut candidates = Vec::new();
    let mut evidence = Vec::new();
    let mut explanations = Vec::new();
    let mut limitations = Vec::new();
    let mut iterations = 0usize;

    let mut linear = None;
    let mut differences = None;
    if !sequence.is_empty() {
        iterations += sequence.len();
        linear = detect_linear_recurrence(&sequence, max_order);
        differences = compute_finite_differences(&sequence, max_order);
        sequence_candidates(
            linear.as_ref(),
            differences.as_ref(),
            &mut candidates,
            &mut evidence,
            &mut explanations,
        );
        if linear.is_none()
            && differences
                .as_ref()
                .is_none_or(|result| result.polynomial_closed_form.is_none())
        {
            limitations.push(format!(
                "No exact constant-coefficient linear recurrence (order <= {max_order}) or polynomial form detected over {} terms.",
                sequence.len()
            ));
        }
    }

    let mut circularity = CircularityAnalysis::empty();
    let mut fixed_point = None;
    let mut subexpression_repetition = None;
    if let Some(expression) = input.expression.as_deref().map(str::trim)
        && !expression.is_empty()
    {
        iterations += 1;
        let bases = explicit_base_cases(&split_top_level_clauses(expression));
        circularity = analyze_recursion_equation(expression, &sequence, &bases);
        if circularity.circular_detected {
            explanations.push(circularity.detail.clone());
            evidence.push(EvidenceItem {
                kind: "circular_recursion_check".to_owned(),
                description: circularity.detail.clone(),
                symbolic_check: Some(circularity.well_founded),
                numerical_trials: None,
                counterexample: None,
                data: metadata(vec![
                    ("shifts", json!(circularity.shifts)),
                    (
                        "missing_base_indices",
                        json!(circularity.missing_base_indices),
                    ),
                ]),
            });
        } else if circularity.base_cases_verified {
            explanations.push(circularity.detail.clone());
            evidence.push(EvidenceItem {
                kind: "base_case_verification".to_owned(),
                description:
                    "All required base cases verified and recursive steps strictly decrease the index."
                        .to_owned(),
                symbolic_check: Some(true),
                numerical_trials: None,
                counterexample: None,
                data: metadata(vec![
                    (
                        "required_indices",
                        json!(circularity.required_base_indices),
                    ),
                    ("shifts", json!(circularity.shifts)),
                ]),
            });
        }

        let clauses = if expression.matches('=').count() > 1 {
            split_top_level_clauses(expression)
        } else {
            vec![expression.to_owned()]
        };
        let main_clause = clauses.first().map(String::as_str).unwrap_or(expression);
        if let Ok((lhs, rhs)) = split_equation(main_clause) {
            match rhs {
                None => {
                    if let Ok(parsed) = lhs.parse::<Expr>() {
                        subexpression_repetition = Some(analyze_subexpression_repetition(&parsed));
                        if let Some(result) = analyze_fixed_point(&parsed) {
                            explanations.push(format!(
                                "Interpreted expression as fixed-point equation {}.",
                                result.equation
                            ));
                            fixed_point_candidates(&result, &mut candidates);
                            fixed_point = Some(result);
                        }
                    }
                }
                Some(rhs_text) => {
                    if let Ok(parsed_rhs) = rhs_text.parse::<Expr>() {
                        if let Ok(parsed_lhs) = lhs.parse::<Expr>()
                            && let Expr::Symbol(variable) = parsed_lhs
                        {
                            let difference = Expr::binary(
                                BinaryOp::Sub,
                                parsed_rhs.clone(),
                                Expr::symbol(variable.clone()),
                            );
                            if let Some(poly) = Poly::from_expr_auto(&difference)
                                && let Some(constant) = poly.constant_value()
                            {
                                circularity.circular_detected = true;
                                circularity.well_founded = false;
                                circularity.detail = if constant.is_zero() {
                                    format!(
                                        "Circular tautology {main_clause} provides no well-founded reduction."
                                    )
                                } else {
                                    format!(
                                        "Inconsistent self-referential equation {main_clause}: {constant} = 0 has no solution."
                                    )
                                };
                            }
                            if let Some(result) = analyze_fixed_point_in(&parsed_rhs, &variable) {
                                fixed_point_candidates(&result, &mut candidates);
                                fixed_point = Some(result);
                            }
                        }
                        subexpression_repetition =
                            Some(analyze_subexpression_repetition(&parsed_rhs));
                    }
                }
            }
        }
    }

    let mut matrix_structure = None;
    if let Some(matrix) = input.matrix.as_ref() {
        iterations += matrix.len();
        let result = analyze_matrix_self_similarity(matrix);
        matrix_candidates(&result, &mut candidates, &mut evidence, &mut explanations);
        matrix_structure = Some(result);
    }

    let mut graph_decomposition = None;
    if let Some(graph) = input.graph.as_ref() {
        iterations += graph.node_count();
        let decomposition = decompose_graph(graph);
        if decomposition.is_disconnected {
            explanations.push(format!(
                "Graph decomposes into {} components (isomorphic: {}).",
                decomposition.components.len(),
                decomposition.isomorphic_components
            ));
        }
        if let Some(cycle) = find_cycle(graph) {
            explanations.push(format!("Dependency cycle detected: {}", cycle.join(" -> ")));
        }
        graph_decomposition = Some(decomposition);
    }

    if input.sequence.is_none()
        && input.expression.is_none()
        && input.matrix.is_none()
        && input.graph.is_none()
    {
        limitations.push(
            "No sequence, expression, matrix, or graph was provided for recursive analysis."
                .to_owned(),
        );
    }

    let verification_status = if circularity.circular_detected {
        VerificationStatus::Refuted
    } else if candidates.is_empty() {
        VerificationStatus::Inconclusive
    } else {
        VerificationStatus::Candidate
    };

    RecursionAnalysisResult {
        verification_status,
        circular_detected: circularity.circular_detected,
        well_founded: circularity.well_founded,
        base_cases_verified: circularity.base_cases_verified,
        circularity,
        linear_recurrence: linear,
        finite_differences: differences,
        fixed_point,
        matrix_structure,
        subexpression_repetition,
        graph_decomposition,
        candidates,
        evidence,
        explanations,
        limitations,
        iterations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(numerator: i64, denominator: i64) -> BigRational {
        BigRational::new(BigInt::from(numerator), BigInt::from(denominator))
    }

    fn rational(value: i64) -> BigRational {
        BigRational::from_integer(BigInt::from(value))
    }

    fn sequence(values: &[i64]) -> Vec<BigRational> {
        values.iter().map(|&value| rational(value)).collect()
    }

    fn matrix(rows: &[&[i64]]) -> Matrix {
        rows.iter()
            .map(|row| row.iter().map(|&value| rational(value)).collect())
            .collect()
    }

    #[test]
    fn fibonacci_recurrence_is_detected() {
        let fib = sequence(&[1, 1, 2, 3, 5, 8, 13, 21]);
        let result = detect_linear_recurrence(&fib, 6).unwrap();
        assert_eq!(result.order, 2);
        assert_eq!(result.coefficients, vec![rational(1), rational(1)]);
        assert_eq!(result.constant_term, None);
        assert_eq!(result.hankel_rank, 2);
        assert_eq!(result.recurrence_equation, "a(n) = a(n - 1) + a(n - 2)");
        assert_eq!(result.characteristic_polynomial, "t^2 - t - 1");
        assert_eq!(result.verified_terms, 8);
        assert_eq!(result.base_cases, vec!["a(0) = 1", "a(1) = 1"]);
        assert_eq!(
            result.generating_function_denominator.as_deref(),
            Some("-x^2 - x + 1")
        );
        assert_eq!(result.generating_function_numerator.as_deref(), Some("1"));
    }

    #[test]
    fn geometric_and_constant_sequences_are_detected() {
        let powers = sequence(&[1, 3, 9, 27, 81, 243]);
        let result = detect_linear_recurrence(&powers, 4).unwrap();
        assert_eq!(result.order, 1);
        assert_eq!(result.coefficients, vec![rational(3)]);
        assert_eq!(result.characteristic_polynomial, "t - 3");

        let constant = sequence(&[7, 7, 7, 7]);
        let result = detect_linear_recurrence(&constant, 2).unwrap();
        assert_eq!(result.order, 1);
        assert_eq!(result.coefficients, vec![rational(1)]);

        let zeros = sequence(&[0, 0, 0, 0]);
        let result = detect_linear_recurrence(&zeros, 2).unwrap();
        assert_eq!(result.recurrence_equation, "a(n) = 0");
        assert_eq!(result.hankel_rank, 0);
    }

    #[test]
    fn rational_sequences_are_solved_exactly() {
        // a(n) = a(n-1)/2 with a(0) = 1.
        let values = vec![q(1, 1), q(1, 2), q(1, 4), q(1, 8), q(1, 16)];
        let result = detect_linear_recurrence(&values, 4).unwrap();
        assert_eq!(result.order, 1);
        assert_eq!(result.coefficients, vec![q(1, 2)]);

        // Affine iteration a(n) = 1/2 + a(n-1)/2 (fixed point 1): 1/2, 3/4, 7/8...
        let affine = vec![q(1, 2), q(3, 4), q(7, 8), q(15, 16), q(31, 32), q(63, 64)];
        let result = detect_linear_recurrence(&affine, 4).unwrap();
        assert_eq!(result.order, 1);
        assert_eq!(result.coefficients, vec![q(1, 2)]);
        assert_eq!(result.constant_term, Some(q(1, 2)));
    }

    #[test]
    fn higher_order_homogeneous_recurrences_are_recovered() {
        // Tribonacci: a(n) = a(n-1) + a(n-2) + a(n-3).
        let tribonacci = sequence(&[0, 0, 1, 1, 2, 4, 7, 13, 24, 44]);
        let result = detect_linear_recurrence(&tribonacci, 6).unwrap();
        assert_eq!(result.order, 3);
        assert_eq!(
            result.coefficients,
            vec![rational(1), rational(1), rational(1)]
        );
        assert_eq!(result.constant_term, None);
        assert_eq!(result.characteristic_polynomial, "t^3 - t^2 - t - 1");
        assert_eq!(
            result.recurrence_equation,
            "a(n) = a(n - 1) + a(n - 2) + a(n - 3)"
        );

        // Padovan: a(n) = a(n-2) + a(n-3).
        let padovan = sequence(&[1, 1, 1, 2, 2, 3, 4, 5, 7, 9, 12]);
        let result = detect_linear_recurrence(&padovan, 6).unwrap();
        assert_eq!(result.order, 3);
        assert_eq!(
            result.coefficients,
            vec![rational(0), rational(1), rational(1)]
        );
        assert_eq!(result.constant_term, None);
        assert_eq!(result.recurrence_equation, "a(n) = a(n - 2) + a(n - 3)");

        // Perrin: same recurrence, different initial terms (3, 0, 2, ...).
        let perrin = sequence(&[3, 0, 2, 3, 2, 5, 5, 7, 10, 12, 17]);
        let result = detect_linear_recurrence(&perrin, 6).unwrap();
        assert_eq!(result.order, 3);
        assert_eq!(
            result.coefficients,
            vec![rational(0), rational(1), rational(1)]
        );
        assert_eq!(result.constant_term, None);
    }

    #[test]
    fn non_homogeneous_recurrences_are_recovered_exactly() {
        // a(n) = 2 a(n-1) + 1  (0, 1, 3, 7, 15, 31, ...).
        let doubling = sequence(&[0, 1, 3, 7, 15, 31]);
        let result = detect_linear_recurrence(&doubling, 4).unwrap();
        assert_eq!(result.order, 1);
        assert_eq!(result.coefficients, vec![rational(2)]);
        assert_eq!(result.constant_term, Some(rational(1)));
        assert_eq!(result.recurrence_equation, "a(n) = (2)*a(n - 1) + 1");
        assert_eq!(result.characteristic_polynomial, "t^2 - 3*t + 2");

        // a(n) = a(n-1) + n  <=>  a(n) = 2 a(n-1) - a(n-2) + 1
        // (triangular numbers 0, 1, 3, 6, 10, 15, ...).
        let triangular = sequence(&[0, 1, 3, 6, 10, 15]);
        let result = detect_linear_recurrence(&triangular, 4).unwrap();
        assert_eq!(result.order, 2);
        assert_eq!(result.coefficients, vec![rational(2), rational(-1)]);
        assert_eq!(result.constant_term, Some(rational(1)));
        assert_eq!(
            result.recurrence_equation,
            "a(n) = (2)*a(n - 1) - a(n - 2) + 1"
        );
        // Quadratics have a triple root at 1.
        assert_eq!(result.characteristic_polynomial, "t^3 - 3*t^2 + 3*t - 1");

        // A first-order affine map with a negative constant and fixed point 1.
        let shifted = sequence(&[2, 3, 5, 9, 17, 33]);
        let result = detect_linear_recurrence(&shifted, 4).unwrap();
        assert_eq!(result.order, 1);
        assert_eq!(result.coefficients, vec![rational(2)]);
        assert_eq!(result.constant_term, Some(rational(-1)));
        assert_eq!(result.recurrence_equation, "a(n) = (2)*a(n - 1) - 1");
    }

    #[test]
    fn short_sequences_are_not_overfitted() {
        assert!(detect_linear_recurrence(&sequence(&[2]), 6).is_none());
        // No order-1 or order-2 recurrence covers all five terms and
        // Berlekamp-Massey needs an order above the cap.
        assert!(detect_linear_recurrence(&sequence(&[1, 2, 5, 11, 27]), 2).is_none());
        assert!(detect_linear_recurrence(&sequence(&[1, 2, 4, 8, 16]), 6).is_some());
    }

    #[test]
    fn berlekamp_massey_matches_detected_recurrence() {
        let fib = sequence(&[0, 1, 1, 2, 3, 5, 8, 13, 21, 34]);
        assert_eq!(berlekamp_massey(&fib), vec![rational(1), rational(1)]);
        assert!(berlekamp_massey(&[]).is_empty());
    }

    #[test]
    fn finite_differences_recover_polynomials() {
        // n^2 + 2n + 1
        let squares = sequence(&[1, 4, 9, 16, 25, 36]);
        let result = compute_finite_differences(&squares, 6).unwrap();
        assert_eq!(result.degree, Some(2));
        assert_eq!(
            result.polynomial_closed_form.as_deref(),
            Some("n^2 + 2*n + 1")
        );
        assert_eq!(result.verified_terms, 6);
        assert_eq!(
            result.difference_table[0],
            vec!["1", "4", "9", "16", "25", "36"]
        );
        assert_eq!(result.difference_table[2], vec!["2", "2", "2", "2"]);

        let cubes = sequence(&[0, 1, 8, 27, 64, 125]);
        let result = compute_finite_differences(&cubes, 6).unwrap();
        assert_eq!(result.degree, Some(3));
        assert_eq!(result.polynomial_closed_form.as_deref(), Some("n^3"));

        // Fibonacci is not polynomial within the order bound.
        let fib = sequence(&[1, 1, 2, 3, 5, 8, 13, 21]);
        let result = compute_finite_differences(&fib, 4).unwrap();
        assert_eq!(result.degree, None);
        assert_eq!(result.polynomial_closed_form, None);
    }

    #[test]
    fn fixed_points_are_exact_and_contraction_is_decided() {
        // x = x^2 has fixed points 0 and 1; f'(0) = 0 (contractive), f'(1) = 2.
        let expr: Expr = "x^2".parse().unwrap();
        let result = analyze_fixed_point(&expr).unwrap();
        assert_eq!(result.variable, "x");
        assert_eq!(result.fixed_points, vec!["0", "1"]);
        assert_eq!(
            result.contractive_at_fixed_points,
            vec![Some(true), Some(false)]
        );
        assert_eq!(result.derivative_expression.as_deref(), Some("2 * x"));

        // x = x/2 + 1 has the fixed point 2, with |f'| = 1/2.
        let expr: Expr = "x/2 + 1".parse().unwrap();
        let result = analyze_fixed_point(&expr).unwrap();
        assert_eq!(result.fixed_points, vec!["2"]);
        assert_eq!(result.contractive_at_fixed_points, vec![Some(true)]);

        // Two free variables: no fixed-point analysis.
        let expr: Expr = "x + y".parse().unwrap();
        assert!(analyze_fixed_point(&expr).is_none());
    }

    #[test]
    fn block_diagonal_and_kronecker_structure() {
        // Support graph: 0 <-> 2 and 1 <-> 3.
        let block = matrix(&[&[0, 0, 1, 0], &[0, 0, 0, 1], &[1, 0, 0, 0], &[0, 1, 0, 0]]);
        let result = analyze_matrix_self_similarity(&block);
        assert!(result.is_square);
        assert_eq!(result.connected_components, vec![vec![0, 2], vec![1, 3]]);
        assert!(result.is_block_diagonal_reducible);
        // The components are not contiguous ranges.
        assert!(!result.is_strictly_block_diagonal);

        let contiguous = matrix(&[&[1, 0, 0], &[0, 2, 0], &[0, 0, 2]]);
        let result = analyze_matrix_self_similarity(&contiguous);
        assert!(result.is_strictly_block_diagonal);
        assert!(!result.identical_diagonal_blocks);

        let repeated = matrix(&[&[1, 0, 0, 0], &[0, 1, 0, 0], &[0, 0, 1, 0], &[0, 0, 0, 1]]);
        let result = analyze_matrix_self_similarity(&repeated);
        assert!(result.identical_diagonal_blocks);
        let kronecker = result.kronecker_factorization.unwrap();
        assert_eq!((kronecker.outer_dim, kronecker.inner_dim), (2, 2));
    }

    #[test]
    fn kronecker_factorization_is_exact() {
        // [[1,2],[3,4]] (x) [[1,0],[0,2]] = [[1,0,2,0],[0,2,0,4],[3,0,4,0],[0,6,0,8]]
        let product = matrix(&[&[1, 0, 2, 0], &[0, 2, 0, 4], &[3, 0, 4, 0], &[0, 6, 0, 8]]);
        let result = analyze_matrix_self_similarity(&product);
        let kronecker = result.kronecker_factorization.unwrap();
        assert_eq!(kronecker.inner_dim, 2);
        assert_eq!(kronecker.inner_block, matrix(&[&[1, 0], &[0, 2]]));
        assert_eq!(kronecker.outer_matrix, matrix(&[&[1, 2], &[3, 4]]));
    }

    #[test]
    fn companion_structure_is_recognized() {
        // Superdiagonal shift with coefficients in the last row.
        let companion = matrix(&[&[0, 1, 0], &[0, 0, 1], &[1, 1, 1]]);
        let result = analyze_matrix_self_similarity(&companion);
        assert!(result.companion_structure);
        let generic = matrix(&[&[1, 2], &[3, 4]]);
        assert!(!analyze_matrix_self_similarity(&generic).companion_structure);
    }

    #[test]
    fn subexpression_repetition_counts_repeated_subterms() {
        let expr: Expr = "(x + 1)*(x + 1) + (x + 1)".parse().unwrap();
        let result = analyze_subexpression_repetition(&expr);
        assert_eq!(result.total_subexpressions, expr.node_count());
        let x_plus_one = result
            .repeated
            .iter()
            .find(|(text, _)| text == "x + 1")
            .unwrap();
        assert_eq!(x_plus_one.1, 3);
        assert!(result.max_multiplicity >= 3);
        assert!(result.unique_subexpressions < result.total_subexpressions);
    }

    #[test]
    fn graph_decomposition_finds_components_and_self_similarity() {
        let mut graph = Graph::new(false);
        graph.add_unweighted_edge("a", "b");
        graph.add_unweighted_edge("c", "d");
        let decomposition = decompose_graph(&graph);
        assert!(decomposition.is_disconnected);
        assert_eq!(decomposition.components.len(), 2);
        assert!(decomposition.isomorphic_components);
        assert_eq!(
            decomposition.levels[0],
            vec!["a".to_owned(), "c".to_owned()]
        );

        let mut connected = Graph::new(false);
        connected.add_unweighted_edge("a", "b");
        connected.add_unweighted_edge("b", "c");
        let decomposition = decompose_graph(&connected);
        assert!(!decomposition.is_disconnected);
        assert_eq!(decomposition.levels.len(), 3);
    }

    #[test]
    fn graph_decomposition_weights_distinguish_components() {
        let weight = |value: i64| BigRational::from_integer(BigInt::from(value));
        let mut different = Graph::new(false);
        different.add_edge("a", "b", weight(2));
        different.add_edge("c", "d", weight(3));
        let decomposition = decompose_graph(&different);
        assert_eq!(decomposition.components.len(), 2);
        // Same support, different weights: the components are not isomorphic.
        assert!(!decomposition.isomorphic_components);

        let mut equal = Graph::new(false);
        equal.add_edge("a", "b", weight(2));
        equal.add_edge("c", "d", weight(2));
        assert!(decompose_graph(&equal).isomorphic_components);
    }

    #[test]
    fn cycle_guard_detects_dependency_cycles() {
        let mut dag = Graph::new(true);
        dag.add_unweighted_edge("a", "b");
        dag.add_unweighted_edge("b", "c");
        assert!(find_cycle(&dag).is_none());
        dag.add_unweighted_edge("c", "a");
        let cycle = find_cycle(&dag).unwrap();
        assert_eq!(cycle.first(), cycle.last());
        assert_eq!(cycle.len(), 4);

        let mut undirected = Graph::new(false);
        undirected.add_unweighted_edge("a", "b");
        assert!(find_cycle(&undirected).is_none());
        undirected.add_unweighted_edge("b", "c");
        undirected.add_unweighted_edge("c", "a");
        assert!(find_cycle(&undirected).is_some());
    }

    #[test]
    fn well_founded_recursion_requires_decreasing_calls_and_base_cases() {
        let fib: Vec<BigRational> = [0, 1, 1, 2, 3, 5].iter().map(|&v| rational(v)).collect();
        let analysis = analyze_recursion_equation("a(n) = a(n-1) + a(n-2)", &fib, &BTreeMap::new());
        assert!(!analysis.circular_detected);
        assert!(analysis.well_founded);
        assert!(analysis.base_cases_verified);
        assert_eq!(analysis.required_base_indices, vec![0, 1]);
        assert_eq!(analysis.shifts, vec![1, 2]);

        // No sequence and no explicit base cases: ungrounded.
        let analysis = analyze_recursion_equation("a(n) = a(n-1) + a(n-2)", &[], &BTreeMap::new());
        assert!(analysis.circular_detected);
        assert!(!analysis.well_founded);
        assert_eq!(analysis.missing_base_indices, vec![0, 1]);

        // Explicit base cases ground the recursion.
        let bases = BTreeMap::from([
            (("a".to_owned(), 0), rational(0)),
            (("a".to_owned(), 1), rational(1)),
        ]);
        let analysis = analyze_recursion_equation("a(n) = a(n-1) + a(n-2)", &[], &bases);
        assert!(analysis.base_cases_verified);

        // Non-decreasing call is circular.
        let analysis = analyze_recursion_equation(
            "a(n) = a(n+1) - 1",
            &sequence(&[0, 1, 2]),
            &BTreeMap::new(),
        );
        assert!(analysis.circular_detected);
        assert_eq!(analysis.shifts, vec![-1]);

        // Self-call at the same index is circular.
        let analysis =
            analyze_recursion_equation("a(n) = a(n) + 1", &sequence(&[0, 1, 2]), &BTreeMap::new());
        assert!(analysis.circular_detected);
    }

    #[test]
    fn huge_recursive_shifts_are_capped() {
        let analysis = analyze_recursion_equation("a(n) = a(n-100000) + 1", &[], &BTreeMap::new());
        assert_eq!(analysis.shifts, vec![100_000]);
        assert_eq!(
            analysis.required_base_indices.len(),
            MAX_RECURSION_STEP as usize
        );
        assert_eq!(analysis.required_base_indices.first(), Some(&0));
        assert_eq!(
            analysis.required_base_indices.last(),
            Some(&(MAX_RECURSION_STEP - 1))
        );
        assert_eq!(
            analysis.missing_base_indices.len(),
            MAX_RECURSION_STEP as usize
        );
        assert!(analysis.circular_detected);
    }

    #[test]
    fn indexed_base_clauses_are_parsed() {
        let clauses = split_top_level_clauses("a(n) = a(n-1) + a(n-2), a(0) = 1, a(1) = 1");
        assert_eq!(clauses.len(), 3);
        let bases = explicit_base_cases(&clauses);
        assert_eq!(bases.get(&("a".to_owned(), 0)), Some(&rational(1)));
        assert_eq!(bases.get(&("a".to_owned(), 1)), Some(&rational(1)));
        assert_eq!(parse_indexed_lhs("a(3)"), Some(("a".to_owned(), 3)));
        assert_eq!(parse_indexed_lhs("a(k)"), None);
        assert_eq!(
            split_top_level_clauses("f(x, y), g(x, y)"),
            vec!["f(x, y)", "g(x, y)"]
        );
    }

    #[test]
    fn aggregate_analysis_combines_all_inputs() {
        let input = RecursionInput {
            sequence: Some(sequence(&[1, 4, 9, 16, 25, 36])),
            expression: Some("a(n) = a(n-1) + a(n-2), a(0) = 1, a(1) = 1".to_owned()),
            matrix: Some(matrix(&[&[1, 0], &[0, 2]])),
            graph: Some({
                let mut graph = Graph::new(false);
                graph.add_unweighted_edge("a", "b");
                graph.add_unweighted_edge("c", "d");
                graph
            }),
            max_order: Some(6),
        };
        let result = analyze_recursion(&input);
        assert_eq!(result.verification_status, VerificationStatus::Candidate);
        assert!(result.linear_recurrence.is_some());
        assert!(result.finite_differences.is_some());
        assert!(result.matrix_structure.is_some());
        assert!(result.graph_decomposition.is_some());
        assert!(result.subexpression_repetition.is_some());
        assert!(!result.candidates.is_empty());
        assert!(!result.evidence.is_empty());
        assert!(result.iterations > 0);
        assert!(
            result
                .candidates
                .iter()
                .all(|candidate| candidate.verification_status == VerificationStatus::Candidate)
        );
    }

    #[test]
    fn fixed_point_and_tautology_guard() {
        let result = analyze_recursion(&RecursionInput {
            expression: Some("x = x".to_owned()),
            ..RecursionInput::default()
        });
        assert!(result.circular_detected);
        assert_eq!(result.verification_status, VerificationStatus::Refuted);

        let result = analyze_recursion(&RecursionInput {
            expression: Some("x = x + 1".to_owned()),
            ..RecursionInput::default()
        });
        assert!(result.circular_detected);
        assert!(!result.well_founded);

        let result = analyze_recursion(&RecursionInput {
            expression: Some("x = x^2".to_owned()),
            ..RecursionInput::default()
        });
        assert!(!result.circular_detected);
        let fixed_point = result.fixed_point.unwrap();
        assert_eq!(fixed_point.fixed_points, vec!["0", "1"]);
        assert_eq!(result.verification_status, VerificationStatus::Candidate);
    }

    #[test]
    fn empty_input_is_inconclusive() {
        let result = analyze_recursion(&RecursionInput::default());
        assert_eq!(result.verification_status, VerificationStatus::Inconclusive);
        assert_eq!(result.limitations.len(), 1);
        assert!(result.candidates.is_empty());
    }

    #[test]
    fn rational_root_search_limits_are_respected() {
        // x = x^2 + 1 has no rational fixed point: the solver reports none.
        let expr: Expr = "x^2 + 1".parse().unwrap();
        let result = analyze_fixed_point(&expr).unwrap();
        assert!(result.fixed_points.is_empty());
        assert!(result.contractive_at_fixed_points.is_empty());
    }
}
