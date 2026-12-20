//! Exact number theory: primality, factorization, GCD/CRT, Diophantine
//! equations, Euler's totient, rational generating-function coefficients, and
//! integer-sequence pattern detection.
//!
//! Every routine is deterministic and bounded. Miller-Rabin uses the fixed
//! seven-base set that is proven for all `u64`, Pollard's rho restarts with
//! increasing constants under an iteration cap and falls back to bounded trial
//! division, and the generating-function extractor refuses indices beyond
//! [`MAX_GF_TERMS`].

use std::collections::BTreeMap;

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, Zero};

/// Largest sequence length inspected by [`detect_sequence_pattern`].
pub const MAX_SEQUENCE_LEN: usize = 256;
/// Highest finite-difference order considered for polynomial detection.
pub const MAX_PATTERN_DEGREE: usize = 16;
/// Largest number of coefficients extracted from a generating function.
pub const MAX_GF_TERMS: usize = 512;
/// Iteration cap for a single Pollard rho attempt.
pub const MAX_RHO_ITERATIONS: u64 = 1 << 20;
/// Number of rho attempts (with different constants) before trial division.
pub const MAX_RHO_ATTEMPTS: u64 = 8;
/// Trial-division cap used only when every rho attempt fails.
pub const MAX_TRIAL_DIVISOR: u64 = 1 << 20;
/// Largest exponent considered by perfect-power sequence detection.
pub const MAX_POWER_EXPONENT: u32 = 8;
/// Largest factorial offset considered by factorial detection.
pub const MAX_FACTORIAL_OFFSET: usize = 64;

// ---------------------------------------------------------------------------
// Modular arithmetic and primality
// ---------------------------------------------------------------------------

/// `a * b mod m` without overflow (uses the 128-bit intermediate).
fn mul_mod(a: u64, b: u64, m: u64) -> u64 {
    ((u128::from(a) * u128::from(b)) % u128::from(m)) as u64
}

/// `base^exponent mod modulus` by square-and-multiply.
fn pow_mod(mut base: u64, mut exponent: u64, modulus: u64) -> u64 {
    if modulus <= 1 {
        return 0;
    }
    base %= modulus;
    let mut result = 1u64;
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = mul_mod(result, base, modulus);
        }
        base = mul_mod(base, base, modulus);
        exponent >>= 1;
    }
    result
}

/// Deterministic Miller-Rabin primality test for `u64`.
///
/// The base set `{2, 325, 9375, 28178, 450775, 9780504, 1795265022}` is a
/// proven witness set for every `n < 2^64`, so the answer is exact, never
/// probabilistic.
pub fn is_prime(n: u64) -> bool {
    if n < 2 {
        return false;
    }
    for small in [2u64, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
        if n == small {
            return true;
        }
        if n % small == 0 {
            return false;
        }
    }
    let mut odd_part = n - 1;
    let mut twos = 0u32;
    while odd_part % 2 == 0 {
        odd_part /= 2;
        twos += 1;
    }
    'witness: for base in [2u64, 325, 9375, 28178, 450775, 9780504, 1795265022] {
        let base = base % n;
        if base == 0 {
            continue;
        }
        let mut value = pow_mod(base, odd_part, n);
        if value == 1 || value == n - 1 {
            continue;
        }
        for _ in 1..twos {
            value = mul_mod(value, value, n);
            if value == n - 1 {
                continue 'witness;
            }
        }
        return false;
    }
    true
}

// ---------------------------------------------------------------------------
// Pollard rho factorization
// ---------------------------------------------------------------------------

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let remainder = a % b;
        a = b;
        b = remainder;
    }
    a
}

fn integer_sqrt_u64(value: u64) -> u64 {
    if value < 2 {
        return value;
    }
    let mut x = value;
    let mut y = x / 2 + 1;
    while y < x {
        x = y;
        y = (((x as u128) + (value / x) as u128) / 2) as u64;
    }
    x
}

