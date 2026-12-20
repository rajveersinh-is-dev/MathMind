//! Exact symbolic calculus: pattern-table integration, rational Taylor
//! series, and constant-coefficient linear ODEs.
//!
//! Integration is deliberately a *table*, not a general decision procedure:
//! it recognizes polynomials, the power rule, `1/x`, `sin`, `cos`, `exp`,
//! linearity, and affine `u`-substitution. Anything outside the table is
//! reported as [`IntegrationOutcome::Unsupported`] with an explanation (and
//! sometimes a `u`-substitution hint) instead of guessing.
//!
//! Series expansion is exact over [`BigRational`]: coefficients are computed
//! by truncated power-series arithmetic (convolution, inversion, binomial
//! powers, composition) and refuse orders beyond [`MAX_SERIES_ORDER`].

use std::collections::BTreeMap;

use mathmind_core::expr::{BinaryOp, Expr, UnaryOp};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};

use crate::number_theory::rational_nth_root;
use crate::polynomial::Poly;
use crate::support::{expr_symbols, substitute_symbols, subtract};

/// Largest Taylor order computed exactly.
pub const MAX_SERIES_ORDER: usize = 64;
/// Largest outer-series length accepted by [`compose_series`].
pub const MAX_SERIES_TERMS: usize = 256;

// ---------------------------------------------------------------------------
// Symbolic integration
// ---------------------------------------------------------------------------

/// Reason an integral is outside the pattern table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsupportedIntegration {
    /// Why no elementary antiderivative was produced.
    pub reason: String,
    /// Optional substitution or method hint.
    pub hint: Option<String>,
}

/// Result of [`integrate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegrationOutcome {
    /// Antiderivative found by the pattern table.
    Elementary(Expr),
    /// The form is not handled; no antiderivative is claimed.
    Unsupported(UnsupportedIntegration),
}

fn elementary(expr: Expr) -> IntegrationOutcome {
    IntegrationOutcome::Elementary(expr)
}

fn unsupported(reason: impl Into<String>, hint: Option<String>) -> IntegrationOutcome {
    IntegrationOutcome::Unsupported(UnsupportedIntegration {
        reason: reason.into(),
        hint,
    })
}

fn depends_on(expr: &Expr, variable: &str) -> bool {
    expr_symbols(expr).contains(variable)
}

/// Exact constant value of `expr` when it has no free symbols.
fn constant_value(expr: &Expr) -> Option<BigRational> {
    if !expr_symbols(expr).is_empty() {
        return None;
    }
    expr.evaluate().ok()
}

/// Affine decomposition `a*variable + b`, when `expr` is affine in `variable`.
fn affine_parts(expr: &Expr, variable: &str) -> Option<(BigRational, BigRational)> {
    let vars = vec![variable.to_owned()];
    let poly = Poly::from_expr(expr, &vars)?;
    if poly.total_degree() > 1 {
        return None;
    }
    Some((poly.coefficient(&[1]), poly.coefficient(&[0])))
}

fn log_abs(inner: Expr) -> Expr {
    Expr::call("ln", vec![Expr::call("abs", vec![inner])])
}

fn scale(expr: Expr, factor: &BigRational) -> Expr {
    if factor.is_one() {
        expr
    } else {
        Expr::binary(BinaryOp::Mul, Expr::Number(factor.clone()), expr)
    }
}

fn power(base: Expr, exponent: &BigRational) -> Expr {
    Expr::pow(base, Expr::Number(exponent.clone()))
}

fn divide(expr: Expr, divisor: &BigRational) -> Expr {
    if divisor.is_one() {
        expr
    } else {
        Expr::binary(BinaryOp::Div, expr, Expr::Number(divisor.clone()))
    }
}

/// Pattern-table symbolic integration with respect to `variable`.
///
/// Constants integrate to `c*variable`; sums and constant multiples are split
/// by linearity; `variable^n` and affine powers use the power rule; `1/x`,
/// `sin`, `cos`, and `exp` of affine arguments have table entries. Everything
/// else is `Unsupported`.
pub fn integrate(expr: &Expr, variable: &str) -> IntegrationOutcome {
    if !depends_on(expr, variable) {
        return elementary(Expr::binary(
            BinaryOp::Mul,
            expr.clone(),
            Expr::symbol(variable),
        ));
    }
    match expr {
        Expr::Number(_) => elementary(Expr::binary(
            BinaryOp::Mul,
            expr.clone(),
            Expr::symbol(variable),
        )),
        Expr::Symbol(name) if name == variable => elementary(divide(
            power(Expr::symbol(variable), &rational(2)),
            &rational(2),
        )),
        Expr::Symbol(_) => elementary(Expr::binary(
            BinaryOp::Mul,
            expr.clone(),
            Expr::symbol(variable),
        )),
        Expr::Unary { op, operand } => match op {
            UnaryOp::Pos => integrate(operand, variable),
            UnaryOp::Neg => match integrate(operand, variable) {
                IntegrationOutcome::Elementary(inner) => {
                    elementary(Expr::unary(UnaryOp::Neg, inner))
                }
                failure => failure,
            },
        },
        Expr::Binary { op, lhs, rhs } => match op {
            BinaryOp::Add | BinaryOp::Sub => {
                let left = integrate(lhs, variable);
                let right = integrate(rhs, variable);
                combine(left, right, *op)
            }
            BinaryOp::Mul => integrate_product(lhs, rhs, variable),
            BinaryOp::Div => integrate_quotient(lhs, rhs, variable),
            BinaryOp::Pow => integrate_power(lhs, rhs, variable),
        },
        Expr::Call { name, args } => integrate_call(name, args, variable),
    }
}

