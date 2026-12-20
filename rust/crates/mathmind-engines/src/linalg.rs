//! Exact dense linear algebra over [`BigRational`], with a `GF(p)` nullspace
//! used by the modular invariant search.
//!
//! Matrices are row-major `Vec<Vec<BigRational>>`. Every routine is exact and
//! deterministic; the only floating-point code is the Jacobi eigenvalue
//! routine, which is explicitly labelled approximate by its callers.

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};

/// Dense matrix over the rationals.
pub type Matrix = Vec<Vec<BigRational>>;

/// Maximum matrix order accepted by super-cubic exact routines such as
/// [`charpoly`] and [`pow`].
///
/// Larger inputs are refused (`None`) instead of risking unbounded
/// big-rational blow-up.
pub const MAX_EXACT_MATRIX_DIMENSION: usize = 32;

/// Maximum exponent unfolded by [`pow`].
pub const MAX_MATRIX_POWER: u32 = 64;

/// Definiteness classification of a symmetric matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Definiteness {
    /// All eigenvalues strictly positive.
    PositiveDefinite,
    /// All eigenvalues strictly negative.
    NegativeDefinite,
    /// All eigenvalues non-negative.
    PositiveSemidefinite,
    /// All eigenvalues non-positive.
    NegativeSemidefinite,
    /// Mixed signs.
    Indefinite,
    /// The zero matrix.
    Zero,
    /// Could not be classified exactly.
    Unclassified,
}

impl Definiteness {
    /// Stable snake-case label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PositiveDefinite => "positive_definite",
            Self::NegativeDefinite => "negative_definite",
            Self::PositiveSemidefinite => "positive_semidefinite",
            Self::NegativeSemidefinite => "negative_semidefinite",
            Self::Indefinite => "indefinite",
            Self::Zero => "zero_hessian",
            Self::Unclassified => "unclassified",
        }
    }
}

fn rational(value: i64) -> BigRational {
    BigRational::from_integer(BigInt::from(value))
}

/// Matrix with `rows` rows and `cols` columns of zeros.
pub fn zeros(rows: usize, cols: usize) -> Matrix {
    vec![vec![BigRational::zero(); cols]; rows]
}

/// Identity matrix of the given order.
pub fn identity(n: usize) -> Matrix {
    let mut matrix = zeros(n, n);
    for (index, row) in matrix.iter_mut().enumerate() {
        row[index] = BigRational::one();
    }
    matrix
}

/// Number of rows (`0` for an empty matrix).
pub fn rows(matrix: &Matrix) -> usize {
    matrix.len()
}

/// Number of columns (`0` for an empty matrix).
pub fn cols(matrix: &Matrix) -> usize {
    matrix.first().map_or(0, Vec::len)
}

/// Whether every entry is zero.
pub fn is_zero(matrix: &Matrix) -> bool {
    matrix.iter().flatten().all(Zero::is_zero)
}

/// Transpose.
///
/// Ragged rows are tolerated: entries outside the declared `rows x cols`
/// shape are dropped instead of panicking.
pub fn transpose(matrix: &Matrix) -> Matrix {
    let mut result = zeros(cols(matrix), rows(matrix));
    for (i, row) in matrix.iter().enumerate() {
        for (j, value) in row.iter().enumerate() {
            if let Some(target_row) = result.get_mut(j)
                && let Some(slot) = target_row.get_mut(i)
            {
                *slot = value.clone();
            }
        }
    }
    result
}

/// Matrix sum (dimensions must match).
pub fn add(left: &Matrix, right: &Matrix) -> Matrix {
    left.iter()
        .zip(right)
        .map(|(left_row, right_row)| left_row.iter().zip(right_row).map(|(a, b)| a + b).collect())
        .collect()
}

/// Matrix difference (dimensions must match).
pub fn sub(left: &Matrix, right: &Matrix) -> Matrix {
    left.iter()
        .zip(right)
        .map(|(left_row, right_row)| left_row.iter().zip(right_row).map(|(a, b)| a - b).collect())
        .collect()
}

/// Scalar multiple.
pub fn scale(matrix: &Matrix, factor: &BigRational) -> Matrix {
    matrix
        .iter()
        .map(|row| row.iter().map(|value| value * factor).collect())
        .collect()
}

