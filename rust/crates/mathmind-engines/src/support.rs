//! Shared primitives: deterministic hashing, tokenization, exact scalar
//! parsing, recurrence-term scanning, and safe AST substitution.
//!
//! These helpers mirror `backend/mathmind/knowledge/similarity.py` and the
//! small utilities shared by the Python engine modules, but every numeric
//! operation here is exact over [`BigRational`].

use std::collections::{BTreeMap, BTreeSet};

use mathmind_core::MathMindError;
use mathmind_core::expr::{BinaryOp, EvalContext, Expr, UnaryOp};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, Zero};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Functions that are never recurrence kernels in an equation.
pub const ELEMENTARY_FUNCTION_NAMES: &[&str] = &[
    "sin",
    "cos",
    "tan",
    "cot",
    "sec",
    "csc",
    "asin",
    "acos",
    "atan",
    "sinh",
    "cosh",
    "tanh",
    "asinh",
    "acosh",
    "atanh",
    "exp",
    "log",
    "ln",
    "sqrt",
    "cbrt",
    "abs",
    "Abs",
    "factorial",
    "binomial",
    "comb",
    "perm",
    "floor",
    "ceiling",
    "ceil",
    "sign",
    "gcd",
    "lcm",
    "Mod",
    "mod",
    "Min",
    "Max",
    "min",
    "max",
    "fibonacci",
    "lucas",
    "harmonic",
    "gamma",
    "re",
    "im",
    "conjugate",
    "Rational",
    "Integer",
    "Float",
];

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// First `len` hex characters of the SHA-256 of `seed`.
pub fn short_hash(seed: &str, len: usize) -> String {
    let full = sha256_hex(seed.as_bytes());
    full.chars().take(len).collect()
}

/// Collapse whitespace runs to a single space and trim.
pub fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Deterministic SHA-256 fingerprint of a canonical form within a domain.
///
/// Mirrors `compute_structural_fingerprint`: the domain is trimmed and
/// lowercased and the canonical form has its whitespace normalized before
/// hashing `"<domain>::<canonical>"`.
pub fn structural_fingerprint(canonical_form: &str, domain: &str) -> String {
    let canonical = normalize_whitespace(canonical_form);
    let domain = domain.trim().to_lowercase();
    sha256_hex(format!("{domain}::{canonical}").as_bytes())
}

/// Canonical JSON object used as the metadata map of DTOs.
pub fn json_map<I, K>(entries: I) -> BTreeMap<String, Value>
where
    I: IntoIterator<Item = (K, Value)>,
    K: Into<String>,
{
    entries
        .into_iter()
        .map(|(key, value)| (key.into(), value))
        .collect()
}

/// Stable identifier for a candidate: `sha256("<fingerprint>::<title>")[:16]`.
pub fn candidate_id(fingerprint: &str, title: &str) -> String {
    short_hash(&format!("{fingerprint}::{title}"), 16)
}

/// Render a JSON scalar as a stable graph/set label.
pub fn json_label(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// AST tokenization and feature vectors
// ---------------------------------------------------------------------------

const OPERATOR_KEYS: &[&str] = &[
    "+",
    "-",
    "*",
    "/",
    "^",
    "**",
    "=",
    "sin",
    "cos",
    "tan",
    "exp",
    "log",
    "sqrt",
    "factorial",
    "binomial",
    "gcd",
    "mod",
    "forall",
];

/// Extract normalized mathematical/AST tokens from a statement.
///
/// The token language matches the Python regex
/// `[A-Za-z_][A-Za-z0-9_]*|\d+(?:\.\d+)?|\*\*|==|!=|<=|>=|[+\-*/^=<>()\[\],]`;
/// numbers are normalized to `NUM_INT`/`NUM_FLOAT` and `**` to `^`.
pub fn ast_tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_alphabetic() || ch == '_' {
            let start = index;
            index += 1;
            while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_') {
                index += 1;
            }
            tokens.push(chars[start..index].iter().collect());
        } else if ch.is_ascii_digit() {
            let start = index;
            while index < chars.len() && chars[index].is_ascii_digit() {
                index += 1;
            }
            let mut is_float = false;
            if index + 1 < chars.len() && chars[index] == '.' && chars[index + 1].is_ascii_digit() {
                is_float = true;
                index += 1;
                while index < chars.len() && chars[index].is_ascii_digit() {
                    index += 1;
                }
            }
            let _ = start;
            tokens.push(if is_float { "NUM_FLOAT" } else { "NUM_INT" }.to_owned());
        } else {
            let pair: String = chars[index..(index + 2).min(chars.len())].iter().collect();
            if matches!(pair.as_str(), "**" | "==" | "!=" | "<=" | ">=") {
                tokens.push(if pair == "**" { "^".to_owned() } else { pair });
                index += 2;
            } else if matches!(
                ch,
                '+' | '-' | '*' | '/' | '^' | '=' | '<' | '>' | '(' | ')' | '[' | ']' | ','
            ) {
                tokens.push(ch.to_string());
                index += 1;
            } else {
                index += 1;
            }
        }
    }
    tokens
}

