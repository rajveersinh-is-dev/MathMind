//! Exact multivariate polynomials over [`BigRational`].
//!
//! A polynomial is a sparse map from exponent vectors (aligned with a fixed,
//! caller-supplied variable order) to rational coefficients. Construction from
//! [`Expr`] only succeeds for genuine polynomials: division by a non-constant,
//! negative or symbolic exponents, and calls all return `None`, so callers
//! never mistake a general expression for a polynomial.

use std::collections::BTreeMap;

use mathmind_core::expr::{BinaryOp, Expr, UnaryOp};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};

use crate::support::expr_symbols;

/// Maximum number of terms kept while expanding a polynomial.
pub const MAX_POLY_TERMS: usize = 4096;
/// Maximum exponent unfolded by [`Poly::pow`].
pub const MAX_POLY_POWER: u32 = 32;

/// Sparse multivariate polynomial with a fixed variable order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Poly {
    vars: Vec<String>,
    terms: BTreeMap<Vec<u32>, BigRational>,
}

/// Union of two variable orders (left order first).
fn union_variables(left: &[String], right: &[String]) -> Vec<String> {
    let mut vars = left.to_vec();
    for name in right {
        if !vars.contains(name) {
            vars.push(name.clone());
        }
    }
    vars
}

/// Re-index a term map from one variable order to another.
fn reindex_terms(
    terms: &BTreeMap<Vec<u32>, BigRational>,
    from: &[String],
    to: &[String],
) -> BTreeMap<Vec<u32>, BigRational> {
    if from == to {
        return terms.clone();
    }
    let positions: Vec<Option<usize>> = from
        .iter()
        .map(|name| to.iter().position(|target| target == name))
        .collect();
    let mut result: BTreeMap<Vec<u32>, BigRational> = BTreeMap::new();
    for (exponents, coefficient) in terms {
        let mut mapped = vec![0u32; to.len()];
        for (value, position) in exponents.iter().zip(&positions) {
            if let Some(position) = position {
                mapped[*position] = *value;
            }
        }
        *result.entry(mapped).or_insert_with(BigRational::zero) += coefficient;
    }
    result.retain(|_, coefficient| !coefficient.is_zero());
    result
}

impl Poly {
    /// Zero polynomial over `vars`.
    pub fn zero(vars: &[String]) -> Self {
        Self {
            vars: vars.to_vec(),
            terms: BTreeMap::new(),
        }
    }

    /// Constant polynomial.
    pub fn constant(value: BigRational, vars: &[String]) -> Self {
        let mut poly = Self::zero(vars);
        if !value.is_zero() {
            poly.terms.insert(vec![0; vars.len()], value);
        }
        poly
    }

    /// The single variable `name` (which must appear in `vars`).
    pub fn variable(name: &str, vars: &[String]) -> Option<Self> {
        let position = vars.iter().position(|var| var == name)?;
        let mut exponents = vec![0; vars.len()];
        exponents[position] = 1;
        let mut poly = Self::zero(vars);
        poly.terms.insert(exponents, BigRational::one());
        Some(poly)
    }

    /// Parse an [`Expr`] as a polynomial in exactly `vars`.
    ///
    /// Fails when the expression contains a symbol outside `vars`, a
    /// non-polynomial operation, an exponent above [`MAX_POLY_POWER`], or
    /// expands beyond [`MAX_POLY_TERMS`].
    pub fn from_expr(expr: &Expr, vars: &[String]) -> Option<Self> {
        match expr {
            Expr::Number(value) => Some(Self::constant(value.clone(), vars)),
            Expr::Symbol(name) => Self::variable(name, vars),
            Expr::Unary { op, operand } => {
                let inner = Self::from_expr(operand, vars)?;
                Some(match op {
                    UnaryOp::Pos => inner,
                    UnaryOp::Neg => inner.neg(),
                })
            }
            Expr::Binary { op, lhs, rhs } => {
                let left = Self::from_expr(lhs, vars)?;
                let right = Self::from_expr(rhs, vars)?;
                match op {
                    BinaryOp::Add => Some(left.add(&right)),
                    BinaryOp::Sub => Some(left.sub(&right)),
                    BinaryOp::Mul => left.mul(&right),
                    BinaryOp::Div => {
                        let denominator = right.constant_value()?;
                        if denominator.is_zero() {
                            return None;
                        }
                        Some(left.scale(&denominator.recip()))
                    }
                    BinaryOp::Pow => {
                        let exponent = right.constant_value()?;
                        if !exponent.is_integer() || exponent.is_negative() {
                            return None;
                        }
                        let exponent = exponent.to_integer().to_u32()?;
                        if exponent > MAX_POLY_POWER {
                            return None;
                        }
                        left.pow(exponent)
                    }
                }
            }
            Expr::Call { .. } => None,
        }
    }

