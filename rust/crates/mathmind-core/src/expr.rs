//! Safe mathematical expression parsing, exact evaluation, symbolic
//! transforms, structural fingerprints, and AST sandboxing.
//!
//! The pipeline is deliberately layered:
//!
//! 1. [`rewrite_postfix_factorial`] normalizes `n!` to `factorial(n)` without
//!    touching `!` inside string literals (f-string conversion specifiers) or
//!    `!=` operators.
//! 2. [`parse_expression`] tokenizes and parses with a recursive-descent
//!    grammar (standard precedence, right-associative `^`, implicit
//!    multiplication, calls, and postfix factorial).
//! 3. [`validate_level1`] / [`validate_level2`] enforce AST depth, node count,
//!    exponent magnitude, identifier, and function-whitelist policies.
//! 4. [`evaluate_with`] computes exact values over [`BigRational`];
//!    [`simplify`], [`differentiate`], and [`expand`] transform the AST.
//! 5. [`structural_fingerprint`] hashes a canonical structural serialization
//!    with SHA-256 for deduplication and retrieval.
//!
//! Nothing here evaluates arbitrary code: the AST is a closed algebraic
//! language with a fixed function set.

use std::collections::BTreeMap;
use std::fmt;
use std::fmt::Write as _;
use std::str::FromStr;

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};
use sha2::{Digest, Sha256};

use crate::errors::MathMindError;

/// Maximum accepted expression length in Unicode scalar values.
pub const MAX_INPUT_LENGTH: usize = 4096;
/// Maximum AST depth enforced by the Level-1 sandbox (root is depth 0).
pub const MAX_AST_DEPTH: usize = 32;
/// Maximum AST node count enforced by the Level-1 sandbox.
pub const MAX_AST_NODES: usize = 256;
/// Maximum |exponent| enforced by the Level-1 sandbox.
pub const MAX_EXPONENT_MAGNITUDE: u32 = 1000;
/// Maximum recursion depth accepted by the parser itself.
pub const MAX_PARSE_DEPTH: usize = 256;
/// Maximum decimal scale materialized for a numeric literal.
pub const MAX_LITERAL_SCALE: u32 = 8192;
/// Maximum factorial argument materialized by the evaluator.
pub const MAX_FACTORIAL_ARG: u64 = 10_000;
/// Maximum argument materialized by exact binomial/gcd-style functions.
pub const MAX_COMBINATORIAL_ARG: u64 = 10_000;
/// Maximum exponent unfolded by [`expand`].
pub const MAX_EXPAND_EXPONENT: u32 = 12;
/// Maximum bit length of an exact power result (numerator or denominator).
///
/// Exact powers are materialized as big integers, so the result size is
/// estimated before evaluation and rejected above this cap. `((2^1000)^1000)^1000`
/// would otherwise allocate hundreds of gigabytes.
pub const MAX_POWER_RESULT_BITS: u64 = 1_000_000;
/// Default node budget for [`differentiate_with_budget`].
///
/// Generous enough for repeated differentiation of ordinary expressions,
/// small enough that the exponential blow-up of nested quotient rules fails
/// after a few levels instead of exhausting memory.
pub const MAX_DIFFERENTIATE_NODES: usize = 65536;

const PREC_ADD: u8 = 1;
const PREC_MUL: u8 = 2;
const PREC_UNARY: u8 = 3;
const PREC_POW: u8 = 4;
const PREC_ATOM: u8 = 5;

/// Unary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// Arithmetic negation.
    Neg,
    /// Explicit unary plus (identity).
    Pos,
}

impl UnaryOp {
    /// Source symbol.
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Neg => "-",
            Self::Pos => "+",
        }
    }
}

/// Binary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// Addition.
    Add,
    /// Subtraction.
    Sub,
    /// Multiplication.
    Mul,
    /// Division.
    Div,
    /// Exponentiation.
    Pow,
}

impl BinaryOp {
    /// Source symbol.
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Pow => "^",
        }
    }

    /// Binding precedence (larger binds tighter).
    pub const fn precedence(self) -> u8 {
        match self {
            Self::Add | Self::Sub => PREC_ADD,
            Self::Mul | Self::Div => PREC_MUL,
            Self::Pow => PREC_POW,
        }
    }
}

/// Abstract syntax tree of a mathematical expression.
///
/// Numeric leaves are exact rationals, so the AST never loses precision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    /// Exact rational literal.
    Number(BigRational),
    /// Free symbol such as `x` or `alpha`.
    Symbol(String),
    /// Unary application.
    Unary {
        /// Operator.
        op: UnaryOp,
        /// Operand.
        operand: Box<Self>,
    },
    /// Binary application.
    Binary {
        /// Operator.
        op: BinaryOp,
        /// Left operand.
        lhs: Box<Self>,
        /// Right operand.
        rhs: Box<Self>,
    },
    /// Function call such as `sin(x)` or `max(1, 2)`.
    Call {
        /// Function name.
        name: String,
        /// Arguments.
        args: Vec<Self>,
    },
}

impl Expr {
    /// Wrap an exact rational.
    pub fn number(value: BigRational) -> Self {
        Self::Number(value)
    }

    /// Integer literal.
    pub fn int(value: i64) -> Self {
        Self::Number(BigRational::from_integer(BigInt::from(value)))
    }

    /// Rational literal.
    ///
    /// # Panics
    ///
    /// Panics if `denom` is zero.
    pub fn rational(numer: i64, denom: i64) -> Self {
        Self::Number(BigRational::new(BigInt::from(numer), BigInt::from(denom)))
    }

    /// Free symbol.
    pub fn symbol(name: impl Into<String>) -> Self {
        Self::Symbol(name.into())
    }

    /// Unary node.
    pub fn unary(op: UnaryOp, operand: Self) -> Self {
        Self::Unary {
            op,
            operand: Box::new(operand),
        }
    }

    /// Binary node.
    pub fn binary(op: BinaryOp, lhs: Self, rhs: Self) -> Self {
        Self::Binary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }
    }

    /// Function-call node.
    pub fn call(name: impl Into<String>, args: Vec<Self>) -> Self {
        Self::Call {
            name: name.into(),
            args,
        }
    }

    /// Exponentiation node.
    pub fn pow(base: Self, exponent: Self) -> Self {
        Self::binary(BinaryOp::Pow, base, exponent)
    }

    /// Total number of AST nodes.
    pub fn node_count(&self) -> usize {
        1 + match self {
            Self::Number(_) | Self::Symbol(_) => 0,
            Self::Unary { operand, .. } => operand.node_count(),
            Self::Binary { lhs, rhs, .. } => lhs.node_count() + rhs.node_count(),
            Self::Call { args, .. } => args.iter().map(|arg| arg.node_count()).sum(),
        }
    }

    /// Height of the AST (a leaf has depth 1).
    pub fn depth(&self) -> usize {
        match self {
            Self::Number(_) | Self::Symbol(_) => 1,
            Self::Unary { operand, .. } => 1 + operand.depth(),
            Self::Binary { lhs, rhs, .. } => 1 + lhs.depth().max(rhs.depth()),
            Self::Call { args, .. } => 1 + args.iter().map(|arg| arg.depth()).max().unwrap_or(0),
        }
    }

    fn fmt_prec(&self, f: &mut fmt::Formatter<'_>, parent: u8) -> fmt::Result {
        match self {
            Self::Number(value) => fmt_number(value, f, parent),
            Self::Symbol(name) => f.write_str(name),
            Self::Unary { op, operand } => {
                let own = PREC_UNARY;
                let needs_parens = own < parent;
                if needs_parens {
                    f.write_str("(")?;
                }
                f.write_str(op.symbol())?;
                operand.fmt_prec(f, PREC_UNARY + 1)?;
                if needs_parens {
                    f.write_str(")")?;
                }
                Ok(())
            }
            Self::Binary { op, lhs, rhs } => {
                let own = op.precedence();
                let needs_parens = own < parent;
                if needs_parens {
                    f.write_str("(")?;
                }
                match op {
                    BinaryOp::Pow => {
                        lhs.fmt_prec(f, PREC_ATOM)?;
                        f.write_str("^")?;
                        rhs.fmt_prec(f, PREC_POW)?;
                    }
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => {
                        lhs.fmt_prec(f, own)?;
                        write!(f, " {} ", op.symbol())?;
                        rhs.fmt_prec(f, own + 1)?;
                    }
                }
                if needs_parens {
                    f.write_str(")")?;
                }
                Ok(())
            }
            Self::Call { name, args } => {
                f.write_str(name)?;
                f.write_str("(")?;
                for (index, arg) in args.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    arg.fmt_prec(f, 0)?;
                }
                f.write_str(")")
            }
        }
    }
}

fn fmt_number(value: &BigRational, f: &mut fmt::Formatter<'_>, parent: u8) -> fmt::Result {
    if value.is_integer() {
        let integer = value.to_integer();
        if integer.is_negative() && PREC_UNARY < parent {
            return write!(f, "({integer})");
        }
        return write!(f, "{integer}");
    }
    let own = PREC_MUL;
    if own < parent {
        write!(f, "({}/{})", value.numer(), value.denom())
    } else {
        write!(f, "{}/{}", value.numer(), value.denom())
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_prec(f, 0)
    }
}

impl FromStr for Expr {
    type Err = MathMindError;

    fn from_str(source: &str) -> Result<Self, Self::Err> {
        parse_expression(source)
    }
}

// ---------------------------------------------------------------------------
// Tokenizer and recursive-descent parser
// ---------------------------------------------------------------------------

/// Characters that are explicitly rejected as unsupported mathematical
/// notation (mirrors the Python sandbox's `_UNSUPPORTED_CHARS_RE`).
const UNSUPPORTED_SYMBOLS: &[char] = &[
    '∫', '∑', '∏', '∀', '∃', '∈', '∉', '⊂', '⊆', '∪', '∩', '⇒', '⇔', '¬', '∧', '∨', 'λ', '∇', '∂',
    '∞', '±', '×', '÷', '√', '°', '$', '@', '#', ';', '\\', '`', '~',
];

#[derive(Debug, Clone, PartialEq)]
enum TokenKind {
    Number(BigRational),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Bang,
    LParen,
    RParen,
    Comma,
    End,
}