/// Structural feature vector used for similarity retrieval.
pub fn feature_vector(text: &str, domain: &str) -> BTreeMap<String, f64> {
    let tokens = ast_tokens(text);
    let counts = token_counts(&tokens);
    let mut vector = BTreeMap::new();
    vector.insert("token_count".to_owned(), tokens.len() as f64);
    vector.insert("unique_token_count".to_owned(), counts.len() as f64);
    vector.insert("paren_depth".to_owned(), max_bracket_depth(text) as f64);
    let literals =
        counts.get("NUM_INT").copied().unwrap_or(0) + counts.get("NUM_FLOAT").copied().unwrap_or(0);
    vector.insert("num_literals".to_owned(), literals as f64);
    for op in OPERATOR_KEYS {
        if let Some(count) = counts.get(*op) {
            vector.insert(format!("op:{op}"), *count as f64);
        }
    }
    let identifier_count = tokens
        .iter()
        .filter(|token| {
            token.chars().next().is_some_and(char::is_alphabetic)
                && !OPERATOR_KEYS.contains(&token.as_str())
                && token.as_str() != "NUM_INT"
                && token.as_str() != "NUM_FLOAT"
        })
        .count();
    let unique_identifiers: BTreeSet<&String> = tokens
        .iter()
        .filter(|token| {
            token.chars().next().is_some_and(char::is_alphabetic)
                && !OPERATOR_KEYS.contains(&token.as_str())
                && token.as_str() != "NUM_INT"
                && token.as_str() != "NUM_FLOAT"
        })
        .collect();
    vector.insert("identifier_count".to_owned(), identifier_count as f64);
    vector.insert(
        "unique_identifier_count".to_owned(),
        unique_identifiers.len() as f64,
    );
    if !domain.is_empty() {
        vector.insert(format!("domain:{}", domain.trim().to_lowercase()), 1.0);
    }
    vector
}

fn token_counts(tokens: &[String]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for token in tokens {
        *counts.entry(token.clone()).or_insert(0) += 1;
    }
    counts
}

fn max_bracket_depth(text: &str) -> usize {
    let mut depth: usize = 0;
    let mut maximum = 0;
    for ch in text.chars() {
        match ch {
            '(' | '[' => {
                depth += 1;
                maximum = maximum.max(depth);
            }
            ')' | ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    maximum
}

// ---------------------------------------------------------------------------
// Exact scalar parsing
// ---------------------------------------------------------------------------

/// Parse a decimal/scientific literal such as `2.5`, `-1.25e-3` exactly.
pub fn parse_decimal_rational(text: &str) -> Option<BigRational> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (mantissa, exponent) = match text.find(['e', 'E']) {
        Some(position) => {
            let exponent: i64 = text[position + 1..].parse().ok()?;
            (&text[..position], exponent)
        }
        None => (text, 0),
    };
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1i64, mantissa.strip_prefix('+').unwrap_or(mantissa)),
    };
    let (integer_part, fraction_part) = match mantissa.find('.') {
        Some(position) => (&mantissa[..position], &mantissa[position + 1..]),
        None => (mantissa, ""),
    };
    if integer_part.is_empty() && fraction_part.is_empty() {
        return None;
    }
    if !integer_part.chars().all(|ch| ch.is_ascii_digit())
        || !fraction_part.chars().all(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    let digits = format!("{integer_part}{fraction_part}");
    let numerator: BigInt = digits.parse().ok()?;
    // Use i128: a pathological exponent such as i64::MIN must not overflow.
    let scale = fraction_part.len() as i128 - i128::from(exponent);
    let mut value = if scale >= 0 {
        let scale = u64::try_from(scale).ok()?;
        BigRational::new(numerator, pow10(scale)?)
    } else {
        let scale = u64::try_from(-scale).ok()?;
        BigRational::from_integer(numerator * pow10(scale)?)
    };
    if sign < 0 {
        value = -value;
    }
    Some(value)
}