    /// Collect the free symbols of `expr` (sorted) and parse it as a
    /// polynomial in all of them.
    pub fn from_expr_auto(expr: &Expr) -> Option<Self> {
        let vars: Vec<String> = expr_symbols(expr).into_iter().collect();
        Self::from_expr(expr, &vars)
    }

    /// The variable order of this polynomial.
    pub fn vars(&self) -> &[String] {
        &self.vars
    }

    /// Sparse terms `(exponents, coefficient)` in lexicographic order.
    pub fn terms(&self) -> impl Iterator<Item = (&[u32], &BigRational)> {
        self.terms
            .iter()
            .map(|(exponents, coefficient)| (exponents.as_slice(), coefficient))
    }

    /// Number of non-zero terms.
    pub fn len(&self) -> usize {
        self.terms.len()
    }

    /// Whether this is the zero polynomial.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Whether this is the zero polynomial.
    pub fn is_zero(&self) -> bool {
        self.terms.is_empty()
    }

    /// Constant value, when this polynomial has degree zero.
    pub fn constant_value(&self) -> Option<BigRational> {
        if self.terms.is_empty() {
            return Some(BigRational::zero());
        }
        if self.terms.len() == 1 {
            let (exponents, coefficient) = self.terms.iter().next()?;
            if exponents.iter().all(|&exponent| exponent == 0) {
                return Some(coefficient.clone());
            }
        }
        None
    }

    /// Coefficient of a monomial given by exponent vector.
    pub fn coefficient(&self, exponents: &[u32]) -> BigRational {
        self.terms
            .get(exponents)
            .cloned()
            .unwrap_or_else(BigRational::zero)
    }

    /// Sum of two polynomials (variables are unified by name).
    pub fn add(&self, other: &Self) -> Self {
        let vars = union_variables(&self.vars, &other.vars);
        let mut result = Self {
            vars: vars.clone(),
            terms: reindex_terms(&self.terms, &self.vars, &vars),
        };
        for (exponents, coefficient) in reindex_terms(&other.terms, &other.vars, &vars) {
            let entry = result
                .terms
                .entry(exponents.clone())
                .or_insert_with(BigRational::zero);
            *entry += coefficient;
            if entry.is_zero() {
                result.terms.remove(&exponents);
            }
        }
        result
    }

    /// Difference of two polynomials.
    pub fn sub(&self, other: &Self) -> Self {
        self.add(&other.neg())
    }

    /// Additive inverse.
    pub fn neg(&self) -> Self {
        Self {
            vars: self.vars.clone(),
            terms: self
                .terms
                .iter()
                .map(|(exponents, coefficient)| (exponents.clone(), -coefficient))
                .collect(),
        }
    }

    /// Multiply every coefficient by `factor`.
    pub fn scale(&self, factor: &BigRational) -> Self {
        if factor.is_zero() {
            return Self::zero(&self.vars);
        }
        Self {
            vars: self.vars.clone(),
            terms: self
                .terms
                .iter()
                .map(|(exponents, coefficient)| (exponents.clone(), coefficient * factor))
                .collect(),
        }
    }