impl TokenKind {
    fn describe(&self) -> String {
        match self {
            Self::Number(value) => format!("number {value}"),
            Self::Ident(name) => format!("identifier '{name}'"),
            Self::Plus => "'+'".to_owned(),
            Self::Minus => "'-'".to_owned(),
            Self::Star => "'*'".to_owned(),
            Self::Slash => "'/'".to_owned(),
            Self::Caret => "'^'".to_owned(),
            Self::Bang => "'!'".to_owned(),
            Self::LParen => "'('".to_owned(),
            Self::RParen => "')'".to_owned(),
            Self::Comma => "','".to_owned(),
            Self::End => "end of input".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Token {
    kind: TokenKind,
    position: usize,
}

fn is_identifier_start(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

fn is_identifier_continue(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

fn check_notation(input: &str) -> Result<(), MathMindError> {
    if input.trim().is_empty() {
        return Err(MathMindError::unsupported_notation(
            "Expression cannot be empty",
        ));
    }
    let chars: Vec<char> = input.chars().collect();
    if chars.len() > MAX_INPUT_LENGTH {
        return Err(MathMindError::sandbox_violation(format!(
            "Expression length ({}) exceeds maximum ({MAX_INPUT_LENGTH})",
            chars.len()
        )));
    }
    for (position, &ch) in chars.iter().enumerate() {
        if u32::from(ch) < 32 && ch != '\t' {
            return Err(MathMindError::unsupported_notation(
                "Control characters are not allowed in expressions",
            ));
        }
        if UNSUPPORTED_SYMBOLS.contains(&ch) {
            return Err(MathMindError::unsupported_notation_at(
                format!("Unsupported mathematical symbol '{ch}'"),
                Some(ch.to_string()),
                Some(position),
            ));
        }
    }
    for (needle, message) in [
        (":=", "Assignment operator ':=' is not supported"),
        ("&&", "Unsupported logical operator '&&'"),
        ("||", "Unsupported logical operator '||'"),
    ] {
        if let Some(byte_position) = input.find(needle) {
            return Err(MathMindError::unsupported_notation_at(
                message,
                Some(needle.to_owned()),
                Some(input[..byte_position].chars().count()),
            ));
        }
    }
    Ok(())
}

fn tokenize(input: &str) -> Result<Vec<Token>, MathMindError> {
    check_notation(input)?;
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_whitespace() {
            index += 1;
            continue;
        }
        let position = index;
        let kind = match ch {
            '0'..='9' | '.' => TokenKind::Number(scan_number(&chars, &mut index)?),
            ch if is_identifier_start(ch) => TokenKind::Ident(scan_identifier(&chars, &mut index)),
            '+' => {
                index += 1;
                TokenKind::Plus
            }
            '-' => {
                index += 1;
                TokenKind::Minus
            }
            '*' => {
                index += 1;
                if chars.get(index).copied() == Some('*') {
                    index += 1;
                    TokenKind::Caret
                } else {
                    TokenKind::Star
                }
            }
            '/' => {
                index += 1;
                TokenKind::Slash
            }
            '^' => {
                index += 1;
                TokenKind::Caret
            }
            '!' => {
                index += 1;
                TokenKind::Bang
            }
            '(' => {
                index += 1;
                TokenKind::LParen
            }
            ')' => {
                index += 1;
                TokenKind::RParen
            }
            ',' => {
                index += 1;
                TokenKind::Comma
            }
            _ => {
                return Err(MathMindError::unsupported_notation_at(
                    format!("Unexpected character '{ch}'"),
                    Some(ch.to_string()),
                    Some(position),
                ));
            }
        };
        tokens.push(Token { kind, position });
    }
    // `2 3` or `1.2.3`: two numeric literals in a row are not implicit
    // multiplication, they are malformed "mixed number" input that would
    // otherwise be silently reinterpreted (e.g. `1 1/2` as `1 * 1/2`).
    for pair in tokens.windows(2) {
        if matches!(&pair[0].kind, TokenKind::Number(_))
            && matches!(&pair[1].kind, TokenKind::Number(_))
        {
            return Err(MathMindError::unsupported_notation_at(
                "Adjacent numeric literals are ambiguous; insert an explicit operator",
                Some("number".to_owned()),
                Some(pair[1].position),
            ));
        }
    }
    tokens.push(Token {
        kind: TokenKind::End,
        position: chars.len(),
    });
    Ok(tokens)
}

fn scan_identifier(chars: &[char], index: &mut usize) -> String {
    let start = *index;
    while let Some(&ch) = chars.get(*index) {
        if is_identifier_continue(ch) {
            *index += 1;
        } else {
            break;
        }
    }
    chars[start..*index].iter().collect()
}

fn scan_number(chars: &[char], index: &mut usize) -> Result<BigRational, MathMindError> {
    let start = *index;
    let mut digits = String::new();
    while let Some(&ch) = chars.get(*index) {
        if ch.is_ascii_digit() {
            digits.push(ch);
            *index += 1;
        } else {
            break;
        }
    }
    let mut fraction_digits = 0i64;
    if chars.get(*index).copied() == Some('.') {
        *index += 1;
        while let Some(&ch) = chars.get(*index) {
            if ch.is_ascii_digit() {
                digits.push(ch);
                *index += 1;
                fraction_digits += 1;
            } else {
                break;
            }
        }
    }
    if digits.is_empty() {
        return Err(MathMindError::unsupported_notation_at(
            "Malformed number literal",
            Some(".".to_owned()),
            Some(start),
        ));
    }
    let mut exponent = 0i64;
    if matches!(chars.get(*index).copied(), Some('e' | 'E')) {
        let mut lookahead = *index + 1;
        let sign = match chars.get(lookahead).copied() {
            Some('-') => {
                lookahead += 1;
                -1i64
            }
            Some('+') => {
                lookahead += 1;
                1i64
            }
            _ => 1i64,
        };
        let mut exponent_digits = String::new();
        while let Some(&ch) = chars.get(lookahead) {
            if ch.is_ascii_digit() {
                exponent_digits.push(ch);
                lookahead += 1;
            } else {
                break;
            }
        }
        if !exponent_digits.is_empty() {
            let magnitude: i64 = exponent_digits
                .parse()
                .map_err(|_| MathMindError::sandbox_violation("Numeric exponent is too large"))?;
            exponent = sign * magnitude;
            *index = lookahead;
        }
    }
    let scale = fraction_digits.checked_sub(exponent).ok_or_else(|| {
        MathMindError::sandbox_violation("Number literal scale overflows the supported range")
    })?;
    if scale.unsigned_abs() > u64::from(MAX_LITERAL_SCALE) {
        return Err(MathMindError::sandbox_violation(format!(
            "Number literal scale {scale} exceeds the maximum ({MAX_LITERAL_SCALE})"
        )));
    }
    let mantissa: BigInt = digits
        .parse()
        .expect("scanned decimal digits form a valid integer");
    let magnitude = u32::try_from(scale.unsigned_abs()).expect("scale is bounded");
    let power = pow10(magnitude);
    let value = if scale >= 0 {
        BigRational::new(mantissa, power)
    } else {
        BigRational::from_integer(mantissa * power)
    };
    Ok(value)
}

fn pow10(exponent: u32) -> BigInt {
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
    result
}

struct Parser {
    tokens: Vec<Token>,
    index: usize,
    depth: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            index: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> &TokenKind {
        &self.tokens[self.index].kind
    }

    fn position(&self) -> usize {
        self.tokens[self.index].position
    }

    fn advance(&mut self) -> TokenKind {
        let kind = self.tokens[self.index].kind.clone();
        self.index += 1;
        kind
    }

    fn unexpected(&self, expected: &str) -> MathMindError {
        let token = &self.tokens[self.index];
        let found = token.kind.describe();
        MathMindError::unsupported_notation_at(
            format!("Expected {expected}, found {found}"),
            Some(found),
            Some(token.position),
        )
    }

    fn expect(&mut self, expected: &TokenKind, description: &str) -> Result<(), MathMindError> {
        if self.peek() == expected {
            self.index += 1;
            Ok(())
        } else {
            Err(self.unexpected(description))
        }
    }

    fn enter(&mut self) -> Result<(), MathMindError> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            return Err(MathMindError::sandbox_violation(format!(
                "Expression nesting exceeds the parser limit ({MAX_PARSE_DEPTH})"
            )));
        }
        Ok(())
    }

    fn parse_additive(&mut self) -> Result<Expr, MathMindError> {
        let mut expr = self.parse_multiplicative()?;
        loop {
            let op = match self.peek() {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.advance();
            let rhs = self.parse_multiplicative()?;
            expr = Expr::binary(op, expr, rhs);
        }
        Ok(expr)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, MathMindError> {
        let mut expr = self.parse_unary()?;
        loop {
            let (op, explicit) = match self.peek() {
                TokenKind::Star => (BinaryOp::Mul, true),
                TokenKind::Slash => (BinaryOp::Div, true),
                kind if starts_primary(kind) => (BinaryOp::Mul, false),
                _ => break,
            };
            if explicit {
                self.advance();
            }
            let rhs = self.parse_unary()?;
            expr = Expr::binary(op, expr, rhs);
        }
        Ok(expr)
    }

    fn parse_unary(&mut self) -> Result<Expr, MathMindError> {
        self.enter()?;
        let result = self.parse_unary_inner();
        self.depth -= 1;
        result
    }

    fn parse_unary_inner(&mut self) -> Result<Expr, MathMindError> {
        match self.peek() {
            TokenKind::Plus => {
                self.advance();
                Ok(Expr::unary(UnaryOp::Pos, self.parse_unary()?))
            }
            TokenKind::Minus => {
                self.advance();
                Ok(Expr::unary(UnaryOp::Neg, self.parse_unary()?))
            }
            _ => self.parse_power(),
        }
    }

    fn parse_power(&mut self) -> Result<Expr, MathMindError> {
        let base = self.parse_postfix()?;
        if matches!(self.peek(), TokenKind::Caret) {
            self.advance();
            let exponent = self.parse_unary()?;
            Ok(Expr::pow(base, exponent))
        } else {
            Ok(base)
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, MathMindError> {
        let mut expr = self.parse_primary()?;
        while matches!(self.peek(), TokenKind::Bang) {
            self.advance();
            expr = Expr::call("factorial", vec![expr]);
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, MathMindError> {
        let position = self.position();
        let kind = self.advance();
        match kind {
            TokenKind::Number(value) => Ok(Expr::Number(value)),
            TokenKind::Ident(name) => {
                if matches!(self.peek(), TokenKind::LParen) {
                    self.advance();
                    let args = self.parse_arguments()?;
                    Ok(Expr::call(name, args))
                } else {
                    Ok(Expr::symbol(name))
                }
            }
            TokenKind::LParen => {
                let inner = self.parse_additive()?;
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(inner)
            }
            other => {
                let found = other.describe();
                Err(MathMindError::unsupported_notation_at(
                    format!("Expected a number, identifier, or '(', found {found}"),
                    Some(found),
                    Some(position),
                ))
            }
        }
    }

    fn parse_arguments(&mut self) -> Result<Vec<Expr>, MathMindError> {
        let mut args = Vec::new();
        if matches!(self.peek(), TokenKind::RParen) {
            self.advance();
            return Ok(args);
        }
        loop {
            args.push(self.parse_additive()?);
            match self.peek() {
                TokenKind::Comma => {
                    self.advance();
                }
                TokenKind::RParen => {
                    self.advance();
                    return Ok(args);
                }
                _ => return Err(self.unexpected("',' or ')'")),
            }
        }
    }
}

fn starts_primary(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Number(_) | TokenKind::Ident(_) | TokenKind::LParen
    )
}

/// Parse a single mathematical expression into an [`Expr`] AST.
///
/// The grammar supports `+ - * / ^ ** !`, parentheses, function calls with
/// comma-separated arguments, implicit multiplication (`2x`, `2(x + 1)`,
/// `(x + 1)(x - 1)`), decimal/scientific literals, and Unicode identifiers.
pub fn parse_expression(input: &str) -> Result<Expr, MathMindError> {
    let tokens = tokenize(input)?;
    let mut parser = Parser::new(tokens);
    let expr = parser.parse_additive()?;
    if !matches!(parser.peek(), TokenKind::End) {
        return Err(parser.unexpected("end of input"));
    }
    Ok(expr)
}

/// Parse an expression and enforce the Level-1 sandbox limits.
///
/// [`parse_expression`] only bounds the parser's own nesting depth; this entry
/// point additionally applies [`SandboxLimits::LEVEL1`] (AST depth, node
/// count, exponent magnitude, identifier policy). Use it wherever free-text
/// expressions enter an engine.
pub fn parse_bounded(input: &str) -> Result<Expr, MathMindError> {
    let expr = parse_expression(input)?;
    validate_level1(&expr)?;
    Ok(expr)
}

/// Split `text` into `(lhs, rhs)` on a single top-level `=`.
///
/// Returns `(text, None)` when there is no top-level equals sign. Rejects
/// `==`, nested `=`, multiple top-level `=`, unbalanced brackets, and empty
/// sides.
pub fn split_equation(text: &str) -> Result<(String, Option<String>), MathMindError> {
    check_notation(text)?;
    if let Some(byte_position) = text.find("==") {
        return Err(MathMindError::unsupported_notation_at(
            "Ambiguous '==' operator; use single '=' for mathematical equations",
            Some("==".to_owned()),
            Some(text[..byte_position].chars().count()),
        ));
    }
    let chars: Vec<char> = text.chars().collect();
    let mut depth = 0i64;
    let mut equals_positions = Vec::new();
    for (position, &ch) in chars.iter().enumerate() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => {
                depth -= 1;
                if depth < 0 {
                    return Err(MathMindError::unsupported_notation_at(
                        "Unbalanced closing bracket",
                        Some(ch.to_string()),
                        Some(position),
                    ));
                }
            }
            '=' => {
                let previous = position.checked_sub(1).map(|i| chars[i]).unwrap_or(' ');
                let next = chars.get(position + 1).copied().unwrap_or(' ');
                // Skip the '=' of comparison/arrow operators such as `<=`,
                // `>=`, `!=`, `==` and `=>`; only a bare '=' separates an
                // equation.
                if matches!(previous, '<' | '>' | '!') || matches!(next, '=' | '>') {
                    continue;
                }
                if depth != 0 {
                    return Err(MathMindError::unsupported_notation_at(
                        "Equation '=' cannot appear inside parentheses or brackets",
                        Some("=".to_owned()),
                        Some(position),
                    ));
                }
                equals_positions.push(position);
            }
            _ => {}
        }
    }
    if depth != 0 {
        return Err(MathMindError::unsupported_notation(
            "Unclosed opening bracket or parenthesis",
        ));
    }
    if equals_positions.len() > 1 {
        return Err(MathMindError::unsupported_notation_at(
            "Multiple '=' signs in equation are not supported",
            Some("=".to_owned()),
            Some(equals_positions[1]),
        ));
    }
    let Some(position) = equals_positions.first().copied() else {
        return Ok((text.trim().to_owned(), None));
    };
    let lhs: String = chars[..position].iter().collect();
    let rhs: String = chars[position + 1..].iter().collect();
    let lhs = lhs.trim().to_owned();
    let rhs = rhs.trim().to_owned();
    if lhs.is_empty() || rhs.is_empty() {
        return Err(MathMindError::unsupported_notation_at(
            "Both sides of '=' equation must be non-empty",
            Some("=".to_owned()),
            Some(position),
        ));
    }
    Ok((lhs, Some(rhs)))
}

// ---------------------------------------------------------------------------
// Exact rational evaluation
// ---------------------------------------------------------------------------

/// Environment of exact rational bindings for free symbols.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EvalContext {
    bindings: BTreeMap<String, BigRational>,
}

impl EvalContext {
    /// Empty context.
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind a symbol, returning the updated context.
    #[must_use]
    pub fn bind(mut self, name: impl Into<String>, value: BigRational) -> Self {
        self.bindings.insert(name.into(), value);
        self
    }

    /// Insert a binding, returning any previous value.
    pub fn insert(&mut self, name: impl Into<String>, value: BigRational) -> Option<BigRational> {
        self.bindings.insert(name.into(), value)
    }

    /// Look up a binding.
    pub fn get(&self, name: &str) -> Option<&BigRational> {
        self.bindings.get(name)
    }
}

impl Expr {
    /// Evaluate exactly over the rationals, rejecting unbound symbols.
    pub fn evaluate(&self) -> Result<BigRational, MathMindError> {
        evaluate_with(self, &EvalContext::default())
    }

    /// Evaluate exactly using symbol bindings.
    pub fn evaluate_with(&self, context: &EvalContext) -> Result<BigRational, MathMindError> {
        evaluate_with(self, context)
    }
}

/// Evaluate exactly over the rationals, rejecting unbound symbols.
pub fn evaluate(expr: &Expr) -> Result<BigRational, MathMindError> {
    evaluate_with(expr, &EvalContext::default())
}

/// Evaluate exactly with symbol bindings.
///
/// Arithmetic is exact (`BigRational`). Factorial, binomial, gcd, lcm, mod,
/// abs, min/max, floor, ceiling, and sign are supported exactly; transcendental
/// functions are rejected because their values are not rational in general.
pub fn evaluate_with(expr: &Expr, context: &EvalContext) -> Result<BigRational, MathMindError> {
    match expr {
        Expr::Number(value) => Ok(value.clone()),
        Expr::Symbol(name) => context.get(name).cloned().ok_or_else(|| {
            MathMindError::evaluation(format!("unbound symbol '{name}'"))
                .with_detail("symbol", name.clone())
        }),
        Expr::Unary { op, operand } => {
            let value = evaluate_with(operand, context)?;
            Ok(match op {
                UnaryOp::Neg => -value,
                UnaryOp::Pos => value,
            })
        }
        Expr::Binary { op, lhs, rhs } => {
            let left = evaluate_with(lhs, context)?;
            let right = evaluate_with(rhs, context)?;
            match op {
                BinaryOp::Add => Ok(left + right),
                BinaryOp::Sub => Ok(left - right),
                BinaryOp::Mul => Ok(left * right),
                BinaryOp::Div => {
                    if right.is_zero() {
                        Err(division_by_zero())
                    } else {
                        Ok(left / right)
                    }
                }
                BinaryOp::Pow => evaluate_power(&left, &right),
            }
        }
        Expr::Call { name, args } => evaluate_call(name, args, context),
    }
}

fn division_by_zero() -> MathMindError {
    MathMindError::evaluation("division by zero").with_detail("reason", "division_by_zero")
}

fn evaluate_power(
    base: &BigRational,
    exponent: &BigRational,
) -> Result<BigRational, MathMindError> {
    if !exponent.is_integer() {
        return Err(MathMindError::evaluation(format!(
            "exponent {exponent} is not an integer; exact rational powers require an integer exponent"
        )));
    }
    let integer = exponent.to_integer();
    let Some(exponent_value) = integer.to_i64() else {
        return Err(MathMindError::sandbox_violation(
            "exponent magnitude exceeds the supported range",
        ));
    };
    let magnitude = exponent_value.unsigned_abs();
    if magnitude > u64::from(MAX_EXPONENT_MAGNITUDE) {
        return Err(MathMindError::sandbox_violation(format!(
            "Exponent magnitude {magnitude} exceeds limit ({MAX_EXPONENT_MAGNITUDE})"
        )));
    }
    if exponent_value < 0 && base.is_zero() {
        return Err(division_by_zero());
    }
    ensure_power_within_bits(base, exponent_value)?;
    Ok(pow_rational(base, exponent_value))
}

fn pow_rational(base: &BigRational, exponent: i64) -> BigRational {
    let mut result = BigRational::one();
    let mut factor = base.clone();
    let mut remaining = exponent.unsigned_abs();
    while remaining > 0 {
        if remaining & 1 == 1 {
            result *= &factor;
        }
        remaining >>= 1;
        if remaining > 0 {
            factor = &factor * &factor;
        }
    }
    if exponent < 0 { result.recip() } else { result }
}

/// Estimate the bit length of `base^exponent` without materializing it.
///
/// `|bit_length(n/d)^e|` is bounded by `max(bits(n), bits(d)) * |e|` (the
/// estimate is deliberately conservative: a power can only shrink a
/// numerator it divides). Saturating arithmetic keeps the estimate finite for
/// absurd inputs.
fn estimate_power_bits(base: &BigRational, exponent: i64) -> u64 {
    let magnitude = exponent.unsigned_abs();
    let (numer, denom) = if exponent < 0 {
        (base.denom(), base.numer())
    } else {
        (base.numer(), base.denom())
    };
    numer.bits().max(denom.bits()).saturating_mul(magnitude)
}

/// Reject exact powers whose result would exceed [`MAX_POWER_RESULT_BITS`].
fn ensure_power_within_bits(base: &BigRational, exponent: i64) -> Result<(), MathMindError> {
    let estimated = estimate_power_bits(base, exponent);
    if estimated > MAX_POWER_RESULT_BITS {
        return Err(MathMindError::sandbox_violation(format!(
            "Exact power result would need about {estimated} bits, exceeding the limit ({MAX_POWER_RESULT_BITS})"
        ))
        .with_detail("estimated_bits", estimated)
        .with_detail("max_bits", MAX_POWER_RESULT_BITS));
    }
    Ok(())
}

fn evaluate_call(
    name: &str,
    args: &[Expr],
    context: &EvalContext,
) -> Result<BigRational, MathMindError> {
    let values = args
        .iter()
        .map(|arg| evaluate_with(arg, context))
        .collect::<Result<Vec<_>, _>>()?;
    match name {
        "abs" | "Abs" => {
            expect_arity(name, &values, 1)?;
            Ok(values[0].clone().abs())
        }
        "factorial" => {
            expect_arity(name, &values, 1)?;
            let n = nonnegative_u64(name, &values[0], MAX_FACTORIAL_ARG)?;
            Ok(BigRational::from_integer(factorial(n)))
        }
        "binomial" | "comb" => {
            expect_arity(name, &values, 2)?;
            let n = nonnegative_u64(name, &values[0], MAX_COMBINATORIAL_ARG)?;
            let k = nonnegative_u64(name, &values[1], MAX_COMBINATORIAL_ARG)?;
            Ok(BigRational::from_integer(binomial(n, k)))
        }
        "gcd" => {
            expect_arity(name, &values, 2)?;
            let left = integer_argument(name, &values[0])?;
            let right = integer_argument(name, &values[1])?;
            Ok(BigRational::from_integer(gcd_big(&left, &right)))
        }
        "lcm" => {
            expect_arity(name, &values, 2)?;
            let left = integer_argument(name, &values[0])?;
            let right = integer_argument(name, &values[1])?;
            Ok(BigRational::from_integer(lcm_big(&left, &right)))
        }
        "mod" | "Mod" => {
            expect_arity(name, &values, 2)?;
            let value = integer_argument(name, &values[0])?;
            let modulus = integer_argument(name, &values[1])?;
            if modulus.is_zero() {
                return Err(division_by_zero());
            }
            Ok(BigRational::from_integer(mod_big(&value, &modulus)))
        }
        "min" | "Min" => fold_min_max(&values, true),
        "max" | "Max" => fold_min_max(&values, false),
        "floor" => {
            expect_arity(name, &values, 1)?;
            Ok(BigRational::from_integer(floor_rational(&values[0])))
        }
        "ceiling" | "ceil" => {
            expect_arity(name, &values, 1)?;
            Ok(BigRational::from_integer(ceil_rational(&values[0])))
        }
        "sign" => {
            expect_arity(name, &values, 1)?;
            let value = &values[0];
            let sign = if value.is_zero() {
                0
            } else if value.is_positive() {
                1
            } else {
                -1
            };
            Ok(BigRational::from_integer(BigInt::from(sign)))
        }
        _ => Err(MathMindError::evaluation(format!(
            "function '{name}' is not exactly evaluable over the rationals"
        ))
        .with_detail("function", name.to_owned())),
    }
}

fn expect_arity(name: &str, values: &[BigRational], expected: usize) -> Result<(), MathMindError> {
    if values.len() == expected {
        Ok(())
    } else {
        Err(MathMindError::evaluation(format!(
            "function '{name}' expects {expected} argument(s), got {}",
            values.len()
        )))
    }
}

fn nonnegative_u64(name: &str, value: &BigRational, maximum: u64) -> Result<u64, MathMindError> {
    if !value.is_integer() {
        return Err(MathMindError::evaluation(format!(
            "function '{name}' requires integer arguments, got {value}"
        )));
    }
    let integer = value.to_integer();
    if integer.is_negative() {
        return Err(MathMindError::evaluation(format!(
            "function '{name}' requires non-negative arguments, got {integer}"
        )));
    }
    match integer.to_u64() {
        Some(number) if number <= maximum => Ok(number),
        _ => Err(MathMindError::sandbox_violation(format!(
            "function '{name}' argument {integer} exceeds the supported maximum ({maximum})"
        ))),
    }
}

fn integer_argument(name: &str, value: &BigRational) -> Result<BigInt, MathMindError> {
    if value.is_integer() {
        Ok(value.to_integer())
    } else {
        Err(MathMindError::evaluation(format!(
            "function '{name}' requires integer arguments, got {value}"
        )))
    }
}

fn fold_min_max(values: &[BigRational], minimum: bool) -> Result<BigRational, MathMindError> {
    let mut iter = values.iter();
    let first = iter
        .next()
        .ok_or_else(|| MathMindError::evaluation("min/max requires at least one argument"))?;
    Ok(iter.fold(first.clone(), |best, value| {
        if (minimum && value < &best) || (!minimum && value > &best) {
            value.clone()
        } else {
            best
        }
    }))
}

fn factorial(n: u64) -> BigInt {
    let mut result = BigInt::one();
    for factor in 2..=n {
        result *= BigInt::from(factor);
    }
    result
}

fn binomial(n: u64, k: u64) -> BigInt {
    if k > n {
        return BigInt::zero();
    }
    let k = k.min(n - k);
    let mut numerator = BigInt::one();
    let mut denominator = BigInt::one();
    for index in 0..k {
        numerator *= BigInt::from(n - index);
        denominator *= BigInt::from(index + 1);
    }
    numerator / denominator
}

fn gcd_big(left: &BigInt, right: &BigInt) -> BigInt {
    let mut a = left.abs();
    let mut b = right.abs();
    while !b.is_zero() {
        let remainder = &a % &b;
        a = b;
        b = remainder;
    }
    a
}

fn lcm_big(left: &BigInt, right: &BigInt) -> BigInt {
    if left.is_zero() || right.is_zero() {
        return BigInt::zero();
    }
    let product = left * right;
    (product / gcd_big(left, right)).abs()
}

fn mod_big(value: &BigInt, modulus: &BigInt) -> BigInt {
    let remainder = value % modulus;
    if remainder.is_zero() || remainder.sign() == modulus.sign() {
        remainder
    } else {
        remainder + modulus
    }
}

fn floor_rational(value: &BigRational) -> BigInt {
    let quotient = value.numer() / value.denom();
    let remainder = value.numer() % value.denom();
    if value.is_negative() && !remainder.is_zero() {
        quotient - 1
    } else {
        quotient
    }
}

fn ceil_rational(value: &BigRational) -> BigInt {
    let negated = -value.clone();
    -floor_rational(&negated)
}

// ---------------------------------------------------------------------------
// Symbolic simplification
// ---------------------------------------------------------------------------

impl Expr {
    /// Apply local algebraic identities and exact constant folding.
    pub fn simplify(&self) -> Self {
        simplify(self)
    }

    /// Simplify while recording the assumptions a rewrite relies on.
    ///
    /// Unlike [`Self::simplify`], this may cancel `u / u` to `1`, but only by
    /// reporting the side condition `u != 0`.
    pub fn simplify_with_conditions(&self) -> SimplifyResult {
        simplify_with_conditions(self)
    }
}

/// Apply local algebraic identities and exact constant folding.
pub fn simplify(expr: &Expr) -> Expr {
    match expr {
        Expr::Number(value) => Expr::Number(value.clone()),
        Expr::Symbol(name) => Expr::Symbol(name.clone()),
        Expr::Unary { op, operand } => simplify_unary(*op, simplify(operand)),
        Expr::Binary { op, lhs, rhs } => simplify_binary(*op, simplify(lhs), simplify(rhs)),
        Expr::Call { name, args } => simplify_call(name, args.iter().map(simplify).collect()),
    }
}

/// A side condition under which a conditional simplification is valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimplifyCondition {
    /// The expression must be non-zero.
    NonZero(Expr),
}

impl SimplifyCondition {
    /// The expression constrained by this condition.
    #[must_use]
    pub fn expr(&self) -> &Expr {
        match self {
            Self::NonZero(expr) => expr,
        }
    }
}

impl fmt::Display for SimplifyCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonZero(expr) => write!(f, "{expr} != 0"),
        }
    }
}