/// Matrix product.
///
/// Rows of `right` beyond the number of columns of `left` are ignored, and
/// missing rows are treated as zero, so mismatched shapes never panic.
pub fn mul(left: &Matrix, right: &Matrix) -> Matrix {
    let inner = cols(left);
    let mut result = zeros(rows(left), cols(right));
    for (i, left_row) in left.iter().enumerate() {
        for (k, left_value) in left_row.iter().enumerate().take(inner) {
            if left_value.is_zero() {
                continue;
            }
            let Some(right_row) = right.get(k) else {
                continue;
            };
            for (j, right_value) in right_row.iter().enumerate() {
                if !right_value.is_zero()
                    && let Some(slot) = result.get_mut(i).and_then(|row| row.get_mut(j))
                {
                    *slot += left_value * right_value;
                }
            }
        }
    }
    result
}

/// Matrix power (non-negative exponent), by repeated squaring.
///
/// Returns `None` when the matrix exceeds [`MAX_EXACT_MATRIX_DIMENSION`] or
/// the exponent exceeds [`MAX_MATRIX_POWER`].
pub fn pow(matrix: &Matrix, exponent: u32) -> Option<Matrix> {
    if rows(matrix) > MAX_EXACT_MATRIX_DIMENSION || exponent > MAX_MATRIX_POWER {
        return None;
    }
    let mut result = identity(rows(matrix));
    let mut base = matrix.clone();
    let mut exponent = exponent;
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = mul(&result, &base);
        }
        exponent >>= 1;
        if exponent > 0 {
            base = mul(&base, &base);
        }
    }
    Some(result)
}

/// Reduced row echelon form with the list of pivot columns.
///
/// Ragged rows are tolerated: a missing entry is treated as zero instead of
/// panicking, so the result is always well defined for any `Vec<Vec<_>>`.
pub fn rref(matrix: &Matrix) -> (Matrix, Vec<usize>) {
    let mut work = matrix.clone();
    let row_count = rows(&work);
    let col_count = cols(&work);
    let mut pivots = Vec::new();
    let mut current_row = 0;
    for column in 0..col_count {
        if current_row >= row_count {
            break;
        }
        let Some(pivot_row) = (current_row..row_count).find(|&candidate| {
            work.get(candidate)
                .and_then(|row| row.get(column))
                .is_some_and(|value| !value.is_zero())
        }) else {
            continue;
        };
        work.swap(current_row, pivot_row);
        let Some(pivot) = work
            .get(current_row)
            .and_then(|row| row.get(column))
            .cloned()
        else {
            continue;
        };
        if pivot.is_zero() {
            continue;
        }
        if let Some(pivot_row_values) = work.get_mut(current_row) {
            for value in pivot_row_values.iter_mut() {
                *value /= &pivot;
            }
        }
        let pivot_values = work.get(current_row).cloned().unwrap_or_default();
        for (row_index, row) in work.iter_mut().enumerate() {
            if row_index == current_row {
                continue;
            }
            let Some(factor) = row.get(column).cloned() else {
                continue;
            };
            if factor.is_zero() {
                continue;
            }
            for (value, pivot_value) in row.iter_mut().zip(&pivot_values) {
                *value -= &factor * pivot_value;
            }
        }
        pivots.push(column);
        current_row += 1;
    }
    (work, pivots)
}

/// Rank over the rationals.
pub fn rank(matrix: &Matrix) -> usize {
    rref(matrix).1.len()
}

/// Basis of the right nullspace (each vector has `cols` entries).
pub fn nullspace(matrix: &Matrix) -> Vec<Vec<BigRational>> {
    let col_count = cols(matrix);
    let (reduced, pivots) = rref(matrix);
    let free_columns: Vec<usize> = (0..col_count).filter(|col| !pivots.contains(col)).collect();
    let mut basis = Vec::new();
    for free in free_columns {
        let mut vector = vec![BigRational::zero(); col_count];
        vector[free] = BigRational::one();
        for (row_index, &pivot_column) in pivots.iter().enumerate() {
            vector[pivot_column] = -reduced
                .get(row_index)
                .and_then(|row| row.get(free))
                .cloned()
                .unwrap_or_else(BigRational::zero);
        }
        basis.push(vector);
    }
    basis
}