fn pow10(exponent: u64) -> Option<BigInt> {
    if exponent > 4096 {
        return None;
    }
    let mut result = BigInt::one();
    let mut factor = BigInt::from(10);
    let mut remaining = exponent;
    while remaining > 0 {
        if remaining & 1 == 1 {
            result *= &factor;
        }
        remaining >>= 1;
        if remaining > 0 {
            factor = &factor * &factor;
        }
    }
    Some(result)
}

/// Parse a JSON number exactly (integers and decimal/scientific floats).
pub fn json_number_rational(number: &serde_json::Number) -> Option<BigRational> {
    parse_decimal_rational(&number.to_string())
}

/// Parse an exact rational from a text scalar, falling back to expression
/// evaluation for forms such as `1/3`.
pub fn scalar_rational(text: &str) -> Result<BigRational, MathMindError> {
    if let Some(value) = parse_decimal_rational(text) {
        return Ok(value);
    }
    let expr: Expr = text.parse()?;
    expr.evaluate()
}

/// Scale a rational vector by the LCM of denominators, divide by the content,
/// and normalize the sign of the first non-zero entry. Returns integer
/// coefficients (as rationals with denominator one).
pub fn clear_rational_denominators(vector: &[BigRational]) -> Vec<BigRational> {
    let mut lcm = BigInt::one();
    for value in vector {
        lcm = lcm_of(&lcm, value.denom());
    }
    let scaled: Vec<BigInt> = vector
        .iter()
        .map(|value| (value * BigRational::from_integer(lcm.clone())).to_integer())
        .collect();
    let mut content = BigInt::zero();
    for value in &scaled {
        content = gcd_of(&content, value);
    }
    if content.is_zero() {
        return vector.to_vec();
    }
    let mut normalized: Vec<BigRational> = scaled
        .iter()
        .map(|value| BigRational::from_integer(value / &content))
        .collect();
    if let Some(first) = normalized.iter().find(|value| !value.is_zero()) {
        if first.is_negative() {
            normalized = normalized.into_iter().map(|value| -value).collect();
        }
    }
    normalized
}

/// Non-negative greatest common divisor.
pub fn gcd_of(left: &BigInt, right: &BigInt) -> BigInt {
    let mut a = left.abs();
    let mut b = right.abs();
    while !b.is_zero() {
        let remainder = &a % &b;
        a = b;
        b = remainder;
    }
    a
}

/// Non-negative least common multiple.
pub fn lcm_of(left: &BigInt, right: &BigInt) -> BigInt {
    if left.is_zero() || right.is_zero() {
        return BigInt::zero();
    }
    (left * right) / gcd_of(left, right)
}

// ---------------------------------------------------------------------------
// Recurrence-call scanning
// ---------------------------------------------------------------------------

/// One indexed call `f(n + k)` found in an expression string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecCall {
    /// Function name, e.g. `a`.
    pub func: String,
    /// Index variable, e.g. `n`.
    pub index_var: String,
    /// Integer shift, e.g. `+1` -> `1`.
    pub offset: i64,
}