/// One Brent-style Pollard rho attempt with `f(x) = x^2 + c`.
fn pollard_rho(n: u64) -> Option<u64> {
    if n % 2 == 0 {
        return Some(2);
    }
    if n % 3 == 0 {
        return Some(3);
    }
    for constant in 1..=MAX_RHO_ATTEMPTS {
        let step = |value: u64| -> u64 {
            ((u128::from(mul_mod(value, value, n)) + u128::from(constant)) % u128::from(n)) as u64
        };
        let mut x = 2u64;
        let mut y = 2u64;
        let mut divisor = 1u64;
        let mut iterations = 0u64;
        while divisor == 1 && iterations < MAX_RHO_ITERATIONS {
            x = step(x);
            y = step(step(y));
            divisor = gcd_u64(x.abs_diff(y), n);
            iterations += 1;
        }
        if divisor != 1 && divisor != n {
            return Some(divisor);
        }
    }
    None
}

/// Prime factorization as sorted `(prime, exponent)` pairs.
///
/// Returns `None` for `0` and for a composite cofactor that survives every
/// bounded rho attempt and the trial-division fallback, so a partial
/// factorization is never reported as complete.
pub fn factorize(n: u64) -> Option<Vec<(u64, u32)>> {
    if n == 0 {
        return None;
    }
    if n == 1 {
        return Some(Vec::new());
    }
    let mut factors: BTreeMap<u64, u32> = BTreeMap::new();
    let mut remaining = n;
    for small in [2u64, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
        while remaining % small == 0 {
            *factors.entry(small).or_insert(0) += 1;
            remaining /= small;
        }
    }
    let mut stack = vec![remaining];
    while let Some(value) = stack.pop() {
        if value == 1 {
            continue;
        }
        if is_prime(value) {
            *factors.entry(value).or_insert(0) += 1;
            continue;
        }
        let divisor = match pollard_rho(value) {
            Some(divisor) => divisor,
            None => {
                let limit = integer_sqrt_u64(value).min(MAX_TRIAL_DIVISOR);
                let mut candidate = 41u64;
                let mut found = None;
                while candidate <= limit {
                    if value % candidate == 0 {
                        found = Some(candidate);
                        break;
                    }
                    candidate += 2;
                }
                found?
            }
        };
        if divisor <= 1 || divisor >= value {
            return None;
        }
        stack.push(divisor);
        stack.push(value / divisor);
    }
    Some(factors.into_iter().collect())
}

/// Euler's totient `phi(n)`, computed exactly from the prime factorization.
///
/// `phi(0) = 0` is returned by convention; `phi(1) = 1`. `None` propagates the
/// bounded-factorization failure of [`factorize`].
pub fn euler_totient(n: u64) -> Option<u64> {
    if n == 0 {
        return Some(0);
    }
    let factors = factorize(n)?;
    let mut result = 1u64;
    for (prime, exponent) in factors {
        // phi(p^e) = p^(e-1) * (p - 1); checked to refuse silent overflow.
        let power = prime.checked_pow(exponent.checked_sub(1)?)?;
        result = result.checked_mul(power)?.checked_mul(prime - 1)?;
    }
    Some(result)
}

// ---------------------------------------------------------------------------
// Extended GCD, CRT, linear Diophantine equations
// ---------------------------------------------------------------------------

/// Extended Euclidean algorithm: `(g, x, y)` with `a*x + b*y = g` and
/// `g = gcd(a, b) >= 0`.
pub fn extended_gcd(a: &BigInt, b: &BigInt) -> (BigInt, BigInt, BigInt) {
    let (mut old_r, mut r) = (a.clone(), b.clone());
    let (mut old_s, mut s) = (BigInt::one(), BigInt::zero());
    let (mut old_t, mut t) = (BigInt::zero(), BigInt::one());
    while !r.is_zero() {
        let quotient = &old_r / &r;
        let next_r = &old_r - &quotient * &r;
        old_r = std::mem::replace(&mut r, next_r);
        let next_s = &old_s - &quotient * &s;
        old_s = std::mem::replace(&mut s, next_s);
        let next_t = &old_t - &quotient * &t;
        old_t = std::mem::replace(&mut t, next_t);
    }
    if old_r.is_negative() {
        (-old_r, -old_s, -old_t)
    } else {
        (old_r, old_s, old_t)
    }
}

/// Reduce `value` into `[0, modulus)` for a positive modulus.
fn normalize_mod(value: &BigInt, modulus: &BigInt) -> BigInt {
    ((value % modulus) + modulus) % modulus
}