    /// Product of two polynomials, capped at [`MAX_POLY_TERMS`].
    pub fn mul(&self, other: &Self) -> Option<Self> {
        let vars = union_variables(&self.vars, &other.vars);
        let left_terms = reindex_terms(&self.terms, &self.vars, &vars);
        let right_terms = reindex_terms(&other.terms, &other.vars, &vars);
        let mut result = Self::zero(&vars);
        for (left_exp, left_coeff) in &left_terms {
            for (right_exp, right_coeff) in &right_terms {
                let mut exponents: Vec<u32> = Vec::with_capacity(left_exp.len());
                for (left, right) in left_exp.iter().zip(right_exp) {
                    // Exponents are capped well below `u32::MAX` by the
                    // construction limits, but a manually built polynomial can
                    // overflow; refuse instead of wrapping.
                    exponents.push(left.checked_add(*right)?);
                }
                let entry = result
                    .terms
                    .entry(exponents.clone())
                    .or_insert_with(BigRational::zero);
                *entry += left_coeff * right_coeff;
                if entry.is_zero() {
                    result.terms.remove(&exponents);
                }
                if result.terms.len() > MAX_POLY_TERMS {
                    return None;
                }
            }
        }
        Some(result)
    }

    /// Non-negative integer power, capped at [`MAX_POLY_TERMS`].
    pub fn pow(&self, exponent: u32) -> Option<Self> {
        if exponent > MAX_POLY_POWER {
            return None;
        }
        let mut result = Self::constant(BigRational::one(), &self.vars);
        for _ in 0..exponent {
            result = result.mul(self)?;
        }
        Some(result)
    }

    /// Total degree (0 for constants and the zero polynomial).
    pub fn total_degree(&self) -> u32 {
        self.terms
            .keys()
            .map(|exponents| {
                exponents
                    .iter()
                    .fold(0u32, |total, exponent| total.saturating_add(*exponent))
            })
            .max()
            .unwrap_or(0)
    }

    /// Degree in a single variable.
    pub fn degree_in(&self, variable: &str) -> u32 {
        let Some(position) = self.vars.iter().position(|var| var == variable) else {
            return 0;
        };
        self.terms
            .keys()
            .map(|exponents| exponents[position])
            .max()
            .unwrap_or(0)
    }

    /// Common total degree when every term has the same degree, else `None`.
    pub fn homogeneous_degree(&self) -> Option<u32> {
        let mut degrees = self.terms.keys().map(|exponents| {
            exponents
                .iter()
                .fold(0u32, |total, exponent| total.saturating_add(*exponent))
        });
        let first = degrees.next()?;
        if degrees.all(|degree| degree == first) {
            Some(first)
        } else {
            None
        }
    }

    /// Evaluate at a rational point (missing variables bind to zero).
    pub fn evaluate(&self, point: &BTreeMap<String, BigRational>) -> BigRational {
        let mut total = BigRational::zero();
        for (exponents, coefficient) in &self.terms {
            let mut term = coefficient.clone();
            for (position, &exponent) in exponents.iter().enumerate() {
                if exponent == 0 {
                    continue;
                }
                let value = point
                    .get(&self.vars[position])
                    .cloned()
                    .unwrap_or_else(BigRational::zero);
                // Exponents built through the public API are bounded by
                // MAX_POLY_POWER; a malformed polynomial must not wrap or
                // allocate an impossible power.
                let Ok(exponent) = i32::try_from(exponent) else {
                    return BigRational::zero();
                };
                term *= value.pow(exponent);
            }
            total += term;
        }
        total
    }

    /// Symmetric quadratic-form matrix `Q` with `x^T Q x` equal to this
    /// polynomial, when it is homogeneous of degree two.
    pub fn quadratic_matrix(&self) -> Option<Vec<Vec<BigRational>>> {
        if self.homogeneous_degree() != Some(2) {
            return None;
        }
        let n = self.vars.len();
        let mut matrix = vec![vec![BigRational::zero(); n]; n];
        for (exponents, coefficient) in &self.terms {
            let nonzero: Vec<usize> = exponents
                .iter()
                .enumerate()
                .filter(|&(_, &exponent)| exponent > 0)
                .map(|(position, _)| position)
                .collect();
            match nonzero.as_slice() {
                [i] if exponents[*i] == 2 => {
                    matrix[*i][*i] = coefficient.clone();
                }
                [i, j] if exponents[*i] == 1 && exponents[*j] == 1 => {
                    let half = coefficient / BigRational::from_integer(BigInt::from(2));
                    matrix[*i][*j] = half.clone();
                    matrix[*j][*i] = half;
                }
                _ => return None,
            }
        }
        Some(matrix)
    }