/// Result of [`simplify_with_conditions`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimplifyResult {
    /// Simplified expression.
    pub expr: Expr,
    /// Assumptions under which `expr` equals the input.
    ///
    /// The list is deduplicated and ordered by first occurrence. It is a
    /// sufficient set, not a minimal one: a rewrite inside a subexpression
    /// keeps its condition even when the outer context makes it irrelevant
    /// (for example `0 * (x / x)`).
    pub conditions: Vec<SimplifyCondition>,
}

impl SimplifyResult {
    /// Whether the rewrite needed no assumptions.
    #[must_use]
    pub fn is_unconditional(&self) -> bool {
        self.conditions.is_empty()
    }
}

fn merge_conditions(
    target: &mut Vec<SimplifyCondition>,
    source: impl IntoIterator<Item = SimplifyCondition>,
) {
    for condition in source {
        if !target.contains(&condition) {
            target.push(condition);
        }
    }
}

/// Simplify while tracking non-zero assumptions.
///
/// This is the conditional counterpart of [`simplify`]: it additionally
/// cancels `u / u` to `1`, recording `u != 0` because the quotient is
/// undefined at `u = 0`. Every other rewrite is unconditional. The plain
/// [`simplify`] stays conservative and never cancels a symbolic quotient.
pub fn simplify_with_conditions(expr: &Expr) -> SimplifyResult {
    match expr {
        Expr::Number(value) => SimplifyResult {
            expr: Expr::Number(value.clone()),
            conditions: Vec::new(),
        },
        Expr::Symbol(name) => SimplifyResult {
            expr: Expr::Symbol(name.clone()),
            conditions: Vec::new(),
        },
        Expr::Unary { op, operand } => {
            let mut inner = simplify_with_conditions(operand);
            inner.expr = simplify_unary(*op, inner.expr);
            inner
        }
        Expr::Binary { op, lhs, rhs } => {
            let left = simplify_with_conditions(lhs);
            let right = simplify_with_conditions(rhs);
            let mut conditions = left.conditions;
            merge_conditions(&mut conditions, right.conditions);
            let simplified = simplify_binary(*op, left.expr.clone(), right.expr.clone());
            // `u / u = 1` is only valid for `u != 0`. `simplify_binary`
            // already cancelled literal non-zero quotients; anything still
            // wrapped in a division needs the recorded assumption.
            if *op == BinaryOp::Div
                && left.expr == right.expr
                && !is_zero(&left.expr)
                && matches!(
                    &simplified,
                    Expr::Binary {
                        op: BinaryOp::Div,
                        ..
                    }
                )
            {
                merge_conditions(&mut conditions, [SimplifyCondition::NonZero(left.expr)]);
                return SimplifyResult {
                    expr: Expr::int(1),
                    conditions,
                };
            }
            SimplifyResult {
                expr: simplified,
                conditions,
            }
        }
        Expr::Call { name, args } => {
            let mut conditions = Vec::new();
            let mut simplified_args = Vec::with_capacity(args.len());
            for arg in args {
                let result = simplify_with_conditions(arg);
                merge_conditions(&mut conditions, result.conditions);
                simplified_args.push(result.expr);
            }
            SimplifyResult {
                expr: simplify_call(name, simplified_args),
                conditions,
            }
        }
    }
}