/// Chinese Remainder Theorem for arbitrary (not necessarily coprime) moduli.
///
/// Solves `x = residues[i] (mod moduli[i])` and returns `(x, M)` with
/// `0 <= x < M` and `M = lcm(moduli)`. Returns `None` when the system is
/// inconsistent or a modulus is zero. An empty system is `(0, 1)`.
pub fn chinese_remainder(residues: &[BigInt], moduli: &[BigInt]) -> Option<(BigInt, BigInt)> {
    if residues.len() != moduli.len() {
        return None;
    }
    let mut solution = BigInt::zero();
    let mut modulus = BigInt::one();
    for (residue, next_modulus) in residues.iter().zip(moduli) {
        if next_modulus.is_zero() {
            return None;
        }
        let next_modulus = next_modulus.abs();
        let residue = normalize_mod(residue, &next_modulus);
        let (gcd, inverse, _) = extended_gcd(&modulus, &next_modulus);
        let difference = &residue - &solution;
        if !(&difference % &gcd).is_zero() {
            return None;
        }
        let reduced = &next_modulus / &gcd;
        let shift = normalize_mod(&((&difference / &gcd) * &inverse), &reduced);
        solution += &modulus * &shift;
        modulus *= reduced;
        solution = normalize_mod(&solution, &modulus);
    }
    Some((solution, modulus))
}

/// Solution family of `a*x + b*y = c`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiophantineSolution {
    /// Every solution is `x = x0 + x_step*t`, `y = y0 + y_step*t` for `t` in
    /// the integers.
    Family {
        /// Particular `x`.
        x0: BigInt,
        /// Particular `y`.
        y0: BigInt,
        /// Step of `x` per unit of the free parameter.
        x_step: BigInt,
        /// Step of `y` per unit of the free parameter.
        y_step: BigInt,
    },
    /// `a = b = c = 0`: every integer pair is a solution.
    AnyPair,
}

/// Solve the linear Diophantine equation `a*x + b*y = c` exactly.
///
/// Returns `None` exactly when `gcd(a, b)` does not divide `c`.
pub fn solve_linear_diophantine(a: &BigInt, b: &BigInt, c: &BigInt) -> Option<DiophantineSolution> {
    if a.is_zero() && b.is_zero() {
        return c.is_zero().then_some(DiophantineSolution::AnyPair);
    }
    let (gcd, x, y) = extended_gcd(a, b);
    if !(c % &gcd).is_zero() {
        return None;
    }
    let scale = c / &gcd;
    Some(DiophantineSolution::Family {
        x0: x * &scale,
        y0: y * &scale,
        x_step: b / &gcd,
        y_step: -(a / &gcd),
    })
}

// ---------------------------------------------------------------------------
// Generating functions
// ---------------------------------------------------------------------------

/// First `count` coefficients `a_0 .. a_(count-1)` of `P(x)/Q(x)`.
///
/// `Q` must be non-empty with `Q(0) != 0`; otherwise the rational function has
/// no power-series expansion at zero and `None` is returned. `count` is capped
/// at [`MAX_GF_TERMS`]. Coefficients satisfy
/// `q_0*a_n = p_n - sum_{k=1..n} q_k*a_(n-k)`.
pub fn generating_function_coefficients(
    numerator: &[BigRational],
    denominator: &[BigRational],
    count: usize,
) -> Option<Vec<BigRational>> {
    if count > MAX_GF_TERMS {
        return None;
    }
    let constant = denominator.first()?;
    if constant.is_zero() {
        return None;
    }
    let mut coefficients: Vec<BigRational> = Vec::with_capacity(count);
    for index in 0..count {
        let mut value = numerator
            .get(index)
            .cloned()
            .unwrap_or_else(BigRational::zero);
        for offset in 1..denominator.len().min(index + 1) {
            value -= &denominator[offset] * &coefficients[index - offset];
        }
        coefficients.push(value / constant);
    }
    Some(coefficients)
}

/// Single coefficient `[x^index] P(x)/Q(x)`.
pub fn generating_function_coefficient(
    numerator: &[BigRational],
    denominator: &[BigRational],
    index: usize,
) -> Option<BigRational> {
    if index >= MAX_GF_TERMS {
        return None;
    }
    generating_function_coefficients(numerator, denominator, index + 1)?.pop()
}