/// Scan `text` for calls shaped `f(idx)` / `f(idx + k)` / `f(idx - k)`.
///
/// Elementary named functions are ignored, mirroring `_recurrence_call_offsets`.
pub fn recurrence_calls(text: &str) -> Vec<RecCall> {
    let chars: Vec<char> = text.chars().collect();
    let mut calls = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if !(chars[index].is_alphabetic() || chars[index] == '_') {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_') {
            index += 1;
        }
        let func: String = chars[start..index].iter().collect();
        let mut cursor = index;
        while cursor < chars.len() && chars[cursor].is_whitespace() {
            cursor += 1;
        }
        if cursor >= chars.len() || chars[cursor] != '(' {
            continue;
        }
        cursor += 1;
        while cursor < chars.len() && chars[cursor].is_whitespace() {
            cursor += 1;
        }
        if cursor >= chars.len() || !(chars[cursor].is_alphabetic() || chars[cursor] == '_') {
            continue;
        }
        let index_start = cursor;
        while cursor < chars.len() && (chars[cursor].is_alphanumeric() || chars[cursor] == '_') {
            cursor += 1;
        }
        let index_var: String = chars[index_start..cursor].iter().collect();
        while cursor < chars.len() && chars[cursor].is_whitespace() {
            cursor += 1;
        }
        let mut offset: i64 = 0;
        if cursor < chars.len() && (chars[cursor] == '+' || chars[cursor] == '-') {
            let sign = if chars[cursor] == '-' { -1 } else { 1 };
            cursor += 1;
            while cursor < chars.len() && chars[cursor].is_whitespace() {
                cursor += 1;
            }
            let digits_start = cursor;
            while cursor < chars.len() && chars[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if digits_start == cursor {
                continue;
            }
            let digits: String = chars[digits_start..cursor].iter().collect();
            offset = sign * digits.parse::<i64>().unwrap_or(0);
            while cursor < chars.len() && chars[cursor].is_whitespace() {
                cursor += 1;
            }
        }
        if cursor < chars.len()
            && chars[cursor] == ')'
            && !ELEMENTARY_FUNCTION_NAMES.contains(&func.as_str())
        {
            calls.push(RecCall {
                func,
                index_var,
                offset,
            });
        }
    }
    calls
}

// ---------------------------------------------------------------------------
// AST utilities
// ---------------------------------------------------------------------------

/// All free symbol names occurring in `expr`, sorted.
pub fn expr_symbols(expr: &Expr) -> BTreeSet<String> {
    let mut symbols = BTreeSet::new();
    collect_symbols(expr, &mut symbols);
    symbols
}

fn collect_symbols(expr: &Expr, symbols: &mut BTreeSet<String>) {
    match expr {
        Expr::Symbol(name) => {
            symbols.insert(name.clone());
        }
        Expr::Number(_) => {}
        Expr::Unary { operand, .. } => collect_symbols(operand, symbols),
        Expr::Binary { lhs, rhs, .. } => {
            collect_symbols(lhs, symbols);
            collect_symbols(rhs, symbols);
        }
        Expr::Call { args, .. } => {
            for arg in args {
                collect_symbols(arg, symbols);
            }
        }
    }
}

/// Simultaneous structural substitution: every subterm equal to a key is
/// replaced by its value, and replaced subtrees are not revisited.
pub fn substitute_many(expr: &Expr, mapping: &[(Expr, Expr)]) -> Expr {
    for (needle, replacement) in mapping {
        if expr == needle {
            return replacement.clone();
        }
    }
    match expr {
        Expr::Number(_) | Expr::Symbol(_) => expr.clone(),
        Expr::Unary { op, operand } => Expr::Unary {
            op: *op,
            operand: Box::new(substitute_many(operand, mapping)),
        },
        Expr::Binary { op, lhs, rhs } => Expr::Binary {
            op: *op,
            lhs: Box::new(substitute_many(lhs, mapping)),
            rhs: Box::new(substitute_many(rhs, mapping)),
        },
        Expr::Call { name, args } => Expr::Call {
            name: name.clone(),
            args: args
                .iter()
                .map(|arg| substitute_many(arg, mapping))
                .collect(),
        },
    }
}

/// Substitute free symbols by expressions simultaneously.
pub fn substitute_symbols(expr: &Expr, mapping: &BTreeMap<String, Expr>) -> Expr {
    match expr {
        Expr::Symbol(name) => mapping.get(name).cloned().unwrap_or_else(|| expr.clone()),
        Expr::Number(_) => expr.clone(),
        Expr::Unary { op, operand } => Expr::unary(*op, substitute_symbols(operand, mapping)),
        Expr::Binary { op, lhs, rhs } => Expr::binary(
            *op,
            substitute_symbols(lhs, mapping),
            substitute_symbols(rhs, mapping),
        ),
        Expr::Call { name, args } => Expr::call(
            name.clone(),
            args.iter()
                .map(|arg| substitute_symbols(arg, mapping))
                .collect(),
        ),
    }
}

/// Evaluate `expr` at an exact rational point, returning `None` on domain
/// errors (division by zero, non-rational function values, ...).
pub fn eval_at(expr: &Expr, bindings: &BTreeMap<String, BigRational>) -> Option<BigRational> {
    let mut context = EvalContext::new();
    for (name, value) in bindings {
        context = context.bind(name.clone(), value.clone());
    }
    expr.evaluate_with(&context).ok()
}