fn is_zero(expr: &Expr) -> bool {
    matches!(expr, Expr::Number(value) if value.is_zero())
}

fn is_one(expr: &Expr) -> bool {
    matches!(expr, Expr::Number(value) if value.is_one())
}

fn simplify_unary(op: UnaryOp, operand: Expr) -> Expr {
    match (op, operand) {
        (UnaryOp::Pos, expr) => expr,
        (UnaryOp::Neg, Expr::Number(value)) => Expr::Number(-value),
        (
            UnaryOp::Neg,
            Expr::Unary {
                op: UnaryOp::Neg,
                operand,
            },
        ) => *operand,
        (UnaryOp::Neg, expr) => Expr::unary(UnaryOp::Neg, expr),
    }
}

fn simplify_binary(op: BinaryOp, lhs: Expr, rhs: Expr) -> Expr {
    match op {
        BinaryOp::Add => {
            if let (Expr::Number(a), Expr::Number(b)) = (&lhs, &rhs) {
                return Expr::Number(a + b);
            }
            if is_zero(&rhs) {
                return lhs;
            }
            if is_zero(&lhs) {
                return rhs;
            }
        }
        BinaryOp::Sub => {
            if let (Expr::Number(a), Expr::Number(b)) = (&lhs, &rhs) {
                return Expr::Number(a - b);
            }
            if is_zero(&rhs) {
                return lhs;
            }
            if is_zero(&lhs) {
                return Expr::unary(UnaryOp::Neg, rhs);
            }
            if lhs == rhs {
                return Expr::int(0);
            }
        }
        BinaryOp::Mul => {
            if let (Expr::Number(a), Expr::Number(b)) = (&lhs, &rhs) {
                return Expr::Number(a * b);
            }
            if is_zero(&lhs) || is_zero(&rhs) {
                return Expr::int(0);
            }
            if is_one(&rhs) {
                return lhs;
            }
            if is_one(&lhs) {
                return rhs;
            }
        }
        BinaryOp::Div => {
            if let (Expr::Number(a), Expr::Number(b)) = (&lhs, &rhs) {
                if !b.is_zero() {
                    return Expr::Number(a / b);
                }
            }
            if is_one(&rhs) {
                return lhs;
            }
            if is_zero(&lhs) && !is_zero(&rhs) {
                return Expr::int(0);
            }
            // `u / u = 1` only holds when `u` is known non-zero. A symbolic
            // `u` may vanish (`x / x` is undefined at `x = 0`), so it must
            // not be cancelled unconditionally (W20-17/W22-C-02).
            if lhs == rhs && matches!(&lhs, Expr::Number(value) if !value.is_zero()) {
                return Expr::int(1);
            }
        }
        BinaryOp::Pow => {
            if is_zero(&rhs) {
                return Expr::int(1);
            }
            if is_one(&rhs) {
                return lhs;
            }
            if is_one(&lhs) {
                return Expr::int(1);
            }
            if let (Expr::Number(base), Expr::Number(exponent)) = (&lhs, &rhs) {
                if exponent.is_integer() {
                    if let Some(value) = exponent.to_integer().to_i64() {
                        let magnitude = value.unsigned_abs();
                        if magnitude <= u64::from(MAX_EXPONENT_MAGNITUDE)
                            && !(value < 0 && base.is_zero())
                            && ensure_power_within_bits(base, value).is_ok()
                        {
                            return Expr::Number(pow_rational(base, value));
                        }
                    }
                }
            }
        }
    }
    Expr::binary(op, lhs, rhs)
}

fn simplify_call(name: &str, args: Vec<Expr>) -> Expr {
    match (name, args.as_slice()) {
        ("abs" | "Abs", [Expr::Number(value)]) => return Expr::Number(value.clone().abs()),
        ("floor", [Expr::Number(value)]) => {
            return Expr::Number(BigRational::from_integer(floor_rational(value)));
        }
        ("ceiling" | "ceil", [Expr::Number(value)]) => {
            return Expr::Number(BigRational::from_integer(ceil_rational(value)));
        }
        ("sign", [Expr::Number(value)]) => {
            let sign = if value.is_zero() {
                0
            } else if value.is_positive() {
                1
            } else {
                -1
            };
            return Expr::Number(BigRational::from_integer(BigInt::from(sign)));
        }
        ("factorial", [Expr::Number(value)]) => {
            if let Some(n) = small_nonnegative(value, 20) {
                return Expr::Number(BigRational::from_integer(factorial(n)));
            }
        }
        ("binomial" | "comb", [Expr::Number(n), Expr::Number(k)]) => {
            if let (Some(n), Some(k)) = (small_nonnegative(n, 100), small_nonnegative(k, 100)) {
                return Expr::Number(BigRational::from_integer(binomial(n, k)));
            }
        }
        ("gcd", [Expr::Number(a), Expr::Number(b)]) if a.is_integer() && b.is_integer() => {
            return Expr::Number(BigRational::from_integer(gcd_big(
                &a.to_integer(),
                &b.to_integer(),
            )));
        }
        ("lcm", [Expr::Number(a), Expr::Number(b)]) if a.is_integer() && b.is_integer() => {
            return Expr::Number(BigRational::from_integer(lcm_big(
                &a.to_integer(),
                &b.to_integer(),
            )));
        }
        ("min" | "Min", _) if !args.is_empty() => {
            if let Some(values) = number_values(&args) {
                if let Ok(best) = fold_min_max(&values, true) {
                    return Expr::Number(best);
                }
            }
        }
        ("max" | "Max", _) if !args.is_empty() => {
            if let Some(values) = number_values(&args) {
                if let Ok(best) = fold_min_max(&values, false) {
                    return Expr::Number(best);
                }
            }
        }
        _ => {}
    }
    Expr::call(name, args)
}

fn number_values(args: &[Expr]) -> Option<Vec<BigRational>> {
    args.iter()
        .map(|arg| match arg {
            Expr::Number(value) => Some(value.clone()),
            _ => None,
        })
        .collect()
}