/// Determinant of a square matrix (exact, fraction-free Bareiss).
pub fn determinant(matrix: &Matrix) -> Option<BigRational> {
    let n = rows(matrix);
    if n != cols(matrix) {
        return None;
    }
    if n == 0 {
        return Some(BigRational::one());
    }
    // Pad ragged rows with zeros so Bareiss never indexes out of bounds.
    let mut work = zeros(n, n);
    for (i, row) in matrix.iter().enumerate() {
        for (j, value) in row.iter().enumerate().take(n) {
            work[i][j] = value.clone();
        }
    }
    let mut sign = 1i64;
    let mut previous_pivot = BigRational::one();
    for column in 0..n - 1 {
        if work[column][column].is_zero() {
            let Some(swap_row) =
                (column + 1..n).find(|&candidate| !work[candidate][column].is_zero())
            else {
                return Some(BigRational::zero());
            };
            work.swap(column, swap_row);
            sign = -sign;
        }
        let pivot = work[column][column].clone();
        for row in column + 1..n {
            for inner in column + 1..n {
                let numerator =
                    &work[row][inner] * &pivot - &work[row][column] * &work[column][inner];
                work[row][inner] = numerator / &previous_pivot;
            }
        }
        previous_pivot = pivot;
        for row in &mut work[column + 1..] {
            row[column] = BigRational::zero();
        }
    }
    let mut result = work[n - 1][n - 1].clone();
    if sign < 0 {
        result = -result;
    }
    Some(result)
}

/// Trace of a square matrix (ragged rows are tolerated).
pub fn trace(matrix: &Matrix) -> BigRational {
    (0..rows(matrix).min(cols(matrix)))
        .filter_map(|index| matrix.get(index).and_then(|row| row.get(index)).cloned())
        .sum()
}

/// Characteristic polynomial coefficients in descending order
/// `[1, c1, ..., cn]` (Faddeev-LeVerrier, exact).
pub fn charpoly(matrix: &Matrix) -> Option<Vec<BigRational>> {
    let n = rows(matrix);
    if n != cols(matrix) || n > MAX_EXACT_MATRIX_DIMENSION {
        return None;
    }
    let mut coefficients = vec![BigRational::one()];
    let mut current = identity(n);
    for k in 1..=n {
        let product = mul(matrix, &current);
        let c_k = -trace(&product) / rational(k as i64);
        coefficients.push(c_k.clone());
        current = add(&product, &scale(&identity(n), &c_k));
    }
    Some(coefficients)
}

/// Evaluate a polynomial given by descending coefficients at `x`.
pub fn poly_eval(coefficients: &[BigRational], x: &BigRational) -> BigRational {
    coefficients
        .iter()
        .fold(BigRational::zero(), |acc, coefficient| {
            acc * x + coefficient
        })
}

/// `LDL^T` decomposition of a symmetric matrix without pivoting.
///
/// Returns `(L, D)` with unit lower-triangular `L` and diagonal `D`, or `None`
/// when a pivot is zero while the remaining column is not.
pub fn ldl(matrix: &Matrix) -> Option<(Matrix, Vec<BigRational>)> {
    let n = rows(matrix);
    if n != cols(matrix) {
        return None;
    }
    // Pad ragged rows with zeros (missing entries are zeros).
    let mut work = zeros(n, n);
    for (i, row) in matrix.iter().enumerate() {
        for (j, value) in row.iter().enumerate().take(n) {
            work[i][j] = value.clone();
        }
    }
    let matrix = &work;
    let mut lower = identity(n);
    let mut diagonal = vec![BigRational::zero(); n];
    for j in 0..n {
        let mut pivot = matrix[j][j].clone();
        for k in 0..j {
            pivot -= &diagonal[k] * &lower[j][k] * &lower[j][k];
        }
        diagonal[j] = pivot.clone();
        if pivot.is_zero() {
            if (j + 1..n).any(|i| !matrix[i][j].is_zero()) {
                return None;
            }
            continue;
        }
        for i in j + 1..n {
            let mut value = matrix[i][j].clone();
            for k in 0..j {
                value -= &diagonal[k] * &lower[i][k] * &lower[j][k];
            }
            lower[i][j] = value / &pivot;
        }
    }
    Some((lower, diagonal))
}