    /// Rebuild an [`Expr`] in canonical term order (descending exponents).
    pub fn to_expr(&self) -> Expr {
        let mut sum: Option<Expr> = None;
        let ordered: Vec<(&Vec<u32>, &BigRational)> = {
            let mut entries: Vec<(&Vec<u32>, &BigRational)> = self.terms.iter().collect();
            entries.sort_by(|a, b| b.0.cmp(a.0));
            entries
        };
        for (exponents, coefficient) in ordered {
            let mut monomial: Option<Expr> = None;
            for (position, &exponent) in exponents.iter().enumerate() {
                if exponent == 0 {
                    continue;
                }
                let symbol = Expr::symbol(self.vars[position].clone());
                let factor = if exponent == 1 {
                    symbol
                } else {
                    Expr::pow(symbol, Expr::int(i64::from(exponent)))
                };
                monomial = Some(match monomial {
                    None => factor,
                    Some(acc) => Expr::binary(BinaryOp::Mul, acc, factor),
                });
            }
            let term = match monomial {
                None => Expr::Number(coefficient.clone()),
                Some(monomial) => {
                    if coefficient.is_one() {
                        monomial
                    } else {
                        Expr::binary(BinaryOp::Mul, Expr::Number(coefficient.clone()), monomial)
                    }
                }
            };
            sum = Some(match sum {
                None => term,
                Some(acc) => Expr::binary(BinaryOp::Add, acc, term),
            });
        }
        sum.unwrap_or_else(|| Expr::int(0))
    }

    /// Compact canonical rendering with descending degree, `*` between
    /// factors, and `+`/`-` between terms (`"x^2 + 3*x + 2"`, `"x^2 - 2"`).
    pub fn to_canonical_string(&self) -> String {
        let mut entries: Vec<(&Vec<u32>, &BigRational)> = self.terms.iter().collect();
        entries.sort_by(|a, b| b.0.cmp(a.0));
        if entries.is_empty() {
            return "0".to_owned();
        }
        let mut out = String::new();
        for (index, (exponents, coefficient)) in entries.iter().enumerate() {
            let negative = coefficient.is_negative();
            let magnitude = coefficient.abs();
            if index == 0 {
                if negative {
                    out.push('-');
                }
            } else if negative {
                out.push_str(" - ");
            } else {
                out.push_str(" + ");
            }
            let monomial = monomial_string(&self.vars, exponents);
            if monomial.is_empty() {
                out.push_str(&magnitude.to_string());
            } else if magnitude.is_one() {
                out.push_str(&monomial);
            } else {
                out.push_str(&format!("{magnitude}*{monomial}"));
            }
        }
        out
    }
}