fn small_nonnegative(value: &BigRational, maximum: u64) -> Option<u64> {
    if !value.is_integer() {
        return None;
    }
    let integer = value.to_integer();
    if integer.is_negative() {
        return None;
    }
    match integer.to_u64() {
        Some(n) if n <= maximum => Some(n),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Symbolic differentiation
// ---------------------------------------------------------------------------

impl Expr {
    /// Differentiate with respect to `variable` and simplify the result.
    pub fn differentiate(&self, variable: &str) -> Result<Self, MathMindError> {
        differentiate(self, variable)
    }
}

/// Differentiate `expr` with respect to `variable` and simplify the result.
///
/// Polynomials, rational functions, powers, and the elementary functions
/// `sin cos tan exp log ln sqrt sinh cosh tanh asin acos atan` are supported.
///
/// The derivative is bounded by [`MAX_DIFFERENTIATE_NODES`]; see
/// [`differentiate_with_budget`].
pub fn differentiate(expr: &Expr, variable: &str) -> Result<Expr, MathMindError> {
    differentiate_with_budget(expr, variable, MAX_DIFFERENTIATE_NODES)
}

/// Differentiate with an explicit cap on the size of intermediate results.
///
/// The quotient rule (and the general power rule) duplicate their operands, so
/// the derivative of a deeply nested expression can grow exponentially (for
/// example `((x+1)/(x+2))` nested a few dozen times). Every intermediate
/// derivative is checked against `max_nodes` and a `SANDBOX_VIOLATION` is
/// returned instead of attempting the allocation.
pub fn differentiate_with_budget(
    expr: &Expr,
    variable: &str,
    max_nodes: usize,
) -> Result<Expr, MathMindError> {
    let budget = DifferentiateBudget { max_nodes };
    let derivative = differentiate_node(expr, variable, &budget)?;
    Ok(simplify(&derivative))
}

/// Upper bound on the node count of any intermediate derivative.
struct DifferentiateBudget {
    max_nodes: usize,
}

impl DifferentiateBudget {
    fn check(&self, expr: &Expr) -> Result<(), MathMindError> {
        let nodes = expr.node_count();
        if nodes > self.max_nodes {
            return Err(MathMindError::sandbox_violation(format!(
                "Differentiation produced {nodes} nodes, exceeding the node budget ({})",
                self.max_nodes
            ))
            .with_detail("nodes", nodes as u64)
            .with_detail("max_nodes", self.max_nodes as u64));
        }
        Ok(())
    }
}

fn differentiate_node(
    expr: &Expr,
    variable: &str,
    budget: &DifferentiateBudget,
) -> Result<Expr, MathMindError> {
    let result = differentiate_unchecked(expr, variable, budget)?;
    budget.check(&result)?;
    Ok(result)
}

fn differentiate_unchecked(
    expr: &Expr,
    variable: &str,
    budget: &DifferentiateBudget,
) -> Result<Expr, MathMindError> {
    match expr {
        Expr::Number(_) => Ok(Expr::int(0)),
        Expr::Symbol(name) => Ok(if name == variable {
            Expr::int(1)
        } else {
            Expr::int(0)
        }),
        Expr::Unary {
            op: UnaryOp::Pos,
            operand,
        } => differentiate_node(operand, variable, budget),
        Expr::Unary {
            op: UnaryOp::Neg,
            operand,
        } => Ok(Expr::unary(
            UnaryOp::Neg,
            differentiate_node(operand, variable, budget)?,
        )),
        Expr::Binary { op, lhs, rhs } => {
            let left = differentiate_node(lhs, variable, budget)?;
            let right = differentiate_node(rhs, variable, budget)?;
            match op {
                BinaryOp::Add => Ok(Expr::binary(BinaryOp::Add, left, right)),
                BinaryOp::Sub => Ok(Expr::binary(BinaryOp::Sub, left, right)),
                BinaryOp::Mul => Ok(Expr::binary(
                    BinaryOp::Add,
                    Expr::binary(BinaryOp::Mul, left, rhs.as_ref().clone()),
                    Expr::binary(BinaryOp::Mul, lhs.as_ref().clone(), right),
                )),
                BinaryOp::Div => Ok(Expr::binary(
                    BinaryOp::Div,
                    Expr::binary(
                        BinaryOp::Sub,
                        Expr::binary(BinaryOp::Mul, left, rhs.as_ref().clone()),
                        Expr::binary(BinaryOp::Mul, lhs.as_ref().clone(), right),
                    ),
                    Expr::pow(rhs.as_ref().clone(), Expr::int(2)),
                )),
                BinaryOp::Pow => differentiate_power(lhs, rhs, left, right),
            }
        }
        Expr::Call { name, args } => differentiate_call(name, args, variable, budget),
    }
}

fn differentiate_power(
    base: &Expr,
    exponent: &Expr,
    base_derivative: Expr,
    exponent_derivative: Expr,
) -> Result<Expr, MathMindError> {
    if is_zero(&exponent_derivative) {
        // d/dx base^c = c * base^(c-1) * base'
        return Ok(Expr::binary(
            BinaryOp::Mul,
            Expr::binary(
                BinaryOp::Mul,
                exponent.clone(),
                Expr::pow(
                    base.clone(),
                    Expr::binary(BinaryOp::Sub, exponent.clone(), Expr::int(1)),
                ),
            ),
            base_derivative,
        ));
    }
    if is_zero(&base_derivative) {
        // d/dx c^u = c^u * ln(c) * u'
        return Ok(Expr::binary(
            BinaryOp::Mul,
            Expr::binary(
                BinaryOp::Mul,
                Expr::pow(base.clone(), exponent.clone()),
                Expr::call("log", vec![base.clone()]),
            ),
            exponent_derivative,
        ));
    }
    // General case: base^exponent * (exponent' * ln(base) + exponent * base'/base)
    let bracket = Expr::binary(
        BinaryOp::Add,
        Expr::binary(
            BinaryOp::Mul,
            exponent_derivative,
            Expr::call("log", vec![base.clone()]),
        ),
        Expr::binary(
            BinaryOp::Mul,
            exponent.clone(),
            Expr::binary(BinaryOp::Div, base_derivative, base.clone()),
        ),
    );
    Ok(Expr::binary(
        BinaryOp::Mul,
        Expr::pow(base.clone(), exponent.clone()),
        bracket,
    ))
}

fn differentiate_call(
    name: &str,
    args: &[Expr],
    variable: &str,
    budget: &DifferentiateBudget,
) -> Result<Expr, MathMindError> {
    if args.len() != 1 {
        return Err(MathMindError::evaluation(format!(
            "differentiation requires a unary function, '{name}' has {} arguments",
            args.len()
        )));
    }
    let argument = &args[0];
    let inner = differentiate_node(argument, variable, budget)?;
    let chain = |outer: Expr| Expr::binary(BinaryOp::Mul, outer, inner.clone());
    match name {
        "sin" => Ok(chain(Expr::call("cos", vec![argument.clone()]))),
        "cos" => Ok(chain(Expr::unary(
            UnaryOp::Neg,
            Expr::call("sin", vec![argument.clone()]),
        ))),
        "tan" => Ok(chain(Expr::binary(
            BinaryOp::Div,
            Expr::int(1),
            Expr::pow(Expr::call("cos", vec![argument.clone()]), Expr::int(2)),
        ))),
        "exp" => Ok(chain(Expr::call("exp", vec![argument.clone()]))),
        "log" | "ln" => Ok(chain(Expr::binary(
            BinaryOp::Div,
            Expr::int(1),
            argument.clone(),
        ))),
        "sqrt" => Ok(chain(Expr::binary(
            BinaryOp::Div,
            Expr::int(1),
            Expr::binary(
                BinaryOp::Mul,
                Expr::int(2),
                Expr::call("sqrt", vec![argument.clone()]),
            ),
        ))),
        "sinh" => Ok(chain(Expr::call("cosh", vec![argument.clone()]))),
        "cosh" => Ok(chain(Expr::call("sinh", vec![argument.clone()]))),
        "tanh" => Ok(chain(Expr::binary(
            BinaryOp::Div,
            Expr::int(1),
            Expr::pow(Expr::call("cosh", vec![argument.clone()]), Expr::int(2)),
        ))),
        "asin" => Ok(chain(Expr::binary(
            BinaryOp::Div,
            Expr::int(1),
            Expr::call(
                "sqrt",
                vec![Expr::binary(
                    BinaryOp::Sub,
                    Expr::int(1),
                    Expr::pow(argument.clone(), Expr::int(2)),
                )],
            ),
        ))),
        "acos" => Ok(chain(Expr::unary(
            UnaryOp::Neg,
            Expr::binary(
                BinaryOp::Div,
                Expr::int(1),
                Expr::call(
                    "sqrt",
                    vec![Expr::binary(
                        BinaryOp::Sub,
                        Expr::int(1),
                        Expr::pow(argument.clone(), Expr::int(2)),
                    )],
                ),
            ),
        ))),
        "atan" => Ok(chain(Expr::binary(
            BinaryOp::Div,
            Expr::int(1),
            Expr::binary(
                BinaryOp::Add,
                Expr::int(1),
                Expr::pow(argument.clone(), Expr::int(2)),
            ),
        ))),
        _ => Err(MathMindError::evaluation(format!(
            "differentiation of function '{name}' is not supported"
        ))
        .with_detail("function", name.to_owned())),
    }
}

// ---------------------------------------------------------------------------
// Expansion
// ---------------------------------------------------------------------------

impl Expr {
    /// Distribute products over sums and unfold small non-negative powers.
    ///
    /// The expansion is bounded by [`MAX_EXPAND_NODES`]; see
    /// [`expand_with_budget`] for a custom budget.
    pub fn expand(&self) -> Self {
        expand(self)
    }

    /// Distribute products over sums with an explicit node budget.
    pub fn expand_with_budget(&self, max_nodes: usize) -> Self {
        expand_with_budget(self, max_nodes)
    }
}

/// Default cap on the number of nodes produced by [`expand`].
pub const MAX_EXPAND_NODES: usize = 4096;

/// Distribute products over sums and unfold small non-negative powers.
pub fn expand(expr: &Expr) -> Expr {
    expand_with_budget(expr, MAX_EXPAND_NODES)
}

/// Distribute products over sums and unfold small non-negative powers, using
/// at most `max_nodes` expansion steps.
///
/// When the budget is exhausted the remaining sub-expression is returned
/// unchanged (products stay undistributed). The result is therefore always
/// bounded, at the cost of being only a partial normal form; callers that
/// need an exact expansion must use a budget large enough for their input.
pub fn expand_with_budget(expr: &Expr, max_nodes: usize) -> Expr {
    let mut budget = ExpandBudget {
        remaining: max_nodes,
    };
    budget.expand(expr)
}

struct ExpandBudget {
    remaining: usize,
}

impl ExpandBudget {
    /// Spend one unit of budget; `false` means the budget is exhausted.
    fn charge(&mut self) -> bool {
        if self.remaining == 0 {
            false
        } else {
            self.remaining -= 1;
            true
        }
    }

    fn expand(&mut self, expr: &Expr) -> Expr {
        if !self.charge() {
            return expr.clone();
        }
        match expr {
            Expr::Number(_) | Expr::Symbol(_) => expr.clone(),
            Expr::Unary { op, operand } => Expr::unary(*op, self.expand(operand)),
            Expr::Binary { op, lhs, rhs } => match op {
                BinaryOp::Add => Expr::binary(BinaryOp::Add, self.expand(lhs), self.expand(rhs)),
                BinaryOp::Sub => Expr::binary(BinaryOp::Sub, self.expand(lhs), self.expand(rhs)),
                BinaryOp::Mul => {
                    let left = self.expand(lhs);
                    let right = self.expand(rhs);
                    self.distribute(&left, &right)
                }
                BinaryOp::Div => Expr::binary(BinaryOp::Div, self.expand(lhs), self.expand(rhs)),
                BinaryOp::Pow => {
                    let base = self.expand(lhs);
                    let exponent = self.expand(rhs);
                    if let Expr::Number(value) = &exponent {
                        if value.is_integer() {
                            if let Some(power) = value.to_integer().to_u32() {
                                if power <= MAX_EXPAND_EXPONENT {
                                    return simplify(&self.expand_power(&base, power));
                                }
                            }
                        }
                    }
                    Expr::binary(BinaryOp::Pow, base, exponent)
                }
            },
            Expr::Call { name, args } => {
                Expr::call(name, args.iter().map(|arg| self.expand(arg)).collect())
            }
        }
    }

    fn expand_power(&mut self, base: &Expr, exponent: u32) -> Expr {
        let mut accumulator = Expr::int(1);
        for _ in 0..exponent {
            if self.remaining == 0 {
                return Expr::binary(BinaryOp::Pow, base.clone(), Expr::int(i64::from(exponent)));
            }
            accumulator = self.distribute(&accumulator, base);
        }
        accumulator
    }

    fn distribute(&mut self, lhs: &Expr, rhs: &Expr) -> Expr {
        if !self.charge() {
            return Expr::binary(BinaryOp::Mul, lhs.clone(), rhs.clone());
        }
        match lhs {
            Expr::Binary {
                op: BinaryOp::Add,
                lhs: left,
                rhs: right,
            } => {
                let left = self.distribute(left, rhs);
                let right = self.distribute(right, rhs);
                Expr::binary(BinaryOp::Add, left, right)
            }
            Expr::Binary {
                op: BinaryOp::Sub,
                lhs: left,
                rhs: right,
            } => {
                let left = self.distribute(left, rhs);
                let right = self.distribute(right, rhs);
                Expr::binary(BinaryOp::Sub, left, right)
            }
            _ => match rhs {
                Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: left,
                    rhs: right,
                } => {
                    let left = self.distribute(lhs, left);
                    let right = self.distribute(lhs, right);
                    Expr::binary(BinaryOp::Add, left, right)
                }
                Expr::Binary {
                    op: BinaryOp::Sub,
                    lhs: left,
                    rhs: right,
                } => {
                    let left = self.distribute(lhs, left);
                    let right = self.distribute(lhs, right);
                    Expr::binary(BinaryOp::Sub, left, right)
                }
                _ => Expr::binary(BinaryOp::Mul, lhs.clone(), rhs.clone()),
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Structural SHA-256 fingerprints
// ---------------------------------------------------------------------------

impl Expr {
    /// SHA-256 of the canonical structural signature.
    pub fn fingerprint(&self) -> String {
        structural_fingerprint(self)
    }

    /// Domain-scoped SHA-256 structural fingerprint.
    pub fn fingerprint_in_domain(&self, domain: &str) -> String {
        structural_fingerprint_in_domain(self, domain)
    }
}

/// Canonical structural serialization used as fingerprint input.
///
/// The encoding is unambiguous and order-preserving: `x + y` and `y + x`
/// deliberately hash differently, while numerically equal rationals hash
/// identically because [`BigRational`] normalizes at construction.
pub fn structural_signature(expr: &Expr) -> String {
    let mut output = String::new();
    write_signature(expr, &mut output);
    output
}

fn write_signature(expr: &Expr, output: &mut String) {
    match expr {
        Expr::Number(value) => {
            let _ = write!(output, "num({}/{})", value.numer(), value.denom());
        }
        Expr::Symbol(name) => {
            let _ = write!(output, "sym({name})");
        }
        Expr::Unary { op, operand } => {
            let tag = match op {
                UnaryOp::Neg => "neg",
                UnaryOp::Pos => "pos",
            };
            let _ = write!(output, "{tag}(");
            write_signature(operand, output);
            output.push(')');
        }
        Expr::Binary { op, lhs, rhs } => {
            let tag = match op {
                BinaryOp::Add => "add",
                BinaryOp::Sub => "sub",
                BinaryOp::Mul => "mul",
                BinaryOp::Div => "div",
                BinaryOp::Pow => "pow",
            };
            let _ = write!(output, "{tag}(");
            write_signature(lhs, output);
            output.push(',');
            write_signature(rhs, output);
            output.push(')');
        }
        Expr::Call { name, args } => {
            let _ = write!(output, "call({name}");
            for arg in args {
                output.push(',');
                write_signature(arg, output);
            }
            output.push(')');
        }
    }
}

/// SHA-256 hex digest of the canonical structural signature.
pub fn structural_fingerprint(expr: &Expr) -> String {
    sha256_hex(structural_signature(expr).as_bytes())
}

/// Domain-scoped SHA-256 fingerprint: `sha256("<domain>::<signature>")`.
pub fn structural_fingerprint_in_domain(expr: &Expr, domain: &str) -> String {
    let normalized_domain = domain.trim().to_lowercase();
    let signature = structural_signature(expr);
    sha256_hex(format!("{normalized_domain}::{signature}").as_bytes())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest.iter() {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

// ---------------------------------------------------------------------------
// AST sandbox policies
// ---------------------------------------------------------------------------

/// Numeric AST limits for a sandbox level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SandboxLimits {
    /// Maximum node depth (root is depth 0).
    pub max_depth: usize,
    /// Maximum total node count.
    pub max_nodes: usize,
    /// Maximum absolute exponent magnitude.
    pub max_exponent_magnitude: u32,
}

impl SandboxLimits {
    /// Level-1 limits: general symbolic expressions.
    pub const LEVEL1: Self = Self {
        max_depth: MAX_AST_DEPTH,
        max_nodes: MAX_AST_NODES,
        max_exponent_magnitude: MAX_EXPONENT_MAGNITUDE,
    };

    /// Level-2 limits: stricter bounds for untrusted predicates.
    pub const LEVEL2: Self = Self {
        max_depth: 24,
        max_nodes: 128,
        max_exponent_magnitude: 64,
    };
}

/// Sandbox policy selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxLevel {
    /// General expression policy.
    Level1,
    /// Stricter predicate policy.
    Level2,
}

impl SandboxLevel {
    /// Numeric limits for this level.
    pub const fn limits(self) -> SandboxLimits {
        match self {
            Self::Level1 => SandboxLimits::LEVEL1,
            Self::Level2 => SandboxLimits::LEVEL2,
        }
    }

    /// Human-readable level name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Level1 => "level1",
            Self::Level2 => "level2",
        }
    }
}

/// Functions accepted by the Level-1 expression sandbox.
pub const LEVEL1_ALLOWED_FUNCTIONS: &[&str] = &[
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
    "floor",
    "ceiling",
    "ceil",
    "sign",
    "gcd",
    "lcm",
    "Mod",
    "mod",
    "Min",
    "min",
    "Max",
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
    "f",
    "g",
    "h",
    "F",
    "G",
    "H",
    "a",
    "b",
    "u",
    "v",
    "y",
    "T",
    "P",
    "Q",
];

/// Functions accepted by the Level-2 predicate sandbox.
pub const LEVEL2_ALLOWED_FUNCTIONS: &[&str] = &[
    "abs",
    "all",
    "any",
    "bool",
    "divmod",
    "enumerate",
    "filter",
    "float",
    "int",
    "len",
    "list",
    "map",
    "max",
    "min",
    "pow",
    "range",
    "round",
    "set",
    "sorted",
    "sum",
    "tuple",
    "zip",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "sinh",
    "cosh",
    "tanh",
    "exp",
    "log",
    "log10",
    "sqrt",
    "factorial",
    "gcd",
    "lcm",
    "comb",
    "perm",
    "floor",
    "ceil",
    "isqrt",
    "fabs",
    "Fraction",
    "Decimal",
];

/// Identifiers that are never permitted in a sandboxed expression.
const FORBIDDEN_IDENTIFIERS: &[&str] = &[
    "eval",
    "exec",
    "compile",
    "open",
    "input",
    "print",
    "getattr",
    "setattr",
    "delattr",
    "hasattr",
    "globals",
    "locals",
    "vars",
    "dir",
    "type",
    "object",
    "breakpoint",
    "exit",
    "quit",
    "help",
    "os",
    "sys",
    "subprocess",
    "socket",
    "pathlib",
    "shutil",
    "importlib",
    "builtins",
    "__import__",
];

/// Enforce depth, node-count, exponent, and identifier safety without a
/// function whitelist.
pub fn validate_ast(expr: &Expr, limits: SandboxLimits) -> Result<(), MathMindError> {
    let mut nodes = 0;
    validate_node(expr, 0, &mut nodes, limits, None)
}

/// Enforce the Level-1 sandbox policy.
pub fn validate_level1(expr: &Expr) -> Result<(), MathMindError> {
    let mut nodes = 0;
    validate_node(
        expr,
        0,
        &mut nodes,
        SandboxLimits::LEVEL1,
        Some(LEVEL1_ALLOWED_FUNCTIONS),
    )
}

/// Enforce the Level-2 sandbox policy (stricter limits and whitelist).
pub fn validate_level2(expr: &Expr) -> Result<(), MathMindError> {
    let mut nodes = 0;
    validate_node(
        expr,
        0,
        &mut nodes,
        SandboxLimits::LEVEL2,
        Some(LEVEL2_ALLOWED_FUNCTIONS),
    )?;
    validate_level2_call_exponents(expr)
}

fn validate_node(
    expr: &Expr,
    depth: usize,
    nodes: &mut usize,
    limits: SandboxLimits,
    allowed_functions: Option<&[&str]>,
) -> Result<(), MathMindError> {
    *nodes += 1;
    if depth > limits.max_depth {
        return Err(MathMindError::sandbox_violation(format!(
            "Expression AST depth exceeds limit ({})",
            limits.max_depth
        ))
        .with_detail("depth", depth as u64)
        .with_detail("max_depth", limits.max_depth as u64));
    }
    if *nodes > limits.max_nodes {
        return Err(MathMindError::sandbox_violation(format!(
            "Expression AST node count exceeds limit ({})",
            limits.max_nodes
        ))
        .with_detail("max_nodes", limits.max_nodes as u64));
    }
    match expr {
        Expr::Number(_) => Ok(()),
        Expr::Symbol(name) => check_identifier(name),
        Expr::Unary { operand, .. } => {
            validate_node(operand, depth + 1, nodes, limits, allowed_functions)
        }
        Expr::Binary { op, lhs, rhs } => {
            if *op == BinaryOp::Pow {
                check_exponent(rhs, limits)?;
            }
            validate_node(lhs, depth + 1, nodes, limits, allowed_functions)?;
            validate_node(rhs, depth + 1, nodes, limits, allowed_functions)
        }
        Expr::Call { name, args } => {
            check_identifier(name)?;
            if let Some(allowed) = allowed_functions {
                if !allowed.contains(&name.as_str()) {
                    return Err(MathMindError::unsupported_notation_at(
                        format!("Unsupported function call '{name}'"),
                        Some(name.clone()),
                        None,
                    ));
                }
            }
            for arg in args {
                validate_node(arg, depth + 1, nodes, limits, allowed_functions)?;
            }
            Ok(())
        }
    }
}

fn check_identifier(name: &str) -> Result<(), MathMindError> {
    if name.starts_with('_') || name.contains("__") {
        return Err(MathMindError::sandbox_violation(format!(
            "Dunder or private identifier not permitted: '{name}'"
        ))
        .with_detail("identifier", name.to_owned()));
    }
    if FORBIDDEN_IDENTIFIERS.contains(&name) {
        return Err(MathMindError::sandbox_violation(format!(
            "Forbidden identifier in mathematical expression: '{name}'"
        ))
        .with_detail("identifier", name.to_owned()));
    }
    Ok(())
}

fn check_exponent(expr: &Expr, limits: SandboxLimits) -> Result<(), MathMindError> {
    if let Some(magnitude) = estimate_constant_magnitude(expr) {
        let magnitude = magnitude.abs();
        if magnitude > f64::from(limits.max_exponent_magnitude) {
            return Err(MathMindError::sandbox_violation(format!(
                "Exponent magnitude {magnitude} exceeds limit ({})",
                limits.max_exponent_magnitude
            ))
            .with_detail("exponent", magnitude)
            .with_detail(
                "max_exponent_magnitude",
                u64::from(limits.max_exponent_magnitude),
            ));
        }
    }
    Ok(())
}

/// Estimate the magnitude of a constant sub-expression without materializing
/// it, so `2^(10^100)` is rejected cheaply instead of exhausting memory.
fn estimate_constant_magnitude(expr: &Expr) -> Option<f64> {
    match expr {
        Expr::Number(value) => value.to_f64().map(|number| number.abs()),
        Expr::Unary { operand, .. } => estimate_constant_magnitude(operand),
        Expr::Binary { op, lhs, rhs } => {
            let left = estimate_constant_magnitude(lhs)?;
            let right = estimate_constant_magnitude(rhs)?;
            let value = match op {
                BinaryOp::Add => left + right,
                BinaryOp::Sub => left - right,
                BinaryOp::Mul => left * right,
                BinaryOp::Div => {
                    if right == 0.0 {
                        return None;
                    }
                    left / right
                }
                BinaryOp::Pow => {
                    if right == 0.0 {
                        1.0
                    } else {
                        let magnitude = left.powf(right);
                        if magnitude.is_nan() {
                            return None;
                        }
                        magnitude
                    }
                }
            };
            if value.is_nan() {
                None
            } else if value.is_finite() {
                Some(value)
            } else {
                Some(f64::INFINITY)
            }
        }
        Expr::Symbol(_) | Expr::Call { .. } => None,
    }
}

fn validate_level2_call_exponents(expr: &Expr) -> Result<(), MathMindError> {
    match expr {
        Expr::Call { name, args } => {
            if name == "pow" {
                if let Some(exponent) = args.get(1) {
                    check_exponent(exponent, SandboxLimits::LEVEL2)?;
                }
            }
            for arg in args {
                validate_level2_call_exponents(arg)?;
            }
            Ok(())
        }
        Expr::Unary { operand, .. } => validate_level2_call_exponents(operand),
        Expr::Binary { lhs, rhs, .. } => {
            validate_level2_call_exponents(lhs)?;
            validate_level2_call_exponents(rhs)
        }
        Expr::Number(_) | Expr::Symbol(_) => Ok(()),
    }
}

/// Rewrite postfix factorial, then parse and enforce the selected sandbox.
pub fn parse_sandboxed(input: &str, level: SandboxLevel) -> Result<Expr, MathMindError> {
    let rewritten = rewrite_postfix_factorial(input)?;
    if level == SandboxLevel::Level2 {
        validate_string_literals(&rewritten)?;
    }
    let expr = parse_expression(&rewritten)?;
    match level {
        SandboxLevel::Level1 => validate_level1(&expr),
        SandboxLevel::Level2 => validate_level2(&expr),
    }?;
    Ok(expr)
}

// ---------------------------------------------------------------------------
// F-string-safe postfix factorial rewriting
// ---------------------------------------------------------------------------

/// Find the next `!` that is outside string literals and is not part of `!=`.
fn find_postfix_factorial_bang(chars: &[char]) -> Option<usize> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, &ch) in chars.iter().enumerate() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch == '!' && chars.get(index + 1) != Some(&'=') {
            return Some(index);
        }
    }
    None
}