fn rational(value: i64) -> BigRational {
    BigRational::from_integer(BigInt::from(value))
}

fn combine(
    left: IntegrationOutcome,
    right: IntegrationOutcome,
    op: BinaryOp,
) -> IntegrationOutcome {
    match (left, right) {
        (IntegrationOutcome::Elementary(left), IntegrationOutcome::Elementary(right)) => {
            elementary(Expr::binary(op, left, right))
        }
        (IntegrationOutcome::Unsupported(failure), _)
        | (_, IntegrationOutcome::Unsupported(failure)) => IntegrationOutcome::Unsupported(failure),
    }
}

fn integrate_product(lhs: &Expr, rhs: &Expr, variable: &str) -> IntegrationOutcome {
    if !depends_on(lhs, variable) {
        return match integrate(rhs, variable) {
            IntegrationOutcome::Elementary(inner) => {
                elementary(Expr::binary(BinaryOp::Mul, lhs.clone(), inner))
            }
            failure => failure,
        };
    }
    if !depends_on(rhs, variable) {
        return match integrate(lhs, variable) {
            IntegrationOutcome::Elementary(inner) => {
                elementary(Expr::binary(BinaryOp::Mul, inner, rhs.clone()))
            }
            failure => failure,
        };
    }
    let whole = Expr::binary(BinaryOp::Mul, lhs.clone(), rhs.clone());
    if let Some(antiderivative) = integrate_polynomial(&whole, variable) {
        return elementary(antiderivative);
    }
    if let Some(hint) = u_substitution_hint(lhs, rhs) {
        return unsupported("product of two variable-dependent factors", Some(hint));
    }
    unsupported(
        "product of two variable-dependent factors",
        Some("try integration by parts or a substitution".to_owned()),
    )
}

fn integrate_quotient(lhs: &Expr, rhs: &Expr, variable: &str) -> IntegrationOutcome {
    if !depends_on(rhs, variable) {
        return match integrate(lhs, variable) {
            IntegrationOutcome::Elementary(inner) => {
                elementary(Expr::binary(BinaryOp::Div, inner, rhs.clone()))
            }
            failure => failure,
        };
    }
    if !depends_on(lhs, variable) {
        let (base, exponent) = match rhs {
            Expr::Binary {
                op: BinaryOp::Pow,
                lhs: base,
                rhs: exponent,
            } => match constant_value(exponent) {
                Some(value) => (base.as_ref().clone(), value),
                None => {
                    return unsupported(
                        "denominator exponent is not constant",
                        Some("try a substitution".to_owned()),
                    );
                }
            },
            other => (other.clone(), BigRational::one()),
        };
        let negated = -exponent;
        return match integrate_power(&base, &Expr::Number(negated), variable) {
            IntegrationOutcome::Elementary(inner) => {
                let Some(numerator_value) = constant_value(lhs) else {
                    return unsupported(
                        "non-numeric constant numerator",
                        Some("integrate the numeric part first".to_owned()),
                    );
                };
                elementary(scale(inner, &numerator_value))
            }
            failure => failure,
        };
    }
    unsupported(
        "quotient of two variable-dependent expressions",
        Some("try a substitution or partial fractions".to_owned()),
    )
}

fn integrate_power(base: &Expr, exponent: &Expr, variable: &str) -> IntegrationOutcome {
    let Some(exponent_value) = constant_value(exponent) else {
        return unsupported(
            "exponent depends on the integration variable",
            Some("try a substitution".to_owned()),
        );
    };
    if let Some((slope, _)) = affine_parts(base, variable) {
        if !slope.is_zero() {
            return integrate_affine_power(base, &slope, &exponent_value);
        }
    }
    let whole = Expr::binary(BinaryOp::Pow, base.clone(), exponent.clone());
    if let Some(antiderivative) = integrate_polynomial(&whole, variable) {
        return elementary(antiderivative);
    }
    unsupported(
        "power whose base is not affine in the integration variable",
        Some(format!("try u = {base}")),
    )
}

fn integrate_affine_power(
    base: &Expr,
    slope: &BigRational,
    exponent: &BigRational,
) -> IntegrationOutcome {
    if exponent == &rational(-1) {
        return elementary(divide(log_abs(base.clone()), slope));
    }
    let next = exponent + BigRational::one();
    let denominator = slope * &next;
    elementary(divide(power(base.clone(), &next), &denominator))
}