fn monomial_string(vars: &[String], exponents: &[u32]) -> String {
    let mut factors = Vec::new();
    for (position, &exponent) in exponents.iter().enumerate() {
        match exponent {
            0 => {}
            1 => factors.push(vars[position].clone()),
            _ => factors.push(format!("{}^{}", vars[position], exponent)),
        }
    }
    factors.join("*")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn parses_and_roundtrips_polynomials() {
        let x = vars(&["x", "y"]);
        let expr: Expr = "(x + y)^2 - 2*x*y".parse().unwrap();
        let poly = Poly::from_expr(&expr, &x).unwrap();
        assert_eq!(poly.total_degree(), 2);
        assert_eq!(poly.to_expr().to_string(), "x^2 + y^2");
    }

    #[test]
    fn rejects_non_polynomial_expressions() {
        let x = vars(&["x"]);
        for source in ["1/x", "x^(1/2)", "x^(-1)", "sin(x)", "x^y"] {
            let expr: Expr = source.parse().unwrap();
            assert!(Poly::from_expr(&expr, &x).is_none(), "{source}");
        }
    }

    #[test]
    fn homogeneity_and_quadratic_matrix() {
        let x = vars(&["x", "y"]);
        let poly = Poly::from_expr(&"x^2 + 2*x*y + 3*y^2".parse().unwrap(), &x).unwrap();
        assert_eq!(poly.homogeneous_degree(), Some(2));
        let matrix = poly.quadratic_matrix().unwrap();
        assert_eq!(matrix[0][0], BigRational::one());
        assert_eq!(matrix[0][1], BigRational::from_integer(BigInt::from(1)));
        assert_eq!(matrix[1][1], BigRational::from_integer(BigInt::from(3)));
        let non_homogeneous = Poly::from_expr(&"x^2 + 1".parse().unwrap(), &x).unwrap();
        assert_eq!(non_homogeneous.homogeneous_degree(), None);
        assert!(non_homogeneous.quadratic_matrix().is_none());
    }

    #[test]
    fn evaluation_matches_expression_evaluation() {
        let vars_list = vars(&["a", "b"]);
        let expr: Expr = "a^2*b - 3*a + 5".parse().unwrap();
        let poly = Poly::from_expr(&expr, &vars_list).unwrap();
        let point = BTreeMap::from([
            ("a".to_owned(), BigRational::from_integer(BigInt::from(2))),
            (
                "b".to_owned(),
                BigRational::new(BigInt::from(3), BigInt::from(2)),
            ),
        ]);
        let expected = bigint_expr_value(&expr, &point);
        assert_eq!(poly.evaluate(&point), expected);
    }

    fn bigint_expr_value(expr: &Expr, point: &BTreeMap<String, BigRational>) -> BigRational {
        let mut context = mathmind_core::EvalContext::new();
        for (name, value) in point {
            context = context.bind(name.clone(), value.clone());
        }
        expr.evaluate_with(&context).unwrap()
    }

    #[test]
    fn exponent_overflow_is_rejected() {
        let vars_list = vars(&["x"]);
        let mut poly = Poly::zero(&vars_list);
        poly.terms.insert(vec![u32::MAX], BigRational::one());
        assert!(poly.mul(&poly).is_none());
        let mut small = Poly::zero(&vars_list);
        small.terms.insert(vec![2], BigRational::one());
        let product = small.mul(&small).expect("no overflow");
        assert_eq!(product.coefficient(&[4]), BigRational::one());
    }

    #[test]
    fn term_cap_prevents_blowup() {
        let vars_list = vars(&["x", "y", "z", "w"]);
        let poly = Poly::from_expr(&"x + y + z + w".parse().unwrap(), &vars_list).unwrap();
        assert!(poly.pow(31).is_none());
        assert!(poly.pow(3).is_some());
    }

    #[test]
    fn mixed_variable_orders_are_unified_before_arithmetic() {
        let x_vars = vars(&["x"]);
        let y_vars = vars(&["y"]);
        let x = Poly::from_expr(&"x".parse().unwrap(), &x_vars).unwrap();
        let y = Poly::from_expr(&"y".parse().unwrap(), &y_vars).unwrap();
        let sum = x.add(&y);
        assert_eq!(sum.vars(), &vars(&["x", "y"]));
        let point = BTreeMap::from([
            ("x".to_owned(), BigRational::from_integer(BigInt::from(1))),
            ("y".to_owned(), BigRational::from_integer(BigInt::from(2))),
        ]);
        assert_eq!(
            sum.evaluate(&point),
            BigRational::from_integer(BigInt::from(3))
        );
        let product = x.mul(&y).unwrap();
        assert_eq!(product.vars(), &vars(&["x", "y"]));
        assert_eq!(
            product.evaluate(&point),
            BigRational::from_integer(BigInt::from(2))
        );
        assert_eq!(product.to_canonical_string(), "x*y");
    }

    #[test]
    fn canonical_rendering_orders_by_descending_degree() {
        let x = vars(&["x"]);
        let poly = Poly::from_expr(&"2 + x^2 - 2*x + 3*x".parse().unwrap(), &x).unwrap();
        assert_eq!(poly.to_canonical_string(), "x^2 + x + 2");
        let x = vars(&["x", "y"]);
        let poly = Poly::from_expr(&"y^2 + x*y - 1".parse().unwrap(), &x).unwrap();
        assert_eq!(poly.to_canonical_string(), "x*y + y^2 - 1");
    }
}