/// Rewrite postfix factorial notation such as `n!` or `(n + 1)!` to
/// `factorial(...)`.
///
/// `!` inside string literals (including f-string conversion specifiers like
/// `f"{x!r}"`) and the `!=` operator are left untouched.
pub fn rewrite_postfix_factorial(input: &str) -> Result<String, MathMindError> {
    let mut chars: Vec<char> = input.chars().collect();
    loop {
        let Some(index) = find_postfix_factorial_bang(&chars) else {
            return Ok(chars.into_iter().collect());
        };
        if index == 0 {
            return Err(MathMindError::unsupported_notation_at(
                "Malformed postfix '!' at start of expression",
                Some("!".to_owned()),
                Some(0),
            ));
        }
        let previous = chars[index - 1];
        let (start, operand) = if previous == ')' {
            let mut depth = 0i64;
            let mut start = index - 1;
            loop {
                match chars[start] {
                    ')' => depth += 1,
                    '(' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                if start == 0 {
                    break;
                }
                start -= 1;
            }
            if depth != 0 {
                return Err(MathMindError::unsupported_notation_at(
                    "Unbalanced parentheses before '!'",
                    Some("!".to_owned()),
                    Some(index),
                ));
            }
            let mut function_start = start;
            while function_start > 0
                && (chars[function_start - 1].is_alphanumeric() || chars[function_start - 1] == '_')
            {
                function_start -= 1;
            }
            let operand: String = chars[function_start..index].iter().collect();
            (function_start, operand)
        } else if previous.is_alphanumeric() || previous == '_' {
            let mut start = index - 1;
            while start > 0
                && (chars[start - 1].is_alphanumeric()
                    || chars[start - 1] == '_'
                    || chars[start - 1] == '.')
            {
                start -= 1;
            }
            let operand: String = chars[start..index].iter().collect();
            (start, operand)
        } else {
            return Err(MathMindError::unsupported_notation_at(
                "Malformed postfix '!' operator",
                Some("!".to_owned()),
                Some(index),
            ));
        };
        let replacement = format!("factorial({operand})");
        chars.splice(start..=index, replacement.chars());
    }
}

// ---------------------------------------------------------------------------
// String-literal defense in depth (Level 2)
// ---------------------------------------------------------------------------

/// Reject format fields that traverse attributes or indices inside string
/// literals, e.g. `f"{x.__class__}"`.
///
/// This is defense in depth: the expression AST has no attribute access, but
/// predicate text may contain strings whose format machinery does.
pub fn validate_string_literals(source: &str) -> Result<(), MathMindError> {
    let chars: Vec<char> = source.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\'' || ch == '"' {
            let quote = ch;
            index += 1;
            let mut literal = String::new();
            let mut escaped = false;
            while index < chars.len() {
                let current = chars[index];
                index += 1;
                if escaped {
                    literal.push(current);
                    escaped = false;
                } else if current == '\\' {
                    escaped = true;
                    literal.push(current);
                } else if current == quote {
                    break;
                } else {
                    literal.push(current);
                }
            }
            check_format_fields(&literal)?;
        } else {
            index += 1;
        }
    }
    Ok(())
}