/// Leading principal minors `[d_1, ..., d_n]` of a square matrix.
pub fn leading_principal_minors(matrix: &Matrix) -> Vec<BigRational> {
    let n = rows(matrix);
    let mut minors = Vec::with_capacity(n);
    for size in 1..=n {
        let block: Matrix = (0..size)
            .map(|row| {
                (0..size)
                    .map(|column| {
                        matrix
                            .get(row)
                            .and_then(|values| values.get(column))
                            .cloned()
                            .unwrap_or_else(BigRational::zero)
                    })
                    .collect()
            })
            .collect();
        match determinant(&block) {
            Some(value) => minors.push(value),
            None => break,
        }
    }
    minors
}

/// Exact definiteness classification of a symmetric matrix.
///
/// Uses Sylvester's criterion on the leading principal minors (decisive for
/// definite matrices), then the signs of the `LDL^T` diagonal for the
/// semidefinite cases.
pub fn definiteness(matrix: &Matrix) -> Definiteness {
    let n = rows(matrix);
    if n != cols(matrix) {
        return Definiteness::Unclassified;
    }
    if is_zero(matrix) {
        return Definiteness::Zero;
    }
    let minors = leading_principal_minors(matrix);
    if minors.len() == n && minors.iter().all(|minor| minor.is_positive()) {
        return Definiteness::PositiveDefinite;
    }
    if minors.len() == n
        && minors
            .iter()
            .enumerate()
            .all(|(index, minor)| !minor.is_zero() && minor.is_negative() == (index % 2 == 0))
    {
        return Definiteness::NegativeDefinite;
    }
    let Some((_, diagonal)) = ldl(matrix) else {
        return Definiteness::Unclassified;
    };
    if diagonal
        .iter()
        .all(|value| value.is_positive() || value.is_zero())
    {
        return Definiteness::PositiveSemidefinite;
    }
    if diagonal
        .iter()
        .all(|value| value.is_negative() || value.is_zero())
    {
        return Definiteness::NegativeSemidefinite;
    }
    Definiteness::Indefinite
}

/// Nullspace basis over `GF(p)` for a prime `p`.
///
/// Ragged rows are zero-padded to the widest row, so the function never
/// panics on malformed input.
pub fn gf_p_nullspace(matrix_rows: &[Vec<i64>], p: i64) -> Vec<Vec<i64>> {
    if matrix_rows.is_empty() || p <= 1 {
        return Vec::new();
    }
    let col_count = matrix_rows.iter().map(Vec::len).max().unwrap_or(0);
    if col_count == 0 {
        return Vec::new();
    }
    let row_count = matrix_rows.len();
    let mut work: Vec<Vec<i64>> = matrix_rows
        .iter()
        .map(|row| {
            let mut padded: Vec<i64> = row.iter().map(|value| value.rem_euclid(p)).collect();
            padded.resize(col_count, 0);
            padded
        })
        .collect();
    let mut pivots = Vec::new();
    let mut current_row = 0;
    for column in 0..col_count {
        if current_row >= row_count {
            break;
        }
        let Some(pivot_row) =
            (current_row..row_count).find(|&candidate| work[candidate][column] != 0)
        else {
            continue;
        };
        work.swap(current_row, pivot_row);
        let inverse = mod_inverse(work[current_row][column], p);
        for value in &mut work[current_row] {
            *value = ((i128::from(*value) * i128::from(inverse)).rem_euclid(i128::from(p))) as i64;
        }
        let pivot_values = work[current_row].clone();
        for (row_index, row) in work.iter_mut().enumerate() {
            if row_index == current_row || row[column] == 0 {
                continue;
            }
            let factor = row[column];
            for (value, pivot_value) in row.iter_mut().zip(&pivot_values) {
                *value = ((i128::from(*value) - i128::from(factor) * i128::from(*pivot_value))
                    .rem_euclid(i128::from(p))) as i64;
            }
        }
        pivots.push(column);
        current_row += 1;
    }
    let mut basis = Vec::new();
    for free in (0..col_count).filter(|col| !pivots.contains(col)) {
        let mut vector = vec![0i64; col_count];
        vector[free] = 1;
        for (row_index, &pivot_column) in pivots.iter().enumerate() {
            vector[pivot_column] = (-work[row_index][free]).rem_euclid(p);
        }
        basis.push(vector);
    }
    basis
}