/// Exact `n`-th root of a rational, when it exists.
pub fn rational_nth_root(value: &BigRational, n: u32) -> Option<BigRational> {
    if n == 0 {
        return None;
    }
    if n == 1 {
        return Some(value.clone());
    }
    if value.is_negative() && n % 2 == 0 {
        return None;
    }
    let numerator = integer_nth_root(value.numer(), n)?;
    let denominator = integer_nth_root(value.denom(), n)?;
    Some(BigRational::new(numerator, denominator))
}

/// Exact `n`-th root of a big integer, when it exists.
fn integer_nth_root(value: &BigInt, n: u32) -> Option<BigInt> {
    if value.is_negative() {
        if n % 2 == 0 {
            return None;
        }
        return integer_nth_root(&(-value), n).map(|root| -root);
    }
    if value.is_zero() {
        return Some(BigInt::zero());
    }
    // Bound the search by the bit length: a root has at most
    // ceil(bits / n) + 1 bits.
    let bits = usize::try_from(value.bits()).ok()?;
    if bits > 4096 {
        return None;
    }
    let mut low = BigInt::zero();
    let mut high = BigInt::one() << (bits / n as usize + 1);
    while low < high {
        let middle: BigInt = (&low + &high + BigInt::one()) >> 1;
        if middle.pow(n) <= *value {
            low = middle;
        } else {
            high = middle - BigInt::one();
        }
    }
    if low.pow(n) == *value {
        Some(low)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Sequence pattern detection
// ---------------------------------------------------------------------------

/// Structural pattern recognized in a rational sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SequencePattern {
    /// Every term equals `value`.
    Constant {
        /// Repeated value.
        value: BigRational,
    },
    /// `a_n = first + n*difference`.
    ArithmeticProgression {
        /// First term.
        first: BigRational,
        /// Common difference.
        difference: BigRational,
    },
    /// `a_n = first * ratio^n`.
    GeometricProgression {
        /// First term.
        first: BigRational,
        /// Common ratio.
        ratio: BigRational,
    },
    /// `a_n` is a polynomial of the given degree with the given leading
    /// coefficient.
    Polynomial {
        /// Polynomial degree.
        degree: usize,
        /// Leading coefficient.
        leading_coefficient: BigRational,
    },
    /// `a_n = a_(n-1) + a_(n-2)` for all available `n >= 2`.
    FibonacciLike {
        /// First seed.
        first: BigRational,
        /// Second seed.
        second: BigRational,
    },
    /// `a_i = (offset + i)!`.
    Factorial {
        /// Index of the first term in the factorial sequence.
        offset: usize,
    },
    /// `a_i` is the Catalan number `C_(offset + i)`.
    Catalan {
        /// Index of the first term in the Catalan sequence.
        offset: usize,
    },
    /// Every term is a perfect `exponent`-th power and the roots form an
    /// arithmetic progression.
    PerfectPowers {
        /// Common exponent.
        exponent: u32,
        /// Difference between consecutive roots.
        root_difference: BigRational,
    },
}

fn factorial_big(n: usize) -> BigInt {
    let mut result = BigInt::one();
    for factor in 2..=n {
        result *= factor;
    }
    result
}

/// Catalan number `C_n` by the exact recurrence `C_(k+1) = C_k*2(2k+1)/(k+2)`.
fn catalan_big(n: usize) -> BigInt {
    let mut value = BigInt::one();
    for k in 0..n {
        value = value * BigInt::from(2 * (2 * k + 1)) / BigInt::from(k + 2);
    }
    value
}

fn detect_fibonacci(terms: &[BigRational]) -> Option<SequencePattern> {
    if terms.len() < 3 {
        return None;
    }
    let recurrence_holds = terms
        .windows(3)
        .all(|window| window[2] == &window[0] + &window[1]);
    recurrence_holds.then(|| SequencePattern::FibonacciLike {
        first: terms[0].clone(),
        second: terms[1].clone(),
    })
}

fn detect_factorial(terms: &[BigRational]) -> Option<SequencePattern> {
    for offset in 0..=MAX_FACTORIAL_OFFSET {
        let mut expected = factorial_big(offset);
        let mut matches = true;
        for (index, term) in terms.iter().enumerate() {
            if index > 0 {
                expected *= offset + index;
            }
            if !term.is_integer() || term.to_integer() != expected {
                matches = false;
                break;
            }
        }
        if matches {
            return Some(SequencePattern::Factorial { offset });
        }
    }
    None
}

fn detect_catalan(terms: &[BigRational]) -> Option<SequencePattern> {
    for offset in 0..=MAX_FACTORIAL_OFFSET {
        let mut matches = true;
        for (index, term) in terms.iter().enumerate() {
            let expected = catalan_big(offset + index);
            if !term.is_integer() || term.to_integer() != expected {
                matches = false;
                break;
            }
        }
        if matches {
            return Some(SequencePattern::Catalan { offset });
        }
    }
    None
}

fn detect_perfect_powers(terms: &[BigRational]) -> Option<SequencePattern> {
    for exponent in 2..=MAX_POWER_EXPONENT {
        let roots: Option<Vec<BigRational>> = terms
            .iter()
            .map(|term| rational_nth_root(term, exponent))
            .collect();
        let Some(roots) = roots else {
            continue;
        };
        let Some(first) = roots.first() else {
            continue;
        };
        let Some(second) = roots.get(1) else {
            continue;
        };
        let difference = second - first;
        if difference.is_zero() {
            continue;
        }
        if roots
            .windows(2)
            .all(|window| &window[1] - &window[0] == difference)
        {
            return Some(SequencePattern::PerfectPowers {
                exponent,
                root_difference: difference,
            });
        }
    }
    None
}

fn detect_geometric(terms: &[BigRational]) -> Option<SequencePattern> {
    let first = terms.first()?.clone();
    if first.is_zero() {
        return None;
    }
    let ratio = terms.get(1)? / &first;
    if terms
        .windows(2)
        .all(|window| window[1] == window[0].clone() * &ratio)
    {
        return Some(SequencePattern::GeometricProgression { first, ratio });
    }
    None
}

fn detect_arithmetic(terms: &[BigRational]) -> Option<SequencePattern> {
    let first = terms.first()?.clone();
    let difference = terms.get(1)? - &first;
    if terms
        .windows(2)
        .all(|window| window[1] == window[0].clone() + &difference)
    {
        return Some(SequencePattern::ArithmeticProgression { first, difference });
    }
    None
}

fn detect_polynomial(terms: &[BigRational]) -> Option<(usize, BigRational)> {
    let mut differences = terms.to_vec();
    for degree in 0..=MAX_PATTERN_DEGREE {
        if differences.len() >= 2 && differences.windows(2).all(|window| window[0] == window[1]) {
            // Require one difference beyond the vanishing one, so an
            // arbitrary short list is never overfitted by a high-degree
            // polynomial.
            if terms.len() < degree + 2 {
                return None;
            }
            let leading = &differences[0] / BigRational::from_integer(factorial_big(degree));
            return Some((degree, leading));
        }
        if differences.len() < 2 {
            return None;
        }
        differences = differences
            .windows(2)
            .map(|window| &window[1] - &window[0])
            .collect();
    }
    None
}

/// Recognize the most specific exact pattern of a rational sequence.
///
/// Detection order is specificity-first: constant, Fibonacci recurrence,
/// factorial, Catalan, perfect powers, geometric, arithmetic, and finally a
/// finite-difference polynomial. Sequences shorter than three terms are only
/// reported when constant, because every two-term list is vacuously both an
/// arithmetic and a geometric progression.
pub fn detect_sequence_pattern(terms: &[BigRational]) -> Option<SequencePattern> {
    if terms.is_empty() || terms.len() > MAX_SEQUENCE_LEN {
        return None;
    }
    let first = &terms[0];
    if terms.iter().all(|term| term == first) {
        return Some(SequencePattern::Constant {
            value: first.clone(),
        });
    }
    if terms.len() < 3 {
        return None;
    }
    if let Some(pattern) = detect_fibonacci(terms) {
        return Some(pattern);
    }
    if let Some(pattern) = detect_factorial(terms) {
        return Some(pattern);
    }
    if let Some(pattern) = detect_catalan(terms) {
        return Some(pattern);
    }
    if let Some(pattern) = detect_perfect_powers(terms) {
        return Some(pattern);
    }
    if let Some(pattern) = detect_geometric(terms) {
        return Some(pattern);
    }
    if let Some(pattern) = detect_arithmetic(terms) {
        return Some(pattern);
    }
    detect_polynomial(terms).map(
        |(degree, leading_coefficient)| SequencePattern::Polynomial {
            degree,
            leading_coefficient,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(value: i64) -> BigRational {
        BigRational::from_integer(BigInt::from(value))
    }

    fn ints(values: &[i64]) -> Vec<BigRational> {
        values.iter().map(|value| q(*value)).collect()
    }

    fn big(value: i64) -> BigInt {
        BigInt::from(value)
    }

    #[test]
    fn miller_rabin_is_exact_on_edge_cases() {
        for prime in [2u64, 3, 97, 7919, (1 << 61) - 1, 1_000_000_007] {
            assert!(is_prime(prime), "{prime}");
        }
        for composite in [0u64, 1, 4, 25, 561, 1105, 1_000_000_006, u64::MAX] {
            assert!(!is_prime(composite), "{composite}");
        }
    }

    #[test]
    fn factorization_handles_small_primes_and_semiprimes() {
        assert_eq!(factorize(1), Some(Vec::new()));
        assert_eq!(factorize(0), None);
        assert_eq!(factorize(360), Some(vec![(2, 3), (3, 2), (5, 1)]));
        assert_eq!(factorize(97), Some(vec![(97, 1)]));
        assert_eq!(
            factorize(600_851_475_143),
            Some(vec![(71, 1), (839, 1), (1471, 1), (6857, 1)])
        );
        let semiprime = 1_000_000_007u64 * 1_000_000_009u64;
        assert_eq!(
            factorize(semiprime),
            Some(vec![(1_000_000_007, 1), (1_000_000_009, 1)])
        );
        let factors = factorize(u64::MAX).expect("u64::MAX factors within bounds");
        let product: u64 = factors
            .iter()
            .map(|(prime, exponent)| prime.pow(*exponent))
            .product();
        assert_eq!(product, u64::MAX);
    }

    #[test]
    fn totient_matches_direct_counting() {
        let mut expected = 0u64;
        for candidate in 1..=60u64 {
            if gcd_u64(candidate, 60) == 1 {
                expected += 1;
            }
        }
        assert_eq!(euler_totient(60), Some(expected));
        assert_eq!(euler_totient(1), Some(1));
        assert_eq!(euler_totient(9), Some(6));
        assert_eq!(euler_totient(97), Some(96));
        assert_eq!(euler_totient(0), Some(0));
    }

    #[test]
    fn extended_gcd_is_bezout_exact() {
        for (a, b) in [(240i64, 46i64), (46, 240), (-12, 18), (0, 7), (0, 0)] {
            let (g, x, y) = extended_gcd(&big(a), &big(b));
            assert_eq!(g, big(gcd_u64(a.unsigned_abs(), b.unsigned_abs()) as i64));
            assert_eq!(&big(a) * &x + &big(b) * &y, g);
        }
    }

    #[test]
    fn crt_handles_coprime_and_non_coprime_moduli() {
        let (solution, modulus) =
            chinese_remainder(&[big(2), big(3), big(2)], &[big(3), big(5), big(7)])
                .expect("coprime system is consistent");
        assert_eq!(modulus, big(105));
        assert_eq!(solution, big(23));

        let (solution, modulus) =
            chinese_remainder(&[big(1), big(3)], &[big(4), big(6)]).expect("consistent");
        assert_eq!(modulus, big(12));
        assert_eq!(solution, big(9));

        assert_eq!(
            chinese_remainder(&[big(1), big(2)], &[big(4), big(6)]),
            None,
            "x = 1 mod 4 and x = 2 mod 6 are incompatible"
        );
        assert_eq!(chinese_remainder(&[big(1)], &[big(0)]), None);
        assert_eq!(
            chinese_remainder(&[], &[]),
            Some((BigInt::zero(), BigInt::one()))
        );
    }

    #[test]
    fn diophantine_families_satisfy_the_equation() {
        let solution =
            solve_linear_diophantine(&big(12), &big(8), &big(4)).expect("gcd(12, 8) = 4 divides 4");
        let DiophantineSolution::Family {
            x0,
            y0,
            x_step,
            y_step,
        } = solution
        else {
            panic!("non-degenerate equation has a family");
        };
        assert_eq!(&big(12) * &x0 + &big(8) * &y0, big(4));
        assert_eq!(&big(12) * &x_step + &big(8) * &y_step, big(0));
        assert_eq!(solve_linear_diophantine(&big(12), &big(8), &big(5)), None);
        assert_eq!(
            solve_linear_diophantine(&big(0), &big(0), &big(0)),
            Some(DiophantineSolution::AnyPair)
        );
        assert_eq!(solve_linear_diophantine(&big(0), &big(0), &big(5)), None);
    }

    #[test]
    fn generating_function_coefficients_are_exact() {
        let ones = generating_function_coefficients(
            &[BigRational::one()],
            &[BigRational::one(), -BigRational::one()],
            6,
        )
        .expect("1/(1-x)");
        assert_eq!(ones, vec![BigRational::one(); 6]);

        let fibonacci = generating_function_coefficients(
            &[BigRational::one()],
            &[BigRational::one(), -BigRational::one(), -BigRational::one()],
            8,
        )
        .expect("1/(1-x-x^2)");
        assert_eq!(fibonacci, ints(&[1, 1, 2, 3, 5, 8, 13, 21]));

        let shifted = generating_function_coefficients(
            &[BigRational::zero(), BigRational::one()],
            &[BigRational::one(), -BigRational::one(), -BigRational::one()],
            8,
        )
        .expect("x/(1-x-x^2)");
        assert_eq!(shifted, ints(&[0, 1, 1, 2, 3, 5, 8, 13]));

        assert_eq!(
            generating_function_coefficient(
                &[BigRational::one()],
                &[BigRational::one(), -BigRational::one()],
                5
            ),
            Some(BigRational::one())
        );
        assert_eq!(
            generating_function_coefficients(
                &[BigRational::one()],
                &[BigRational::zero(), BigRational::one()],
                4
            ),
            None,
            "Q(0) = 0 has no Taylor expansion at zero"
        );
        assert_eq!(
            generating_function_coefficients(
                &[BigRational::one()],
                &[BigRational::one()],
                MAX_GF_TERMS + 1
            ),
            None
        );
    }

    #[test]
    fn sequence_patterns_are_specific_first() {
        assert_eq!(
            detect_sequence_pattern(&ints(&[7, 7, 7, 7])),
            Some(SequencePattern::Constant { value: q(7) })
        );
        assert_eq!(
            detect_sequence_pattern(&ints(&[3, 5, 7, 9])),
            Some(SequencePattern::ArithmeticProgression {
                first: q(3),
                difference: q(2)
            })
        );
        assert_eq!(
            detect_sequence_pattern(&ints(&[2, 6, 18, 54])),
            Some(SequencePattern::GeometricProgression {
                first: q(2),
                ratio: q(3)
            })
        );
        assert_eq!(
            detect_sequence_pattern(&ints(&[1, 1, 2, 3, 5, 8])),
            Some(SequencePattern::FibonacciLike {
                first: q(1),
                second: q(1)
            })
        );
        assert_eq!(
            detect_sequence_pattern(&ints(&[1, 2, 6, 24, 120])),
            Some(SequencePattern::Factorial { offset: 1 })
        );
        assert_eq!(
            detect_sequence_pattern(&ints(&[1, 1, 2, 5, 14])),
            Some(SequencePattern::Catalan { offset: 0 })
        );
        assert_eq!(
            detect_sequence_pattern(&ints(&[1, 4, 9, 16])),
            Some(SequencePattern::PerfectPowers {
                exponent: 2,
                root_difference: q(1)
            })
        );
        assert_eq!(
            detect_sequence_pattern(&ints(&[1, 8, 27, 64])),
            Some(SequencePattern::PerfectPowers {
                exponent: 3,
                root_difference: q(1)
            })
        );
        // Second differences are constant: a quadratic.
        assert_eq!(
            detect_sequence_pattern(&ints(&[1, 5, 12, 22, 35])),
            Some(SequencePattern::Polynomial {
                degree: 2,
                leading_coefficient: BigRational::new(big(3), big(2))
            })
        );
        assert_eq!(detect_sequence_pattern(&ints(&[1, 2])), None);
        assert_eq!(detect_sequence_pattern(&[]), None);
    }

    #[test]
    fn rational_roots_are_exact() {
        assert_eq!(
            rational_nth_root(&BigRational::new(big(8), big(27)), 3),
            Some(BigRational::new(big(2), big(3)))
        );
        assert_eq!(rational_nth_root(&q(16), 2), Some(q(4)));
        assert_eq!(rational_nth_root(&q(2), 2), None);
        assert_eq!(rational_nth_root(&q(-8), 3), Some(q(-2)));
        assert_eq!(rational_nth_root(&q(-4), 2), None);
    }
}