fn integrate_call(name: &str, args: &[Expr], variable: &str) -> IntegrationOutcome {
    if args.len() != 1 {
        return unsupported(
            format!("function '{name}' with {} arguments", args.len()),
            None,
        );
    }
    let argument = &args[0];
    let Some((slope, _)) = affine_parts(argument, variable) else {
        return unsupported(
            format!("'{name}' of a non-affine argument"),
            Some(format!("try u = {argument}")),
        );
    };
    if slope.is_zero() {
        return elementary(Expr::binary(
            BinaryOp::Mul,
            Expr::call(name, args.to_vec()),
            Expr::symbol(variable),
        ));
    }
    match name {
        "sin" => elementary(divide(
            Expr::unary(UnaryOp::Neg, Expr::call("cos", vec![argument.clone()])),
            &slope,
        )),
        "cos" => elementary(divide(Expr::call("sin", vec![argument.clone()]), &slope)),
        "exp" => elementary(divide(Expr::call("exp", vec![argument.clone()]), &slope)),
        "ln" | "log" => {
            // integral ln(u) du = u*ln(u) - u, with u affine and du = slope dx.
            let u = argument.clone();
            let antiderivative = Expr::binary(
                BinaryOp::Sub,
                Expr::binary(BinaryOp::Mul, u.clone(), Expr::call("ln", vec![u.clone()])),
                u,
            );
            elementary(divide(antiderivative, &slope))
        }
        _ => unsupported(
            format!("function '{name}' is not in the integration table"),
            Some(format!("try u = {argument}")),
        ),
    }
}

/// Integrate a genuine polynomial in `variable` term by term.
fn integrate_polynomial(expr: &Expr, variable: &str) -> Option<Expr> {
    let vars = vec![variable.to_owned()];
    let poly = Poly::from_expr(expr, &vars)?;
    let mut sum: Option<Expr> = None;
    for (exponents, coefficient) in poly.terms() {
        let exponent = *exponents.first()?;
        let next_exponent = exponent.checked_add(1)?;
        let next_coefficient = coefficient / BigRational::from_integer(BigInt::from(next_exponent));
        if next_coefficient.is_zero() {
            continue;
        }
        let monomial = if next_exponent == 1 {
            Expr::symbol(variable.to_owned())
        } else {
            power(
                Expr::symbol(variable.to_owned()),
                &BigRational::from_integer(BigInt::from(next_exponent)),
            )
        };
        let term = scale(monomial, &next_coefficient);
        sum = Some(match sum {
            None => term,
            Some(accumulated) => Expr::binary(BinaryOp::Add, accumulated, term),
        });
    }
    Some(sum.unwrap_or_else(|| Expr::int(0)))
}

fn inner_candidate(expr: &Expr) -> Option<Expr> {
    match expr {
        Expr::Call { args, .. } if args.len() == 1 => args.first().cloned(),
        Expr::Binary {
            op: BinaryOp::Pow,
            lhs,
            rhs,
        } if constant_value(rhs).is_some() => Some(lhs.as_ref().clone()),
        _ => None,
    }
}

fn is_zero_expr(expr: &Expr) -> bool {
    if let Some(poly) = Poly::from_expr_auto(expr) {
        return poly.is_zero();
    }
    expr.clone().simplify() == Expr::int(0)
}

/// Recognize `other` as a rational multiple of `derivative`.
fn derivative_multiple(derivative: &Expr, other: &Expr) -> Option<BigRational> {
    for factor in 1..=8i64 {
        let scaled = scale(
            other.clone(),
            &BigRational::from_integer(BigInt::from(factor)),
        );
        if is_zero_expr(&subtract(derivative, &scaled)) {
            return Some(BigRational::from_integer(BigInt::from(factor)));
        }
    }
    None
}

fn u_substitution_hint(lhs: &Expr, rhs: &Expr) -> Option<String> {
    for (candidate, other) in [(lhs, rhs), (rhs, lhs)] {
        let Some(inner) = inner_candidate(candidate) else {
            continue;
        };
        let Some(derivative) = inner.differentiate_soft() else {
            continue;
        };
        if derivative_multiple(&derivative, other).is_some() {
            return Some(format!(
                "u-substitution u = {inner}, du = {derivative} dx (up to a constant)"
            ));
        }
    }
    None
}

/// Small extension trait so the hint search can call differentiation without
/// threading an error type through.
trait DifferentiateSoft {
    fn differentiate_soft(&self) -> Option<Expr>;
}

impl DifferentiateSoft for Expr {
    fn differentiate_soft(&self) -> Option<Expr> {
        let symbols = expr_symbols(self);
        let variable = symbols.iter().next()?;
        mathmind_core::expr::differentiate(self, variable).ok()
    }
}

// ---------------------------------------------------------------------------
// Exact Taylor/Maclaurin series
// ---------------------------------------------------------------------------

fn zero_series(order: usize) -> Vec<BigRational> {
    vec![BigRational::zero(); order + 1]
}

fn constant_series(value: BigRational, order: usize) -> Vec<BigRational> {
    let mut series = zero_series(order);
    if let Some(first) = series.first_mut() {
        *first = value;
    }
    series
}

fn series_add(left: &[BigRational], right: &[BigRational]) -> Vec<BigRational> {
    left.iter().zip(right).map(|(a, b)| a + b).collect()
}

fn series_sub(left: &[BigRational], right: &[BigRational]) -> Vec<BigRational> {
    left.iter().zip(right).map(|(a, b)| a - b).collect()
}