/// Modular inverse via the extended Euclidean algorithm (`value` when the
/// element is not invertible).
fn mod_inverse(value: i64, p: i64) -> i64 {
    let modulus = i128::from(p.abs().max(1));
    let mut old_r = i128::from(value).rem_euclid(modulus);
    let mut r = modulus;
    let mut old_s = 1i128;
    let mut s = 0i128;
    while r != 0 {
        let quotient = old_r / r;
        (old_r, r) = (r, old_r - quotient * r);
        (old_s, s) = (s, old_s - quotient * s);
    }
    if old_r != 1 {
        return value.rem_euclid(p);
    }
    old_s.rem_euclid(modulus) as i64
}

/// Approximate eigenvalues of a symmetric matrix via cyclic Jacobi rotations.
///
/// Returns eigenvalues sorted ascending, or an empty vector for non-square
/// input. This is the only floating-point routine in the crate and its
/// results are always labelled approximate.
pub fn jacobi_eigenvalues(matrix: &Matrix) -> Vec<f64> {
    let n = rows(matrix);
    if n != cols(matrix) || n == 0 || matrix.iter().any(|row| row.len() != n) {
        return Vec::new();
    }
    let Some(mut work) = matrix
        .iter()
        .map(|row| {
            row.iter()
                .map(BigRational::to_f64)
                .collect::<Option<Vec<f64>>>()
        })
        .collect::<Option<Vec<Vec<f64>>>>()
    else {
        return Vec::new();
    };
    for _sweep in 0..100 {
        let mut off_diagonal = 0.0f64;
        for (i, row) in work.iter().enumerate() {
            for value in row.iter().skip(i + 1) {
                off_diagonal = off_diagonal.max(value.abs());
            }
        }
        if off_diagonal < 1e-12 {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                if work[p][q].abs() < 1e-15 {
                    continue;
                }
                let theta = (work[q][q] - work[p][p]) / (2.0 * work[p][q]);
                let sign = if theta < 0.0 { -1.0 } else { 1.0 };
                let t = sign / (theta.abs() + (theta * theta + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for row in work.iter_mut() {
                    let a_kp = row[p];
                    let a_kq = row[q];
                    row[p] = c * a_kp - s * a_kq;
                    row[q] = s * a_kp + c * a_kq;
                }
                let (head, tail) = work.split_at_mut(q);
                let p_row = &mut head[p];
                let q_row = &mut tail[0];
                for (p_value, q_value) in p_row.iter_mut().zip(q_row.iter_mut()) {
                    let a_pk = *p_value;
                    let a_qk = *q_value;
                    *p_value = c * a_pk - s * a_qk;
                    *q_value = s * a_pk + c * a_qk;
                }
                work[p][q] = 0.0;
                work[q][p] = 0.0;
            }
        }
    }
    let mut eigenvalues: Vec<f64> = (0..n).map(|index| work[index][index]).collect();
    eigenvalues.sort_by(|a, b| a.total_cmp(b));
    eigenvalues
}

/// Characteristic-polynomial signature as human-readable coefficient strings.
pub fn charpoly_signature(matrix: &Matrix) -> Vec<String> {
    match charpoly(matrix) {
        Some(coefficients) => coefficients.iter().map(ToString::to_string).collect(),
        None => Vec::new(),
    }
}

/// Find rational roots of a polynomial given in descending coefficient order.
///
/// Returns `(root, multiplicity)` pairs, or `None` when the polynomial has
/// irreducible factors of degree greater than one (non-rational roots) or the
/// search would be too large.
pub fn rational_roots(coefficients: &[BigRational]) -> Option<Vec<(BigRational, usize)>> {
    let mut coefficients: Vec<BigRational> = coefficients.to_vec();
    while coefficients.first().is_some_and(Zero::is_zero) {
        coefficients.remove(0);
    }
    if coefficients.len() <= 1 {
        return Some(Vec::new());
    }
    let mut lcm = BigInt::one();
    for coefficient in &coefficients {
        lcm = crate::support::lcm_of(&lcm, coefficient.denom());
    }
    let integers: Vec<BigInt> = coefficients
        .iter()
        .map(|coefficient| (coefficient * BigRational::from_integer(lcm.clone())).to_integer())
        .collect();
    let mut content = BigInt::zero();
    for value in &integers {
        content = crate::support::gcd_of(&content, value);
    }
    let integers: Vec<BigInt> = if content.is_zero() {
        integers
    } else {
        integers.iter().map(|value| value / &content).collect()
    };
    let mut roots = Vec::new();
    let mut current = integers;
    loop {
        if current.len() <= 1 {
            break;
        }
        let degree = current.len() - 1;
        let constant = current[degree].clone();
        if constant.is_zero() {
            let multiplicity = count_trailing_zero_roots(&current);
            roots.push((BigRational::zero(), multiplicity));
            current.truncate(current.len() - multiplicity);
            continue;
        }
        let candidates = rational_root_candidates(&constant, &current[0])?;
        let mut found = false;
        for candidate in candidates {
            if poly_eval(
                &current
                    .iter()
                    .map(|value| BigRational::from_integer(value.clone()))
                    .collect::<Vec<_>>(),
                &candidate,
            )
            .is_zero()
            {
                let mut multiplicity = 0;
                while current.len() > 1 {
                    let divided = synthetic_divide(&current, &candidate);
                    let Some(divided) = divided else {
                        break;
                    };
                    current = divided;
                    multiplicity += 1;
                    if current.len() <= 1 {
                        break;
                    }
                    let check = poly_eval(
                        &current
                            .iter()
                            .map(|value| BigRational::from_integer(value.clone()))
                            .collect::<Vec<_>>(),
                        &candidate,
                    );
                    if !check.is_zero() {
                        break;
                    }
                }
                roots.push((candidate, multiplicity));
                found = true;
                break;
            }
        }
        if !found {
            return None;
        }
    }
    Some(roots)
}

fn count_trailing_zero_roots(coefficients: &[BigInt]) -> usize {
    coefficients
        .iter()
        .rev()
        .take_while(|value| value.is_zero())
        .count()
}

fn rational_root_candidates(constant: &BigInt, leading: &BigInt) -> Option<Vec<BigRational>> {
    let numerator_divisors = small_divisors(constant)?;
    let denominator_divisors = small_divisors(leading)?;
    let mut candidates = Vec::new();
    for numerator in &numerator_divisors {
        for denominator in &denominator_divisors {
            let candidate = BigRational::new(numerator.clone(), denominator.clone());
            if !candidates.contains(&candidate) {
                candidates.push(candidate.clone());
            }
            if !candidates.contains(&-candidate.clone()) {
                candidates.push(-candidate);
            }
        }
    }
    Some(candidates)
}

/// Positive divisors of `value`, or `None` when the value is too large to
/// enumerate comfortably.
fn small_divisors(value: &BigInt) -> Option<Vec<BigInt>> {
    let magnitude = value.abs();
    if magnitude.is_zero() {
        return Some(vec![BigInt::one()]);
    }
    let bound = magnitude.to_u64()?;
    if bound > 10_000_000 {
        return None;
    }
    let mut divisors = Vec::new();
    let mut candidate = 1u64;
    while u128::from(candidate) * u128::from(candidate) <= u128::from(bound) {
        if bound % candidate == 0 {
            divisors.push(BigInt::from(candidate));
            let paired = bound / candidate;
            if paired != candidate {
                divisors.push(BigInt::from(paired));
            }
        }
        candidate += 1;
    }
    divisors.sort();
    Some(divisors)
}

fn synthetic_divide(coefficients: &[BigInt], root: &BigRational) -> Option<Vec<BigInt>> {
    let rationals: Vec<BigRational> = coefficients
        .iter()
        .map(|value| BigRational::from_integer(value.clone()))
        .collect();
    let quotient = synthetic_divide_rational(&rationals, root)?;
    if quotient.iter().all(|value| value.is_integer()) {
        Some(quotient.iter().map(BigRational::to_integer).collect())
    } else {
        None
    }
}

fn synthetic_divide_rational(
    coefficients: &[BigRational],
    root: &BigRational,
) -> Option<Vec<BigRational>> {
    if coefficients.len() <= 1 {
        return None;
    }
    let mut quotient = Vec::with_capacity(coefficients.len() - 1);
    let mut accumulator = coefficients[0].clone();
    quotient.push(accumulator.clone());
    for coefficient in &coefficients[1..coefficients.len() - 1] {
        accumulator = accumulator * root + coefficient;
        quotient.push(accumulator.clone());
    }
    let remainder = accumulator * root + &coefficients[coefficients.len() - 1];
    if remainder.is_zero() {
        Some(quotient)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(numerator: i64, denominator: i64) -> BigRational {
        BigRational::new(BigInt::from(numerator), BigInt::from(denominator))
    }

    fn matrix(rows: &[&[i64]]) -> Matrix {
        rows.iter()
            .map(|row| row.iter().map(|&value| q(value, 1)).collect())
            .collect()
    }

    #[test]
    fn rref_rank_and_nullspace() {
        let a = matrix(&[&[1, 2, 3], &[2, 4, 6], &[1, 1, 1]]);
        assert_eq!(rank(&a), 2);
        let (reduced, pivots) = rref(&a);
        assert_eq!(pivots, vec![0, 1]);
        assert_eq!(reduced[0], vec![q(1, 1), q(0, 1), q(-1, 1)]);
        let basis = nullspace(&a);
        assert_eq!(basis.len(), 1);
        assert_eq!(basis[0], vec![q(1, 1), q(-2, 1), q(1, 1)]);
        assert_eq!(
            mul(
                &a,
                &basis[0].iter().map(|v| vec![v.clone()]).collect::<Matrix>()
            ),
            matrix(&[&[0], &[0], &[0]])
        );
    }

    #[test]
    fn determinant_handles_swaps_and_singularity() {
        assert_eq!(determinant(&matrix(&[&[1, 2], &[3, 4]])).unwrap(), q(-2, 1));
        assert_eq!(determinant(&matrix(&[&[0, 1], &[1, 0]])).unwrap(), q(-1, 1));
        assert_eq!(determinant(&matrix(&[&[1, 2], &[2, 4]])).unwrap(), q(0, 1));
        assert_eq!(
            determinant(&matrix(&[&[1, 2, 3], &[4, 5, 6], &[7, 8, 10]])).unwrap(),
            q(-3, 1)
        );
        assert_eq!(determinant(&matrix(&[&[1, 2, 3], &[4, 5, 6]])), None);
    }

    #[test]
    fn characteristic_polynomial_is_exact() {
        let a = matrix(&[&[2, 0], &[1, 3]]);
        assert_eq!(charpoly(&a).unwrap(), vec![q(1, 1), q(-5, 1), q(6, 1)]);
        let b = matrix(&[&[0, 1], &[-2, -3]]);
        assert_eq!(charpoly(&b).unwrap(), vec![q(1, 1), q(3, 1), q(2, 1)]);
    }

    #[test]
    fn ldl_and_definiteness() {
        let a = matrix(&[&[4, 2], &[2, 3]]);
        let (l, d) = ldl(&a).unwrap();
        assert_eq!(d, vec![q(4, 1), q(2, 1)]);
        assert_eq!(l[1][0], q(1, 2));
        assert_eq!(definiteness(&a), Definiteness::PositiveDefinite);
        assert_eq!(
            definiteness(&matrix(&[&[-2, 0], &[0, -3]])),
            Definiteness::NegativeDefinite
        );
        assert_eq!(
            definiteness(&matrix(&[&[1, 0], &[0, 0]])),
            Definiteness::PositiveSemidefinite
        );
        assert_eq!(
            definiteness(&matrix(&[&[1, 0], &[0, -1]])),
            Definiteness::Indefinite
        );
        assert_eq!(
            definiteness(&matrix(&[&[0, 0], &[0, 0]])),
            Definiteness::Zero
        );
        assert_eq!(ldl(&matrix(&[&[0, 1], &[1, 0]])), None);
    }

    #[test]
    fn gf_p_nullspace_matches_rank() {
        let rows = vec![vec![1, 2, 3], vec![2, 4, 6], vec![1, 1, 1]];
        let basis = gf_p_nullspace(&rows, 5);
        assert_eq!(basis.len(), 1);
        for row in &rows {
            let dot: i64 = row
                .iter()
                .zip(&basis[0])
                .map(|(a, b)| a * b)
                .sum::<i64>()
                .rem_euclid(5);
            assert_eq!(dot, 0);
        }
        assert_eq!(basis[0], vec![1, 3, 1]);
    }

    #[test]
    fn jacobi_eigenvalues_are_sorted_and_correct() {
        let a = matrix(&[&[2, 1], &[1, 2]]);
        let eigenvalues = jacobi_eigenvalues(&a);
        assert!((eigenvalues[0] - 1.0).abs() < 1e-9);
        assert!((eigenvalues[1] - 3.0).abs() < 1e-9);
        let rotation = matrix(&[&[0, 1], &[1, 0]]);
        let eigenvalues = jacobi_eigenvalues(&rotation);
        assert!((eigenvalues[0] + 1.0).abs() < 1e-9);
        assert!((eigenvalues[1] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn rational_roots_are_extracted_with_multiplicity() {
        // (x - 1)^2 (x + 2) = x^3 - 3x + 2
        let roots = rational_roots(&[q(1, 1), q(0, 1), q(-3, 1), q(2, 1)]).unwrap();
        assert_eq!(roots, vec![(q(1, 1), 2), (q(-2, 1), 1)]);
        assert_eq!(rational_roots(&[q(1, 1), q(0, 1), q(1, 1)]), None);
    }

    #[test]
    fn matrix_products_and_powers() {
        let a = matrix(&[&[1, 1], &[1, 0]]);
        assert_eq!(mul(&a, &a), matrix(&[&[2, 1], &[1, 1]]));
        assert_eq!(pow(&a, 5).unwrap(), matrix(&[&[8, 5], &[5, 3]]));
        assert_eq!(pow(&a, 0).unwrap(), identity(2));
        assert_eq!(transpose(&a), a);
        assert_eq!(trace(&a), q(1, 1));
    }

    #[test]
    fn exact_matrix_routines_are_dimension_capped() {
        let a = matrix(&[&[1, 1], &[1, 0]]);
        assert_eq!(pow(&a, MAX_MATRIX_POWER + 1), None);
        let big = identity(MAX_EXACT_MATRIX_DIMENSION + 1);
        assert_eq!(pow(&big, 2), None);
        assert_eq!(charpoly(&big), None);
        assert!(charpoly(&identity(MAX_EXACT_MATRIX_DIMENSION)).is_some());
    }

    #[test]
    fn rref_tolerates_ragged_rows() {
        let ragged: Matrix = vec![
            vec![q(1, 1), q(2, 1), q(3, 1)],
            vec![q(2, 1)],
            vec![],
            vec![q(1, 1), q(1, 1), q(1, 1)],
        ];
        let (reduced, pivots) = rref(&ragged);
        assert_eq!(pivots, vec![0, 1]);
        assert_eq!(reduced[0], vec![q(1, 1), q(0, 1), q(-1, 1)]);
        assert_eq!(reduced[1].len(), 3);
        // The ragged nullspace path must not panic either.
        let basis = nullspace(&ragged);
        assert_eq!(basis.len(), 1);
    }

    #[test]
    fn ragged_matrices_never_panic() {
        let ragged: Matrix = vec![vec![q(1, 1), q(2, 1)], vec![q(3, 1)]];
        // Padded with a zero, det([[1, 2], [3, 0]]) = -6.
        assert_eq!(determinant(&ragged), Some(q(-6, 1)));
        assert_eq!(
            transpose(&ragged),
            vec![vec![q(1, 1), q(3, 1)], vec![q(2, 1), q(0, 1)]]
        );
        assert_eq!(trace(&ragged), q(1, 1));
        assert!(ldl(&ragged).is_some());
        assert_eq!(leading_principal_minors(&ragged), vec![q(1, 1), q(-6, 1)]);
        // Widest row determines the column count; missing entries are zero.
        assert_eq!(
            gf_p_nullspace(&[vec![1, 2], vec![2]], 5),
            Vec::<Vec<i64>>::new()
        );
        assert_eq!(gf_p_nullspace(&[vec![1, 2, 1], vec![2]], 5).len(), 1);
        assert!(jacobi_eigenvalues(&ragged).is_empty());
        let left: Matrix = vec![vec![q(1, 1), q(1, 1)]];
        let right: Matrix = vec![vec![q(1, 1)], vec![q(2, 1), q(3, 1)]];
        assert_eq!(mul(&left, &right), vec![vec![q(3, 1)]]);
    }
}