/// Symbolic difference `left - right`.
pub fn subtract(left: &Expr, right: &Expr) -> Expr {
    Expr::binary(BinaryOp::Sub, left.clone(), right.clone())
}

/// Negate an expression, simplifying double negation.
pub fn negate(expr: Expr) -> Expr {
    match expr {
        Expr::Number(value) => Expr::Number(-value),
        Expr::Unary {
            op: UnaryOp::Neg,
            operand,
        } => *operand,
        other => Expr::unary(UnaryOp::Neg, other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_normalizes_whitespace_and_domain() {
        let a = structural_fingerprint("  x  +  1 ", " Algebra ");
        let b = structural_fingerprint("x + 1", "algebra");
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
        assert_ne!(a, structural_fingerprint("x + 1", "graph"));
        assert_ne!(a, structural_fingerprint("x + 2", "algebra"));
    }

    #[test]
    fn tokens_and_features_match_the_python_contract() {
        assert_eq!(
            ast_tokens("x**2 + 2.5*y"),
            vec!["x", "^", "NUM_INT", "+", "NUM_FLOAT", "*", "y"]
        );
        let features = feature_vector("x^2 + 1", "algebra");
        assert_eq!(features["token_count"], 5.0);
        assert_eq!(features["num_literals"], 2.0);
        assert_eq!(features["domain:algebra"], 1.0);
        assert_eq!(features["op:^"], 1.0);
    }

    #[test]
    fn decimal_parsing_is_exact() {
        assert_eq!(
            parse_decimal_rational("2.5").unwrap(),
            BigRational::new(BigInt::from(5), BigInt::from(2))
        );
        assert_eq!(
            parse_decimal_rational("-1.25e-3").unwrap(),
            BigRational::new(BigInt::from(-1), BigInt::from(800))
        );
        assert_eq!(
            parse_decimal_rational("1e3").unwrap(),
            BigRational::from_integer(BigInt::from(1000))
        );
        assert_eq!(parse_decimal_rational("abc"), None);
        // Extreme exponents must return None instead of overflowing.
        assert_eq!(parse_decimal_rational("1e-9223372036854775808"), None);
        assert_eq!(parse_decimal_rational("1e9223372036854775807"), None);
        assert_eq!(
            parse_decimal_rational("1.5e2").unwrap(),
            BigRational::from_integer(BigInt::from(150))
        );
    }

    #[test]
    fn denominator_clearing_normalizes_sign_and_content() {
        let vector = vec![
            BigRational::new(BigInt::from(-1), BigInt::from(2)),
            BigRational::new(BigInt::from(1), BigInt::from(3)),
        ];
        let cleared = clear_rational_denominators(&vector);
        assert_eq!(
            cleared,
            vec![
                BigRational::from_integer(BigInt::from(3)),
                BigRational::from_integer(BigInt::from(-2))
            ]
        );
    }

    #[test]
    fn recurrence_scanner_groups_indexed_calls() {
        let calls = recurrence_calls("a(n+2) = a(n+1) + a(n) + sin(n)");
        let offsets: Vec<i64> = calls
            .iter()
            .filter(|call| call.func == "a" && call.index_var == "n")
            .map(|call| call.offset)
            .collect();
        assert_eq!(offsets, vec![2, 1, 0]);
        assert!(!calls.iter().any(|call| call.func == "sin"));
        assert_eq!(recurrence_calls("f(x) = x^2")[0].offset, 0);
    }

    #[test]
    fn substitution_replaces_exact_subterms() {
        let expr: Expr = "a(n+1) + a(n)".parse().unwrap();
        let needle: Expr = "a(n+1)".parse().unwrap();
        let replacement: Expr = "s1".parse().unwrap();
        let replaced = substitute_many(&expr, &[(needle, replacement)]);
        assert_eq!(replaced.to_string(), "s1 + a(n)");
    }

    #[test]
    fn symbol_substitution_is_simultaneous() {
        let expr: Expr = "x + y".parse().unwrap();
        let mapping = BTreeMap::from([
            ("x".to_owned(), "y".parse().unwrap()),
            ("y".to_owned(), "x".parse().unwrap()),
        ]);
        assert_eq!(substitute_symbols(&expr, &mapping).to_string(), "y + x");
    }
}