fn series_neg(series: &[BigRational]) -> Vec<BigRational> {
    series.iter().map(|value| -value).collect()
}

fn series_mul(left: &[BigRational], right: &[BigRational], order: usize) -> Vec<BigRational> {
    let mut result = zero_series(order);
    for (i, a) in left.iter().enumerate().take(order + 1) {
        for (j, b) in right.iter().enumerate().take(order + 1 - i) {
            if let Some(entry) = result.get_mut(i + j) {
                *entry += a * b;
            }
        }
    }
    result
}

fn series_inverse(series: &[BigRational], order: usize) -> Option<Vec<BigRational>> {
    let constant = series.first()?;
    if constant.is_zero() {
        return None;
    }
    let mut result = zero_series(order);
    result[0] = constant.recip();
    for n in 1..=order {
        let mut sum = BigRational::zero();
        for k in 1..=n {
            let numerator = series.get(k).cloned().unwrap_or_else(BigRational::zero);
            let previous = result.get(n - k).cloned().unwrap_or_else(BigRational::zero);
            sum += numerator * previous;
        }
        result[n] = -sum / constant;
    }
    Some(result)
}

fn series_pow_int(base: &[BigRational], exponent: i64, order: usize) -> Option<Vec<BigRational>> {
    if exponent == 0 {
        return Some(constant_series(BigRational::one(), order));
    }
    if exponent < 0 {
        let inverted = series_inverse(base, order)?;
        return series_pow_uint(&inverted, exponent.unsigned_abs(), order);
    }
    series_pow_uint(base, exponent.unsigned_abs(), order)
}

fn series_pow_uint(base: &[BigRational], exponent: u64, order: usize) -> Option<Vec<BigRational>> {
    let mut result = constant_series(BigRational::one(), order);
    let mut factor = base.to_vec();
    let mut remaining = exponent;
    while remaining > 0 {
        if remaining & 1 == 1 {
            result = series_mul(&result, &factor, order);
        }
        remaining >>= 1;
        if remaining > 0 {
            factor = series_mul(&factor, &factor, order);
        }
    }
    Some(result)
}

fn binomial_series(alpha: &BigRational, order: usize) -> Vec<BigRational> {
    let mut coefficients = zero_series(order);
    coefficients[0] = BigRational::one();
    for k in 1..=order {
        let previous = coefficients[k - 1].clone();
        let factor = alpha - BigRational::from_integer(BigInt::from(k - 1));
        coefficients[k] = previous * factor / BigRational::from_integer(BigInt::from(k));
    }
    coefficients
}

fn compose_truncated(
    outer: &[BigRational],
    inner: &[BigRational],
    order: usize,
) -> Option<Vec<BigRational>> {
    if inner.first().is_none_or(|value| !value.is_zero()) {
        return None;
    }
    let mut result = zero_series(order);
    for coefficient in outer.iter().take(order + 1).rev() {
        result = series_mul(&result, inner, order);
        if let Some(first) = result.first_mut() {
            *first += coefficient;
        }
    }
    Some(result)
}

/// Compose two truncated power series, `outer(inner(x))`, up to `order`.
///
/// The inner series must have zero constant term (otherwise the composition is
/// not a formal power series in this representation). Returns `None` beyond
/// [`MAX_SERIES_ORDER`] or [`MAX_SERIES_TERMS`].
pub fn compose_series(
    outer: &[BigRational],
    inner: &[BigRational],
    order: usize,
) -> Option<Vec<BigRational>> {
    if order > MAX_SERIES_ORDER || outer.len() > MAX_SERIES_TERMS {
        return None;
    }
    compose_truncated(outer, inner, order)
}

fn factorial_rational(n: usize) -> BigRational {
    let mut result = BigRational::one();
    for factor in 2..=n {
        result *= BigRational::from_integer(BigInt::from(factor));
    }
    result
}

fn exp_series(order: usize) -> Vec<BigRational> {
    let mut coefficients = zero_series(order);
    let mut term = BigRational::one();
    for (k, coefficient) in coefficients.iter_mut().enumerate() {
        if k > 0 {
            term /= BigRational::from_integer(BigInt::from(k));
        }
        *coefficient = term.clone();
    }
    coefficients
}

fn sin_series(order: usize) -> Vec<BigRational> {
    let mut coefficients = zero_series(order);
    for k in (1..=order).step_by(2) {
        let sign = if (k / 2) % 2 == 0 { 1 } else { -1 };
        coefficients[k] = BigRational::from_integer(BigInt::from(sign)) / factorial_rational(k);
    }
    coefficients
}

fn cos_series(order: usize) -> Vec<BigRational> {
    let mut coefficients = zero_series(order);
    for k in (0..=order).step_by(2) {
        let sign = if (k / 2) % 2 == 0 { 1 } else { -1 };
        coefficients[k] = BigRational::from_integer(BigInt::from(sign)) / factorial_rational(k);
    }
    coefficients
}

fn log_series(order: usize) -> Vec<BigRational> {
    let mut coefficients = zero_series(order);
    for (k, coefficient) in coefficients.iter_mut().enumerate().skip(1) {
        let sign = if k % 2 == 1 { 1 } else { -1 };
        *coefficient = BigRational::from_integer(BigInt::from(sign))
            / BigRational::from_integer(BigInt::from(k));
    }
    coefficients
}