fn check_format_fields(literal: &str) -> Result<(), MathMindError> {
    let mut rest = literal;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            break;
        };
        let field_expression = &after[..close];
        let field = field_expression
            .split(['!', ':'])
            .next()
            .unwrap_or("")
            .trim();
        if !field.is_empty() && (field.contains('.') || field.contains('[') || field.contains(']'))
        {
            return Err(MathMindError::sandbox_violation(format!(
                "Format field attribute/index traversal is not permitted: {{{field}}}"
            ))
            .with_detail("field", field.to_owned()));
        }
        rest = &after[close + 1..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn q(numer: i64, denom: i64) -> BigRational {
        BigRational::new(BigInt::from(numer), BigInt::from(denom))
    }

    fn parsed(source: &str) -> Expr {
        parse_expression(source).unwrap()
    }

    fn evaluated(source: &str) -> BigRational {
        parsed(source).evaluate().unwrap()
    }

    fn evaluate_at(expr: &Expr, bindings: &[(&str, i64)]) -> BigRational {
        let mut context = EvalContext::new();
        for &(name, value) in bindings {
            context = context.bind(name, BigRational::from_integer(BigInt::from(value)));
        }
        expr.evaluate_with(&context).unwrap()
    }

    fn assert_equivalent_at(left: &Expr, right: &Expr, bindings: &[(&str, i64)]) {
        assert_eq!(
            evaluate_at(left, bindings),
            evaluate_at(right, bindings),
            "{left} vs {right} at {bindings:?}"
        );
    }

    #[test]
    fn parses_precedence_and_associativity() {
        assert_eq!(evaluated("1 + 2 * 3"), q(7, 1));
        assert_eq!(evaluated("2^3^2"), q(512, 1));
        assert_eq!(evaluated("-2^2"), q(-4, 1));
        assert_eq!(evaluated("(-2)^2"), q(4, 1));
        assert_eq!(evaluated("2^-3"), q(1, 8));
        assert_eq!(evaluated("10 - 4 - 3"), q(3, 1));
        assert_eq!(evaluated("8 / 4 / 2"), q(1, 1));
        assert_eq!(evaluated("2 ** 3"), q(8, 1));
    }

    #[test]
    fn parses_implicit_multiplication() {
        assert_eq!(evaluated("2(3 + 4)"), q(14, 1));
        assert_eq!(evaluated("(1 + 2)(3 + 4)"), q(21, 1));
        let context = EvalContext::new().bind("x", q(5, 1));
        assert_eq!(parsed("2x").evaluate_with(&context).unwrap(), q(10, 1));
        assert_eq!(parsed("2 x + 1").evaluate_with(&context).unwrap(), q(11, 1));
    }

    #[test]
    fn parses_number_literals_exactly() {
        assert_eq!(evaluated("1.25"), q(5, 4));
        assert_eq!(evaluated(".5"), q(1, 2));
        assert_eq!(evaluated("1."), q(1, 1));
        assert_eq!(evaluated("1e3"), q(1000, 1));
        assert_eq!(evaluated("1.5e-2"), q(3, 200));
        assert_eq!(evaluated("2E2"), q(200, 1));
        assert_eq!(evaluated("0012"), q(12, 1));
    }

    #[test]
    fn parses_calls_and_unicode_identifiers() {
        assert_eq!(evaluated("max(1, 2, 3)"), q(3, 1));
        assert_eq!(evaluated("min(3, 1/2, 2)"), q(1, 2));
        let context = EvalContext::new().bind("α", q(1, 3)).bind("β", q(2, 3));
        assert_eq!(parsed("α + β").evaluate_with(&context).unwrap(), q(1, 1));
        assert_eq!("x + 1".parse::<Expr>().unwrap(), parsed("x + 1"));
    }

    #[test]
    fn postfix_factorial_parses() {
        assert_eq!(evaluated("5!"), q(120, 1));
        assert_eq!(evaluated("(2 + 1)!"), q(6, 1));
        assert_eq!(evaluated("3!!"), q(720, 1));
    }

    #[test]
    fn rejects_malformed_input() {
        for source in ["", "   ", "1 +", "(", "1 + 2)", "()", "2 + + * 3", "f(1,)"] {
            assert!(
                parse_expression(source).is_err(),
                "expected error for {source:?}"
            );
        }
        assert_eq!(
            parse_expression("").unwrap_err().error_code(),
            "UNSUPPORTED_NOTATION"
        );
    }

    #[test]
    fn rejects_unsupported_notation() {
        let err = parse_expression("∫ x dx").unwrap_err();
        assert_eq!(err.error_code(), "UNSUPPORTED_NOTATION");
        assert_eq!(err.detail("token"), Some(&json!("∫")));
        assert_eq!(err.detail("position"), Some(&json!(0)));
        assert!(parse_expression("x := 1").is_err());
        assert!(parse_expression("x = 1").is_err());
        assert!(parse_expression("a && b").is_err());
    }

    #[test]
    fn enforces_input_length_and_parse_depth() {
        let too_long = "1".repeat(MAX_INPUT_LENGTH + 1);
        assert_eq!(
            parse_expression(&too_long).unwrap_err().error_code(),
            "SANDBOX_VIOLATION"
        );
        let deep = format!("{}1{}", "(".repeat(300), ")".repeat(300));
        assert_eq!(
            parse_expression(&deep).unwrap_err().error_code(),
            "SANDBOX_VIOLATION"
        );
        assert_eq!(
            parse_expression("1e999999").unwrap_err().error_code(),
            "SANDBOX_VIOLATION"
        );
    }

    #[test]
    fn rejects_adjacent_numeric_literals() {
        // Two numeric tokens in a row are malformed "mixed number" input, not
        // implicit multiplication (W22-C-03).
        for source in ["2 3", "1.2.3", "1 1/2", "2 3 + 1"] {
            let err = parse_expression(source).unwrap_err();
            assert_eq!(err.error_code(), "UNSUPPORTED_NOTATION", "{source:?}");
            assert_eq!(err.detail("token"), Some(&json!("number")), "{source:?}");
        }
        // Implicit multiplication with non-number primaries still parses.
        assert_eq!(evaluated("2(3 + 4)"), q(14, 1));
        assert_eq!(evaluated("(2)(3)"), q(6, 1));
        let context = EvalContext::new().bind("x", q(5, 1));
        assert_eq!(parsed("2 x").evaluate_with(&context).unwrap(), q(10, 1));
    }

    #[test]
    fn rejects_number_literal_scale_overflow() {
        // `fraction_digits - exponent` must not overflow i64 (W22-C-04).
        for source in [
            ".1e-9223372036854775807",
            ".1e-9223372036854775808",
            "1e9223372036854775807",
        ] {
            let err = parse_expression(source).unwrap_err();
            assert_eq!(err.error_code(), "SANDBOX_VIOLATION", "{source:?}");
        }
        assert_eq!(evaluated("1.5e-2"), q(3, 200));
    }

    #[test]
    fn display_roundtrips_through_parser() {
        let sources = [
            "x + 1",
            "2 * (x + 1)",
            "x^2 + 3*x - 1/2",
            "sin(x + 1)",
            "max(1, 2, x)",
            "-(x + 1)",
            "(x + 1)^2",
            "1/(x + 1)",
            "2^x",
            "(2^x)^2",
            "2^(x^2)",
            "-x^2",
            "(-x)^2",
            "x - (y - z)",
        ];
        for source in sources {
            let expr = parsed(source);
            let rendered = expr.to_string();
            let reparsed = parsed(&rendered);
            assert_eq!(
                simplify(&expr),
                simplify(&reparsed),
                "roundtrip failed for {source:?} -> {rendered:?}"
            );
        }
    }

    #[test]
    fn counts_nodes_and_depth() {
        let expr = parsed("1 + 2 * 3");
        assert_eq!(expr.node_count(), 5);
        assert_eq!(expr.depth(), 3);
        assert_eq!(Expr::int(7).node_count(), 1);
        assert_eq!(Expr::int(7).depth(), 1);
    }

    #[test]
    fn splits_equations_on_a_single_top_level_equals() {
        assert_eq!(
            split_equation("x^2 + 1 = 0").unwrap(),
            ("x^2 + 1".to_owned(), Some("0".to_owned()))
        );
        assert_eq!(split_equation("x + 1").unwrap(), ("x + 1".to_owned(), None));
        assert!(split_equation("x = y = 1").is_err());
        assert!(split_equation("x == 1").is_err());
        assert!(split_equation("(x = 1)").is_err());
        assert!(split_equation("= 1").is_err());
        assert!(split_equation("x = ").is_err());
        assert!(split_equation("(x + 1").is_err());
        assert!(split_equation("x) + 1").is_err());
        assert!(split_equation("x := 1").is_err());
        // `=>` (and the other comparison forms) is not an equation separator
        // (W22-C-07).
        assert_eq!(
            split_equation("a => b").unwrap(),
            ("a => b".to_owned(), None)
        );
        assert_eq!(
            split_equation("a <= b").unwrap(),
            ("a <= b".to_owned(), None)
        );
        assert_eq!(
            split_equation("a >= b").unwrap(),
            ("a >= b".to_owned(), None)
        );
        assert_eq!(
            split_equation("a != b").unwrap(),
            ("a != b".to_owned(), None)
        );
    }

    #[test]
    fn rewrites_postfix_factorial_outside_strings() {
        assert_eq!(rewrite_postfix_factorial("n!").unwrap(), "factorial(n)");
        assert_eq!(
            rewrite_postfix_factorial("(a + b)!").unwrap(),
            "factorial((a + b))"
        );
        assert_eq!(
            rewrite_postfix_factorial("sin(x)!").unwrap(),
            "factorial(sin(x))"
        );
        assert_eq!(
            rewrite_postfix_factorial("x! + 1").unwrap(),
            "factorial(x) + 1"
        );
        assert_eq!(
            rewrite_postfix_factorial("3!!").unwrap(),
            "factorial(factorial(3))"
        );
    }

    #[test]
    fn leaves_bangs_in_strings_and_inequalities_alone() {
        assert_eq!(
            rewrite_postfix_factorial("f\"{x!r}\"").unwrap(),
            "f\"{x!r}\""
        );
        assert_eq!(rewrite_postfix_factorial("a != b").unwrap(), "a != b");
        assert_eq!(
            rewrite_postfix_factorial("f'{x!s}' + n!").unwrap(),
            "f'{x!s}' + factorial(n)"
        );
        assert_eq!(rewrite_postfix_factorial("'it\\'s!'").unwrap(), "'it\\'s!'");
    }

    #[test]
    fn rejects_malformed_postfix_factorial() {
        assert!(rewrite_postfix_factorial("!x").is_err());
        assert!(rewrite_postfix_factorial("(!)").is_err());
        assert!(rewrite_postfix_factorial("+ !").is_err());
    }

    #[test]
    fn rejects_format_field_traversal_in_string_literals() {
        assert!(validate_string_literals("f\"{x.__class__}\"").is_err());
        assert!(validate_string_literals("f\"{x[0]}\"").is_err());
        assert!(validate_string_literals("f\"{x!r}\"").is_ok());
        assert!(validate_string_literals("f\"{x:>10}\"").is_ok());
        assert!(validate_string_literals("plain text").is_ok());
    }

    #[test]
    fn evaluates_exactly_over_rationals() {
        assert_eq!(evaluated("1/3 + 1/6"), q(1, 2));
        assert_eq!(evaluated("(2/3)^3"), q(8, 27));
        assert_eq!(evaluated("2/4"), q(1, 2));
        assert_eq!(
            evaluated("10!"),
            BigRational::from_integer(BigInt::from(3_628_800))
        );
        assert_eq!(evaluated("binomial(10, 3)"), q(120, 1));
        assert_eq!(evaluated("comb(5, 0)"), q(1, 1));
        assert_eq!(evaluated("gcd(12, 18)"), q(6, 1));
        assert_eq!(evaluated("gcd(-12, 18)"), q(6, 1));
        assert_eq!(evaluated("lcm(4, 6)"), q(12, 1));
        assert_eq!(evaluated("mod(-5, 3)"), q(1, 1));
        assert_eq!(evaluated("Mod(5, -3)"), q(-1, 1));
        assert_eq!(evaluated("floor(-3/2)"), q(-2, 1));
        assert_eq!(evaluated("ceil(-3/2)"), q(-1, 1));
        assert_eq!(evaluated("abs(-7/3)"), q(7, 3));
        assert_eq!(evaluated("sign(-4)"), q(-1, 1));
        assert_eq!(evaluated("min(3, 1/2, 2)"), q(1, 2));
        assert_eq!(evaluated("max(3, 1/2, 2)"), q(3, 1));
        assert_eq!(evaluated("0^0"), q(1, 1));
    }

    #[test]
    fn evaluates_with_symbol_bindings() {
        let context = EvalContext::new().bind("x", q(3, 1)).bind("y", q(1, 2));
        assert_eq!(parsed("x^2 + y").evaluate_with(&context).unwrap(), q(19, 2));
        let mut context = EvalContext::new();
        assert_eq!(context.insert("x", q(2, 1)), None);
        assert_eq!(context.insert("x", q(4, 1)), Some(q(2, 1)));
        assert_eq!(context.get("x"), Some(&q(4, 1)));
    }

    #[test]
    fn evaluation_reports_unbound_symbols_and_domains() {
        let err = parsed("x + 1").evaluate().unwrap_err();
        assert_eq!(err.error_code(), "EVALUATION_ERROR");
        assert_eq!(err.detail("symbol"), Some(&json!("x")));
        assert!(parsed("1/0").evaluate().is_err());
        assert!(parsed("0^-1").evaluate().is_err());
        assert!(parsed("4^(1/2)").evaluate().is_err());
        assert!(parsed("sin(1)").evaluate().is_err());
        assert!(parsed("(-1)!").evaluate().is_err());
        assert!(parsed("2^2000").evaluate().is_err());
        assert!(parsed("10001!").evaluate().is_err());
        assert!(parsed("mod(1, 0)").evaluate().is_err());
        assert!(parsed("max()").evaluate().is_err());
    }

    #[test]
    fn bounds_power_results_before_evaluating() {
        for source in ["((2^1000)^1000)^1000", "(2^1000)^1000"] {
            let err = parsed(source).evaluate().unwrap_err();
            assert_eq!(err.error_code(), "SANDBOX_VIOLATION", "{source:?}");
            assert_eq!(err.detail("max_bits"), Some(&json!(MAX_POWER_RESULT_BITS)));
        }
        // simplify refuses to fold the oversized power instead of allocating it.
        let simplified = parsed("((2^1000)^1000)^1000").simplify();
        assert!(matches!(
            simplified,
            Expr::Binary {
                op: BinaryOp::Pow,
                ..
            }
        ));
        assert!(simplified.node_count() < 10);
        // Powers below the cap still evaluate and fold.
        assert!(parsed("2^1000").evaluate().is_ok());
        assert!(matches!(parsed("2^1000").simplify(), Expr::Number(_)));
        assert_eq!(evaluated("(2^10)^10"), parsed("2^100").evaluate().unwrap());
    }

    #[test]
    fn simplifies_identities_and_constants() {
        assert_eq!(parsed("x + 0").simplify(), parsed("x"));
        assert_eq!(parsed("0 + x").simplify(), parsed("x"));
        assert_eq!(parsed("x * 1").simplify(), parsed("x"));
        assert_eq!(parsed("1 * x").simplify(), parsed("x"));
        assert_eq!(parsed("x * 0").simplify(), Expr::int(0));
        assert_eq!(parsed("--x").simplify(), parsed("x"));
        assert_eq!(parsed("(x + 1) - (x + 1)").simplify(), Expr::int(0));
        // `u / u = 1` needs `u != 0`: `x / x` is undefined at `x = 0`, so it
        // must not be cancelled unconditionally (W20-17 / W22-C-02).
        assert_eq!(parsed("x / x").simplify(), parsed("x / x"));
        assert_eq!(
            parsed("(x + 1) / (x + 1)").simplify(),
            parsed("(x + 1) / (x + 1)")
        );
        // Known non-zero constants may still cancel.
        assert_eq!(parsed("3 / 3").simplify(), Expr::int(1));
        assert_eq!(parsed("0 / 0").simplify(), parsed("0 / 0"));
        assert_eq!(parsed("x^0").simplify(), Expr::int(1));
        assert_eq!(parsed("x^1").simplify(), parsed("x"));
        assert_eq!(parsed("2^10").simplify(), Expr::int(1024));
        assert_eq!(parsed("1/2 + 1/3").simplify(), Expr::rational(5, 6));
        assert_eq!(parsed("abs(-3)").simplify(), Expr::int(3));
        assert_eq!(parsed("factorial(5)").simplify(), Expr::int(120));
        assert_eq!(parsed("gcd(12, 18)").simplify(), Expr::int(6));
        assert_eq!(parsed("max(3, 1/2, 2)").simplify(), Expr::int(3));
    }

    #[test]
    fn conditional_simplification_cancels_with_non_zero_assumptions() {
        // The conservative simplifier still refuses to cancel `x / x` ...
        assert_eq!(parsed("x / x").simplify(), parsed("x / x"));

        // ... while the conditional one cancels and records why it may.
        let result = parsed("x / x").simplify_with_conditions();
        assert_eq!(result.expr, Expr::int(1));
        assert_eq!(
            result.conditions,
            vec![SimplifyCondition::NonZero(parsed("x"))]
        );
        assert!(!result.is_unconditional());

        // The condition is exactly what makes the rewrite sound: the input
        // is undefined at x = 0, the simplified form is not.
        let original = parsed("x / x");
        let at_zero = EvalContext::new().bind("x", q(0, 1));
        assert!(original.evaluate_with(&at_zero).is_err());
        assert_eq!(result.expr.evaluate_with(&at_zero).unwrap(), q(1, 1));
        for x in [-3, 2, 7] {
            assert_equivalent_at(&original, &result.expr, &[("x", x)]);
        }

        // Compound quotients record one condition per distinct factor.
        let compound = parsed("(x + 1) / (x + 1) + y / y").simplify_with_conditions();
        assert_eq!(compound.expr, Expr::int(2));
        assert_eq!(compound.conditions.len(), 2);
        assert!(
            compound
                .conditions
                .contains(&SimplifyCondition::NonZero(parsed("x + 1")))
        );
        assert!(
            compound
                .conditions
                .contains(&SimplifyCondition::NonZero(parsed("y")))
        );

        // Repeated assumptions are deduplicated.
        let duplicate = parsed("x / x + x / x").simplify_with_conditions();
        assert_eq!(duplicate.expr, Expr::int(2));
        assert_eq!(duplicate.conditions.len(), 1);

        // Conditions inside subexpressions survive an outer rewrite.
        let nested = parsed("0 * (x / x)").simplify_with_conditions();
        assert_eq!(nested.expr, Expr::int(0));
        assert_eq!(
            nested.conditions,
            vec![SimplifyCondition::NonZero(parsed("x"))]
        );

        // A product quotient needs the whole product to be non-zero.
        let product = parsed("(x * y) / (x * y)").simplify_with_conditions();
        assert_eq!(product.expr, Expr::int(1));
        assert_eq!(
            product.conditions,
            vec![SimplifyCondition::NonZero(parsed("x * y"))]
        );
    }

    #[test]
    fn conditional_simplification_keeps_unconditional_cases_unconditional() {
        // Known non-zero constants need no assumption.
        let literal = parsed("3 / 3").simplify_with_conditions();
        assert_eq!(literal.expr, Expr::int(1));
        assert!(literal.is_unconditional());

        // `0 / 0` is not cancelled: its would-be condition is unsatisfiable.
        let zero = parsed("0 / 0").simplify_with_conditions();
        assert_eq!(zero.expr, parsed("0 / 0"));
        assert!(zero.is_unconditional());

        // Ordinary unconditional rewrites still apply.
        assert_eq!(parsed("x + 0").simplify_with_conditions().expr, parsed("x"));
        assert_eq!(parsed("--x").simplify_with_conditions().expr, parsed("x"));
    }

    #[test]
    fn simplify_condition_display_and_accessor() {
        let condition = SimplifyCondition::NonZero(parsed("x + 1"));
        assert_eq!(condition.to_string(), "x + 1 != 0");
        assert_eq!(condition.expr(), &parsed("x + 1"));
    }

    #[test]
    fn expands_products_and_small_powers() {
        let expanded = parsed("(x + 1)^2").expand();
        for x in [-3, 0, 2, 5] {
            assert_equivalent_at(&expanded, &parsed("x^2 + 2x + 1"), &[("x", x)]);
        }
        let expanded = parsed("(x + 1)(x - 1)").expand();
        for x in [-3, 0, 2, 5] {
            assert_equivalent_at(&expanded, &parsed("x^2 - 1"), &[("x", x)]);
        }
        let expanded = parsed("(a + b)^3").expand();
        for (a, b) in [(-2, 3), (0, 0), (1, 2)] {
            assert_equivalent_at(
                &expanded,
                &parsed("a^3 + 3*a^2*b + 3*a*b^2 + b^3"),
                &[("a", a), ("b", b)],
            );
        }
        assert!(matches!(
            parsed("(x + 1)^(1/2)").expand(),
            Expr::Binary {
                op: BinaryOp::Pow,
                ..
            }
        ));
    }

    #[test]
    fn expansion_respects_node_budget() {
        let source = parsed("(a + b + c + d)^12");
        let bounded = source.expand_with_budget(64);
        assert!(bounded.node_count() <= 100 * 64 + source.node_count());
        // A partial expansion is still mathematically equivalent.
        for (a, b, c, d) in [(1, 2, 0, -1), (-3, 1, 2, 0)] {
            assert_equivalent_at(&bounded, &source, &[("a", a), ("b", b), ("c", c), ("d", d)]);
        }
        // A zero budget leaves the expression untouched.
        assert_eq!(source.expand_with_budget(0), source);
        // Small inputs still expand exactly under the default budget.
        let small = parsed("(x + 1)^2").expand();
        assert!(small.node_count() < MAX_EXPAND_NODES);
    }

    #[test]
    fn differentiates_polynomials() {
        assert_eq!(
            differentiate(&parsed("x^3 + 2x"), "x").unwrap(),
            parsed("3x^2 + 2")
        );
        assert_eq!(differentiate(&parsed("x^2"), "x").unwrap(), parsed("2x"));
        assert_eq!(differentiate(&parsed("5"), "x").unwrap(), Expr::int(0));
        assert_eq!(differentiate(&parsed("y"), "x").unwrap(), Expr::int(0));
    }

    #[test]
    fn differentiates_elementary_functions() {
        assert_eq!(
            differentiate(&parsed("sin(x)"), "x").unwrap(),
            parsed("cos(x)")
        );
        assert_eq!(
            differentiate(&parsed("cos(x)"), "x").unwrap(),
            parsed("-sin(x)")
        );
        assert_eq!(
            differentiate(&parsed("exp(x)"), "x").unwrap(),
            parsed("exp(x)")
        );
        assert_eq!(
            differentiate(&parsed("log(x)"), "x").unwrap(),
            parsed("1/x")
        );
        let derivative = differentiate(&parsed("sin(x^2)"), "x").unwrap();
        assert_eq!(
            derivative.fingerprint_in_domain("derivative"),
            differentiate(&parsed("sin(x^2)"), "x")
                .unwrap()
                .fingerprint_in_domain("derivative")
        );
    }

    #[test]
    fn differentiates_by_chain_and_quotient_rules() {
        let derivative = differentiate(&parsed("(x^2 + 1)^3"), "x").unwrap();
        for x in [-2, 0, 3] {
            assert_equivalent_at(&derivative, &parsed("6*x*(x^2 + 1)^2"), &[("x", x)]);
        }
        let derivative = differentiate(&parsed("1/x"), "x").unwrap();
        for x in [-2, 3] {
            assert_equivalent_at(&derivative, &parsed("-1/x^2"), &[("x", x)]);
        }
        assert!(differentiate(&parsed("x^y"), "x").is_ok());
        assert_eq!(
            differentiate(&parsed("factorial(x)"), "x")
                .unwrap_err()
                .error_code(),
            "EVALUATION_ERROR"
        );
    }

    #[test]
    fn differentiation_respects_node_budget() {
        // The quotient rule duplicates its operands, so this nested quotient
        // grows exponentially without a budget (W22-C-01).
        let mut source = "x + 1".to_owned();
        for _ in 0..200 {
            source = format!("({source}) / (x + 2)");
        }
        let expr = parsed(&source);
        let err = differentiate(&expr, "x").unwrap_err();
        assert_eq!(err.error_code(), "SANDBOX_VIOLATION");
        assert!(err.detail("max_nodes").is_some());
        // An explicit tiny budget fails fast even for a small expression.
        assert_eq!(
            differentiate_with_budget(&parsed("x^3 + 2x"), "x", 0)
                .unwrap_err()
                .error_code(),
            "SANDBOX_VIOLATION"
        );
        // Ordinary expressions stay well within the default budget.
        assert_eq!(differentiate(&parsed("x^2"), "x").unwrap(), parsed("2x"));
    }

    #[test]
    fn fingerprints_are_stable_and_discriminating() {
        let expr = parsed("x + 1");
        let fingerprint = expr.fingerprint();
        assert_eq!(fingerprint.len(), 64);
        assert!(fingerprint.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_eq!(fingerprint, parsed("x + 1").fingerprint());
        assert_eq!(
            structural_fingerprint(&Expr::rational(1, 2)),
            structural_fingerprint(&Expr::rational(2, 4))
        );
        assert_ne!(parsed("x + 1").fingerprint(), parsed("x + 2").fingerprint());
        assert_ne!(parsed("x + y").fingerprint(), parsed("y + x").fingerprint());
        assert_ne!(
            parsed("x + 1").fingerprint_in_domain("algebra"),
            parsed("x + 1").fingerprint_in_domain("graph")
        );
        assert_eq!(
            parsed("x + 1").fingerprint_in_domain(" Algebra "),
            parsed("x + 1").fingerprint_in_domain("algebra")
        );
    }

    #[test]
    fn enforces_ast_limits() {
        assert!(validate_level1(&parsed("2^1000")).is_ok());
        assert_eq!(
            validate_level1(&parsed("2^1001")).unwrap_err().error_code(),
            "SANDBOX_VIOLATION"
        );
        assert!(validate_level2(&parsed("2^64")).is_ok());
        assert!(validate_level2(&parsed("2^65")).is_err());

        let deep = parsed(&format!("{}1", "-".repeat(25)));
        assert!(validate_level1(&deep).is_ok());
        assert!(validate_level2(&deep).is_err());

        let wide = parsed(&format!("max({})", vec!["1"; 130].join(", ")));
        assert_eq!(wide.node_count(), 131);
        assert!(validate_level1(&wide).is_ok());
        assert!(validate_level2(&wide).is_err());

        let err = validate_ast(&wide, SandboxLimits::LEVEL2).unwrap_err();
        assert_eq!(err.detail("max_nodes"), Some(&json!(128)));
    }

    #[test]
    fn enforces_identifier_and_function_policies() {
        assert!(parse_sandboxed("eval + 1", SandboxLevel::Level1).is_err());
        assert!(parse_sandboxed("_hidden + 1", SandboxLevel::Level1).is_err());
        assert!(parse_sandboxed("a__b + 1", SandboxLevel::Level1).is_err());
        assert!(parse_sandboxed("fibonacci(10)", SandboxLevel::Level1).is_ok());
        let err = parse_sandboxed("fibonacci(10)", SandboxLevel::Level2).unwrap_err();
        assert_eq!(err.error_code(), "UNSUPPORTED_NOTATION");
        assert!(parse_sandboxed("max(1, 2)", SandboxLevel::Level2).is_ok());
        assert!(parse_sandboxed("pow(2, 65)", SandboxLevel::Level2).is_err());
        assert!(parse_sandboxed("pow(2, 64)", SandboxLevel::Level2).is_ok());
        assert_eq!(SandboxLevel::Level1.name(), "level1");
        assert_eq!(SandboxLevel::Level2.limits(), SandboxLimits::LEVEL2);
    }

    #[test]
    fn parse_bounded_applies_level1_limits() {
        assert!(parse_bounded("2^1000").is_ok());
        assert_eq!(
            parse_bounded("2^1001").unwrap_err().error_code(),
            "SANDBOX_VIOLATION"
        );
        let deep = format!("{}1", "-".repeat(33));
        assert_eq!(
            parse_bounded(&deep).unwrap_err().error_code(),
            "SANDBOX_VIOLATION"
        );
        assert!(parse_bounded("eval + 1").is_err());
        assert!(parse_bounded("x + 1").is_ok());
    }

    #[test]
    fn parse_sandboxed_applies_factorial_rewrite() {
        assert_eq!(
            parse_sandboxed("n!", SandboxLevel::Level1).unwrap(),
            Expr::call("factorial", vec![Expr::symbol("n")])
        );
        assert!(matches!(
            parse_sandboxed("(n + 1)!", SandboxLevel::Level1).unwrap(),
            Expr::Call { .. }
        ));
    }
}