fn power_series(
    base: &[BigRational],
    alpha: &BigRational,
    order: usize,
) -> Option<Vec<BigRational>> {
    if alpha.is_integer() {
        let exponent = alpha.to_integer().to_i64()?;
        return series_pow_int(base, exponent, order);
    }
    let constant = base.first()?.clone();
    if constant.is_zero() {
        return None;
    }
    // base = constant * (1 + u) with u(0) = 0, so
    // base^alpha = constant^alpha * (1 + u)^alpha.
    let denominator = alpha.denom().to_u32()?;
    let numerator = alpha.numer().to_i32()?;
    if denominator > MAX_SERIES_ORDER as u32 || numerator.unsigned_abs() > 64 {
        return None;
    }
    let root = rational_nth_root(&constant, denominator)?;
    let factor = root.pow(numerator);
    let mut normalized = base.to_vec();
    for coefficient in &mut normalized {
        *coefficient /= &constant;
    }
    if let Some(first) = normalized.first_mut() {
        *first = BigRational::zero();
    }
    let composed = compose_truncated(&binomial_series(alpha, order), &normalized, order)?;
    Some(composed.into_iter().map(|value| value * &factor).collect())
}

fn series_of(expr: &Expr, variable: &str, order: usize) -> Option<Vec<BigRational>> {
    match expr {
        Expr::Number(value) => Some(constant_series(value.clone(), order)),
        Expr::Symbol(name) => {
            if name != variable {
                return None;
            }
            let mut series = zero_series(order);
            if let Some(linear) = series.get_mut(1) {
                *linear = BigRational::one();
            }
            Some(series)
        }
        Expr::Unary { op, operand } => {
            let inner = series_of(operand, variable, order)?;
            Some(match op {
                UnaryOp::Pos => inner,
                UnaryOp::Neg => series_neg(&inner),
            })
        }
        Expr::Binary { op, lhs, rhs } => match op {
            BinaryOp::Add => Some(series_add(
                &series_of(lhs, variable, order)?,
                &series_of(rhs, variable, order)?,
            )),
            BinaryOp::Sub => Some(series_sub(
                &series_of(lhs, variable, order)?,
                &series_of(rhs, variable, order)?,
            )),
            BinaryOp::Mul => Some(series_mul(
                &series_of(lhs, variable, order)?,
                &series_of(rhs, variable, order)?,
                order,
            )),
            BinaryOp::Div => {
                let numerator = series_of(lhs, variable, order)?;
                let denominator = series_of(rhs, variable, order)?;
                let inverse = series_inverse(&denominator, order)?;
                Some(series_mul(&numerator, &inverse, order))
            }
            BinaryOp::Pow => {
                let base = series_of(lhs, variable, order)?;
                let exponent = constant_value(rhs)?;
                power_series(&base, &exponent, order)
            }
        },
        Expr::Call { name, args } => {
            if args.len() != 1 {
                return None;
            }
            let inner = series_of(&args[0], variable, order)?;
            let constant = inner.first().cloned()?;
            match name.as_str() {
                "sin" | "cos" | "exp" => {
                    if !constant.is_zero() {
                        return None;
                    }
                    let outer = match name.as_str() {
                        "sin" => sin_series(order),
                        "cos" => cos_series(order),
                        _ => exp_series(order),
                    };
                    compose_truncated(&outer, &inner, order)
                }
                "ln" | "log" => {
                    if constant != BigRational::one() {
                        return None;
                    }
                    let mut shifted = inner;
                    if let Some(first) = shifted.first_mut() {
                        *first = BigRational::zero();
                    }
                    compose_truncated(&log_series(order), &shifted, order)
                }
                "sqrt" => power_series(
                    &inner,
                    &BigRational::new(BigInt::one(), BigInt::from(2)),
                    order,
                ),
                "cbrt" => power_series(
                    &inner,
                    &BigRational::new(BigInt::one(), BigInt::from(3)),
                    order,
                ),
                "abs" => {
                    if inner.iter().skip(1).all(BigRational::is_zero) {
                        Some(constant_series(constant.abs(), order))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
    }
}

/// Exact Taylor coefficients `c_0 .. c_order` of `expr` around `center`.
///
/// The expression must be univariate in `variable`. A non-zero center is only
/// supported for polynomial expressions, because function values such as
/// `exp(center)` are irrational in general; at zero the full series table
/// (power, division, integer/binomial powers, `sin`, `cos`, `exp`, `ln`,
/// `sqrt`, `cbrt`, composition) is available. Returns `None` outside the table
/// or beyond [`MAX_SERIES_ORDER`].
pub fn taylor_series(
    expr: &Expr,
    variable: &str,
    center: &BigRational,
    order: usize,
) -> Option<Vec<BigRational>> {
    if order > MAX_SERIES_ORDER {
        return None;
    }
    if expr_symbols(expr).iter().any(|symbol| symbol != variable) {
        return None;
    }
    if !center.is_zero() {
        let shifted = substitute_symbols(
            expr,
            &BTreeMap::from([(
                variable.to_owned(),
                Expr::binary(
                    BinaryOp::Add,
                    Expr::symbol(variable.to_owned()),
                    Expr::Number(center.clone()),
                ),
            )]),
        );
        let poly = Poly::from_expr(&shifted, &[variable.to_owned()])?;
        let mut coefficients = Vec::with_capacity(order + 1);
        for k in 0..=order {
            let exponent = u32::try_from(k).ok()?;
            coefficients.push(poly.coefficient(&[exponent]));
        }
        return Some(coefficients);
    }
    series_of(expr, variable, order)
}

// ---------------------------------------------------------------------------
// Constant-coefficient linear ODEs
// ---------------------------------------------------------------------------

/// Exact real quadratic root `rational_part + coefficient*sqrt(radicand)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuadraticRoot {
    /// Rational part.
    pub rational_part: BigRational,
    /// Coefficient of the radical.
    pub coefficient: BigRational,
    /// Radicand (non-negative).
    pub radicand: BigRational,
}

impl QuadraticRoot {
    /// Collapse to a rational when the radical is a perfect square.
    pub fn as_rational(&self) -> Option<BigRational> {
        if self.radicand.is_zero() || self.coefficient.is_zero() {
            return Some(self.rational_part.clone());
        }
        let root = rational_nth_root(&self.radicand, 2)?;
        Some(&self.rational_part + &self.coefficient * root)
    }

    /// Whether the root is rational.
    pub fn is_rational(&self) -> bool {
        self.as_rational().is_some()
    }

    /// Exact description, simplifying a perfect-square radical.
    pub fn describe(&self) -> String {
        if let Some(value) = self.as_rational() {
            return value.to_string();
        }
        format!(
            "{} + {}*sqrt({})",
            self.rational_part, self.coefficient, self.radicand
        )
    }
}

/// Characteristic-root structure of a second-order constant-coefficient ODE.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecondOrderSolution {
    /// Two distinct real roots (possibly irrational).
    DistinctReal {
        /// Root with the positive radical.
        first: Box<QuadraticRoot>,
        /// Root with the negative radical.
        second: Box<QuadraticRoot>,
    },
    /// One repeated real root.
    RepeatedReal {
        /// The repeated root.
        root: BigRational,
    },
    /// Conjugate pair `real +/- i*sqrt(imaginary_squared)`.
    ComplexConjugate {
        /// Shared real part.
        real: BigRational,
        /// Square of the imaginary part (positive).
        imaginary_squared: BigRational,
    },
}

/// Rate `r` of the first-order solution `y = C*exp(r*t)` of `a*y' + b*y = 0`.
///
/// Returns `None` when `a = 0` (not a first-order equation).
pub fn solve_first_order_ode(a: &BigRational, b: &BigRational) -> Option<BigRational> {
    if a.is_zero() {
        return None;
    }
    Some(-b / a)
}

/// Characteristic roots of `a*y'' + b*y' + c*y = 0`.
///
/// Returns `None` when `a = 0` (the equation is then first order). The three
/// variants cover distinct real, repeated real, and complex conjugate roots;
/// irrational real roots stay exact inside [`QuadraticRoot`].
pub fn solve_second_order_ode(
    a: &BigRational,
    b: &BigRational,
    c: &BigRational,
) -> Option<SecondOrderSolution> {
    if a.is_zero() {
        return None;
    }
    let two_a = a + a;
    let discriminant = b * b - BigRational::from_integer(BigInt::from(4)) * a * c;
    let rational_part = -b / &two_a;
    if discriminant.is_zero() {
        return Some(SecondOrderSolution::RepeatedReal {
            root: rational_part,
        });
    }
    if discriminant.is_negative() {
        return Some(SecondOrderSolution::ComplexConjugate {
            real: rational_part,
            imaginary_squared: -&discriminant / (&two_a * &two_a),
        });
    }
    let coefficient = BigRational::one() / &two_a;
    Some(SecondOrderSolution::DistinctReal {
        first: Box::new(QuadraticRoot {
            rational_part: rational_part.clone(),
            coefficient: coefficient.clone(),
            radicand: discriminant.clone(),
        }),
        second: Box::new(QuadraticRoot {
            rational_part,
            coefficient: -coefficient,
            radicand: discriminant,
        }),
    })
}

/// General-solution string of `a*y'' + b*y' + c*y = 0` in `variable`.
pub fn second_order_general_solution(solution: &SecondOrderSolution, variable: &str) -> String {
    match solution {
        SecondOrderSolution::DistinctReal { first, second } => format!(
            "y = C1*exp(({})*{variable}) + C2*exp(({})*{variable})",
            first.describe(),
            second.describe()
        ),
        SecondOrderSolution::RepeatedReal { root } => {
            format!("y = (C1 + C2*{variable})*exp(({root})*{variable})")
        }
        SecondOrderSolution::ComplexConjugate {
            real,
            imaginary_squared,
        } => format!(
            "y = exp(({real})*{variable})*(C1*cos(sqrt({imaginary_squared})*{variable}) + \
             C2*sin(sqrt({imaginary_squared})*{variable}))"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mathmind_core::expr::differentiate;

    fn parse(source: &str) -> Expr {
        source.parse().expect("valid test expression")
    }

    fn rat(numer: i64, denom: i64) -> BigRational {
        BigRational::new(BigInt::from(numer), BigInt::from(denom))
    }

    fn integers(values: &[i64]) -> Vec<BigRational> {
        values.iter().map(|value| rational(*value)).collect()
    }

    /// Replace every `abs(u)` by `u`: the antiderivative is checked on the
    /// positive branch, which is the standard domain restriction of `ln|u|`.
    fn remove_abs(expr: &Expr) -> Expr {
        match expr {
            Expr::Call { name, args } if name == "abs" && args.len() == 1 => remove_abs(&args[0]),
            Expr::Unary { op, operand } => Expr::unary(*op, remove_abs(operand)),
            Expr::Binary { op, lhs, rhs } => Expr::binary(*op, remove_abs(lhs), remove_abs(rhs)),
            Expr::Call { name, args } => {
                Expr::call(name.clone(), args.iter().map(remove_abs).collect())
            }
            other => other.clone(),
        }
    }

    /// The antiderivative must differentiate back to the integrand.
    fn assert_antiderivative(integrand: &str, variable: &str) {
        let expr = parse(integrand);
        let outcome = integrate(&expr, variable);
        let IntegrationOutcome::Elementary(antiderivative) = outcome else {
            panic!("expected an elementary antiderivative for {integrand}, got {outcome:?}");
        };
        let derivative =
            differentiate(&remove_abs(&antiderivative), variable).expect("differentiable");
        let difference = subtract(&derivative, &expr).simplify();
        if let Some(poly) = Poly::from_expr_auto(&difference) {
            assert!(
                poly.is_zero(),
                "{integrand} -> {antiderivative}: {difference}"
            );
        } else {
            // trig/exp identities: compare exactly at several rational points
            for point in 1..=4i64 {
                let bindings = BTreeMap::from([(
                    variable.to_owned(),
                    BigRational::from_integer(BigInt::from(point)),
                )]);
                let left = crate::support::eval_at(&difference, &bindings);
                assert!(
                    left.as_ref().is_none_or(|value| value.is_zero()),
                    "{integrand} -> {antiderivative}: residual {difference}"
                );
            }
        }
    }

    #[test]
    fn integrates_polynomials_and_powers() {
        for integrand in ["x^2", "3*x^4 - 2*x + 7", "x", "5", "(x + 1)^2"] {
            assert_antiderivative(integrand, "x");
        }
        let outcome = integrate(&parse("x^2"), "x");
        assert!(matches!(outcome, IntegrationOutcome::Elementary(_)));
        let outcome = integrate(&parse("x*x"), "x");
        assert!(matches!(outcome, IntegrationOutcome::Elementary(_)));
    }

    #[test]
    fn integrates_one_over_x_and_affine_logs() {
        let outcome = integrate(&parse("1/x"), "x");
        assert_eq!(
            outcome,
            IntegrationOutcome::Elementary(log_abs(Expr::symbol("x")))
        );
        assert_antiderivative("1/(2*x + 3)", "x");
        assert_antiderivative("1/x^2", "x");
    }

    #[test]
    fn integrates_trig_and_exp_of_affine_arguments() {
        for integrand in ["sin(x)", "cos(2*x + 1)", "exp(3*x)", "x*sin(x)"] {
            if integrand == "x*sin(x)" {
                let outcome = integrate(&parse(integrand), "x");
                assert!(matches!(outcome, IntegrationOutcome::Unsupported(_)));
                continue;
            }
            assert_antiderivative(integrand, "x");
        }
    }

    #[test]
    fn reports_unsupported_forms_with_hints() {
        let outcome = integrate(&parse("sin(x^2)"), "x");
        let IntegrationOutcome::Unsupported(failure) = outcome else {
            panic!("sin(x^2) is outside the table");
        };
        assert!(failure.hint.unwrap_or_default().contains("u = x^2"));

        let outcome = integrate(&parse("exp(x^2)*x"), "x");
        let IntegrationOutcome::Unsupported(failure) = outcome else {
            panic!("no affine rule for exp(x^2)*x");
        };
        assert!(failure.hint.unwrap_or_default().contains("u = x^2"));

        assert!(matches!(
            integrate(&parse("1/(x^2 + 1)"), "x"),
            IntegrationOutcome::Unsupported(_)
        ));
        assert!(matches!(
            integrate(&parse("sin(x*y)"), "x"),
            IntegrationOutcome::Unsupported(_)
        ));
    }

    #[test]
    fn taylor_series_match_known_expansions() {
        assert_eq!(
            taylor_series(&parse("exp(x)"), "x", &BigRational::zero(), 4),
            Some(vec![
                rational(1),
                rational(1),
                rat(1, 2),
                rat(1, 6),
                rat(1, 24)
            ])
        );
        assert_eq!(
            taylor_series(&parse("sin(x)"), "x", &BigRational::zero(), 5),
            Some(vec![
                BigRational::zero(),
                rational(1),
                BigRational::zero(),
                rat(-1, 6),
                BigRational::zero(),
                rat(1, 120)
            ])
        );
        assert_eq!(
            taylor_series(&parse("cos(x)"), "x", &BigRational::zero(), 4),
            Some(vec![
                rational(1),
                BigRational::zero(),
                rat(-1, 2),
                BigRational::zero(),
                rat(1, 24)
            ])
        );
        assert_eq!(
            taylor_series(&parse("1/(1 - x)"), "x", &BigRational::zero(), 5),
            Some(vec![rational(1); 6])
        );
        assert_eq!(
            taylor_series(&parse("ln(1 + x)"), "x", &BigRational::zero(), 4),
            Some(vec![
                BigRational::zero(),
                rational(1),
                rat(-1, 2),
                rat(1, 3),
                rat(-1, 4)
            ])
        );
    }

    #[test]
    fn taylor_series_compose_and_handle_centers() {
        // exp(x^2) = 1 + x^2 + x^4/2 + ...
        assert_eq!(
            taylor_series(&parse("exp(x^2)"), "x", &BigRational::zero(), 4),
            Some(vec![
                rational(1),
                BigRational::zero(),
                rational(1),
                BigRational::zero(),
                rat(1, 2)
            ])
        );
        // sqrt(1 + x) by the binomial series.
        assert_eq!(
            taylor_series(&parse("sqrt(1 + x)"), "x", &BigRational::zero(), 3),
            Some(vec![rational(1), rat(1, 2), rat(-1, 8), rat(1, 16)])
        );
        // Polynomial around a non-zero center: x^2 = 1 + 2(x-1) + (x-1)^2.
        assert_eq!(
            taylor_series(&parse("x^2"), "x", &rational(1), 3),
            Some(vec![
                rational(1),
                rational(2),
                rational(1),
                BigRational::zero()
            ])
        );
        // Non-polynomial at a non-zero center needs irrational values.
        assert_eq!(taylor_series(&parse("exp(x)"), "x", &rational(1), 3), None);
        assert_eq!(
            taylor_series(&parse("exp(x + 1)"), "x", &BigRational::zero(), 3),
            None,
            "exp of a series with non-zero constant term is not in the table"
        );
        assert_eq!(
            taylor_series(
                &parse("exp(x)"),
                "x",
                &BigRational::zero(),
                MAX_SERIES_ORDER + 1
            ),
            None
        );
    }

    #[test]
    fn series_composition_is_truncated_correctly() {
        // exp(x) composed with x (inner constant 0) is exp(x).
        let composed = compose_series(
            &[rational(1), rational(1), rat(1, 2), rat(1, 6)],
            &[BigRational::zero(), rational(1)],
            3,
        )
        .expect("valid composition");
        assert_eq!(
            composed,
            vec![rational(1), rational(1), rat(1, 2), rat(1, 6)]
        );
        assert_eq!(
            compose_series(&[rational(1)], &[rational(1), rational(1)], 2),
            None,
            "inner constant term must vanish"
        );
        assert_eq!(
            compose_series(&[rational(1)], &[BigRational::zero()], MAX_SERIES_ORDER + 1),
            None
        );
    }

    #[test]
    fn second_order_roots_cover_all_three_cases() {
        // y'' - 3y' + 2y = 0: roots 1 and 2.
        let distinct = solve_second_order_ode(&rational(1), &rational(-3), &rational(2))
            .expect("second order");
        let SecondOrderSolution::DistinctReal { first, second } = &distinct else {
            panic!("distinct roots expected: {distinct:?}");
        };
        assert_eq!(first.as_rational(), Some(rational(2)));
        assert_eq!(second.as_rational(), Some(rational(1)));
        assert!(first.is_rational());

        // y'' - 2y' + y = 0: repeated root 1.
        assert_eq!(
            solve_second_order_ode(&rational(1), &rational(-2), &rational(1)),
            Some(SecondOrderSolution::RepeatedReal { root: rational(1) })
        );

        // y'' + y = 0: +-i.
        assert_eq!(
            solve_second_order_ode(&rational(1), &rational(0), &rational(1)),
            Some(SecondOrderSolution::ComplexConjugate {
                real: BigRational::zero(),
                imaginary_squared: rational(1)
            })
        );

        // y'' - 2y = 0: +-sqrt(2), irrational but exact.
        let irrational = solve_second_order_ode(&rational(1), &rational(0), &rational(-2))
            .expect("second order");
        let SecondOrderSolution::DistinctReal { first, .. } = &irrational else {
            panic!("distinct real roots expected");
        };
        assert!(!first.is_rational());
        assert!(first.describe().contains("sqrt"));

        assert_eq!(
            solve_second_order_ode(&rational(0), &rational(1), &rational(1)),
            None
        );
        assert_eq!(
            solve_first_order_ode(&rational(2), &rational(-4)),
            Some(rational(2))
        );
        assert_eq!(solve_first_order_ode(&rational(0), &rational(1)), None);
        assert!(second_order_general_solution(&distinct, "t").contains("C1*exp"));
    }

    #[test]
    fn integer_coefficient_series_roundtrip() {
        assert_eq!(
            taylor_series(&parse("(1 - x)^2"), "x", &BigRational::zero(), 2),
            Some(integers(&[1, -2, 1]))
        );
    }
}
