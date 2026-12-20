//! Module A: mathematical structure analysis.
//!
//! Parses inputs across the eight supported domains (`expression`,
//! `equation`, `sequence`, `recurrence`, `matrix`, `graph`, `set_relation`,
//! `combinatorics`) without any LLM call, then builds:
//!
//! - an AST tree and a deduplicated subexpression dependency DAG,
//! - an operation histogram, free-variable list, and SHA-256 structural
//!   fingerprint,
//! - exact variable-symmetry generators,
//! - guarded symbolic equivalence verdicts ([`check_symbolic_equivalence`]).
//!
//! Equivalence is never over-claimed: `CANDIDATE` requires an exact
//! simplification to zero, `REFUTED` requires a concrete counterexample or a
//! non-zero constant residual, and a non-constant residual is `INCONCLUSIVE`
//! because a non-zero normal form is not a proof of non-equivalence.

use std::collections::{BTreeMap, BTreeSet};

use mathmind_core::MathMindError;
use mathmind_core::VerificationStatus;
use mathmind_core::expr::{
    BinaryOp, Expr, UnaryOp, parse_expression, split_equation, structural_signature,
};
use mathmind_core::schemas::{
    AnalyzeDomain, AnalyzeStructureInput, CandidateResult, EvidenceItem, JsonMap,
    SuggestedOperation,
};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::Zero;
use serde_json::{Value, json};

use crate::graph::Graph;
use crate::linalg::Matrix;
use crate::polynomial::Poly;
use crate::support::{
    candidate_id, eval_at, expr_symbols, feature_vector, json_label, normalize_whitespace,
    recurrence_calls, structural_fingerprint, substitute_symbols,
};

/// Canonical names of the eight supported domains.
pub const SUPPORTED_DOMAINS: [&str; 8] = [
    "expression",
    "equation",
    "sequence",
    "recurrence",
    "matrix",
    "graph",
    "set_relation",
    "combinatorics",
];

/// Deterministic structural classification of an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureDomain {
    /// A bare expression.
    Expression,
    /// An equation with two sides.
    Equation,
    /// A finite sequence.
    Sequence,
    /// A recurrence relation.
    Recurrence,
    /// A matrix.
    Matrix,
    /// A graph.
    Graph,
    /// A set-theoretic relation.
    SetRelation,
    /// A combinatorial expression.
    Combinatorics,
}

impl StructureDomain {
    /// Every supported domain.
    pub const ALL: [Self; 8] = [
        Self::Expression,
        Self::Equation,
        Self::Sequence,
        Self::Recurrence,
        Self::Matrix,
        Self::Graph,
        Self::SetRelation,
        Self::Combinatorics,
    ];

    /// Canonical snake-case name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Expression => "expression",
            Self::Equation => "equation",
            Self::Sequence => "sequence",
            Self::Recurrence => "recurrence",
            Self::Matrix => "matrix",
            Self::Graph => "graph",
            Self::SetRelation => "set_relation",
            Self::Combinatorics => "combinatorics",
        }
    }

    /// Parse a canonical name.
    pub fn parse_name(name: &str) -> Result<Self, MathMindError> {
        let normalized = name.trim().to_lowercase();
        Self::ALL
            .into_iter()
            .find(|domain| domain.as_str() == normalized)
            .ok_or_else(|| {
                MathMindError::unsupported_notation(format!(
                    "Unsupported domain {name:?}; expected one of {SUPPORTED_DOMAINS:?}"
                ))
                .with_detail("token", name.to_owned())
            })
    }

    /// Whether this domain carries a symbolic expression for comparison.
    pub const fn is_symbolic(self) -> bool {
        matches!(
            self,
            Self::Expression | Self::Equation | Self::Combinatorics
        )
    }
}

/// Serializable AST node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ASTNode {
    /// Stable node identifier.
    pub id: String,
    /// Operation label.
    pub op: String,
    /// Pretty-printed subexpression.
    pub value: String,
    /// Children in source order.
    pub children: Vec<ASTNode>,
}

/// Node of the deduplicated subexpression DAG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DagNode {
    /// Stable identifier.
    pub id: String,
    /// Operation label.
    pub op: String,
    /// Pretty-printed subexpression.
    pub expr: String,
    /// Height of the node in the DAG.
    pub depth: usize,
}

/// Typed edge of the dependency DAG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DagEdge {
    /// Parent node id.
    pub from: String,
    /// Child node id.
    pub to: String,
    /// Relation label.
    pub relation: String,
}

/// Deduplicated subexpression dependency DAG.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DependencyDag {
    /// Nodes in discovery order.
    pub nodes: Vec<DagNode>,
    /// Typed edges.
    pub edges: Vec<DagEdge>,
}

/// Parsed mathematical object retained for downstream engines.
#[derive(Clone, Debug, PartialEq)]
pub enum ParsedStructure {
    /// A single expression.
    Expr(Expr),
    /// An equation (right side optional when no `=` was present).
    Equation {
        /// Left side.
        lhs: Expr,
        /// Right side.
        rhs: Option<Expr>,
    },
    /// A finite sequence.
    Sequence(Vec<Expr>),
    /// A recurrence relation.
    Recurrence {
        /// Left side.
        lhs: Expr,
        /// Right side.
        rhs: Option<Expr>,
        /// Coefficient list when supplied structurally.
        coefficients: Option<Vec<Expr>>,
        /// Initial conditions as supplied.
        initial_conditions: JsonMap,
    },
    /// A matrix with exact expression entries.
    Matrix(Vec<Vec<Expr>>),
    /// A graph.
    Graph(Graph),
    /// A finite set relation.
    SetRelation {
        /// Carrier set labels.
        elements: Vec<String>,
        /// Relation pairs.
        pairs: Vec<(String, String)>,
    },
}

/// Unified Module A output.
#[derive(Clone, Debug, PartialEq)]
pub struct StructureResult {
    /// Resolved domain name.
    pub domain: String,
    /// Canonical form of the input.
    pub canonical_form: String,
    /// SHA-256 structural fingerprint.
    pub structural_fingerprint: String,
    /// AST tree.
    pub ast_tree: ASTNode,
    /// Subexpression dependency DAG.
    pub dependency_dag: DependencyDag,
    /// Operation histogram.
    pub operation_histogram: BTreeMap<String, usize>,
    /// Free variables, sorted.
    pub variables: Vec<String>,
    /// Variable permutation generators leaving the expression invariant.
    pub symmetry_group_generators: Vec<BTreeMap<String, String>>,
    /// Sparse structural feature vector.
    pub feature_vector: BTreeMap<String, f64>,
    /// Normalized AST tokens.
    pub ast_tokens: Vec<String>,
    /// Candidate results.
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
    /// Domain-specific metadata.
    pub metadata: BTreeMap<String, Value>,
    /// Parsed object for downstream engines.
    pub parsed: ParsedStructure,
}

// ---------------------------------------------------------------------------
// Combinatorics notation rewriting
// ---------------------------------------------------------------------------

fn split_top_level_args(arguments: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth: i64 = 0;
    let mut start = 0;
    for (index, ch) in arguments.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(arguments[start..index].trim().to_owned());
                start = index + 1;
            }
            _ => {}
        }
    }
    let tail = arguments[start..].trim();
    if !tail.is_empty() {
        parts.push(tail.to_owned());
    }
    parts
}

/// Rewrite `C(n, k)` to `binomial(n, k)` and `P(n, k)` to a factorial ratio.
pub fn rewrite_combinatorics_notation(text: &str) -> Result<String, MathMindError> {
    let mut out = text.to_owned();
    let mut search_from = 0;
    loop {
        let chars: Vec<char> = out.chars().collect();
        let mut found: Option<(usize, char, usize)> = None;
        let mut index = search_from.min(chars.len());
        while index < chars.len() {
            let ch = chars[index];
            if (ch == 'C' || ch == 'P')
                && (index == 0 || !(chars[index - 1].is_alphanumeric() || chars[index - 1] == '_'))
            {
                let mut cursor = index + 1;
                while cursor < chars.len() && chars[cursor].is_whitespace() {
                    cursor += 1;
                }
                if cursor < chars.len() && chars[cursor] == '(' {
                    found = Some((index, ch, cursor));
                    break;
                }
            }
            index += 1;
        }
        let Some((start, function, open)) = found else {
            return Ok(out);
        };
        let mut depth: i64 = 0;
        let mut close = None;
        for (position, ch) in chars.iter().enumerate().skip(open) {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(position);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else {
            return Err(MathMindError::unsupported_notation_at(
                format!("Unclosed parenthesis in combinatorics call {function}(...)"),
                Some(function.to_string()),
                Some(start),
            ));
        };
        let inner: String = chars[open + 1..close].iter().collect();
        let arguments = split_top_level_args(&inner);
        if arguments.len() != 2 {
            if function == 'C' {
                return Err(MathMindError::unsupported_notation_at(
                    "Combinatorial C(n, k) requires exactly 2 arguments",
                    Some("C".to_owned()),
                    Some(start),
                ));
            }
            search_from = close + 1;
            continue;
        }
        let replacement = if function == 'C' {
            format!("binomial({}, {})", arguments[0], arguments[1])
        } else {
            format!(
                "(factorial({}) / factorial(({}) - ({})))",
                arguments[0], arguments[0], arguments[1]
            )
        };
        let prefix: String = chars[..start].iter().collect();
        let suffix: String = chars[close + 1..].iter().collect();
        out = format!("{prefix}{replacement}{suffix}");
        search_from = prefix.chars().count() + replacement.chars().count();
    }
}

fn has_combinatorics_marker(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '!' && chars.get(index + 1) != Some(&'=') {
            return true;
        }
        if (chars[index] == 'C' || chars[index] == 'P')
            && (index == 0 || !(chars[index - 1].is_alphanumeric() || chars[index - 1] == '_'))
        {
            let mut cursor = index + 1;
            while cursor < chars.len() && chars[cursor].is_whitespace() {
                cursor += 1;
            }
            if cursor < chars.len() && chars[cursor] == '(' {
                return true;
            }
        }
        index += 1;
    }
    for name in ["factorial", "binomial", "comb", "perm"] {
        if let Some(position) = text.find(name) {
            let after = text[position + name.len()..].trim_start();
            if after.starts_with('(') {
                return true;
            }
        }
    }
    false
}

/// Split a bracketed list into its top-level element strings.
///
/// Unlike JSON this accepts arbitrary mathematical element text such as
/// `2/3` or `x + 1`; nested brackets stay attached to their element.
fn try_parse_bracket_elements(text: &str) -> Option<Vec<String>> {
    let trimmed = text.trim();
    if !(trimmed.starts_with('[') && trimmed.ends_with(']')) {
        return None;
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    let mut parts = Vec::new();
    let mut depth: i64 = 0;
    let mut start = 0;
    for (index, ch) in inner.char_indices() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(inner[start..index].trim().to_owned());
                start = index + 1;
            }
            _ => {}
        }
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        parts.push(tail.to_owned());
    }
    Some(parts)
}

fn looks_like_recurrence(expression: &str, payload: &JsonMap) -> bool {
    let calls = recurrence_calls(expression);
    let mut grouped: BTreeMap<(String, String), BTreeSet<i64>> = BTreeMap::new();
    for call in calls {
        grouped
            .entry((call.func, call.index_var))
            .or_default()
            .insert(call.offset);
    }
    if grouped.is_empty() {
        return false;
    }
    if grouped.values().any(|offsets| offsets.len() >= 2) {
        return true;
    }
    payload
        .get("initial_conditions")
        .is_some_and(|value| !value.is_null())
}

/// Detect the mathematical domain of an input deterministically.
pub fn detect_domain(
    expression: Option<&str>,
    payload: Option<&JsonMap>,
) -> Result<StructureDomain, MathMindError> {
    static EMPTY: BTreeMap<String, Value> = BTreeMap::new();
    let data = payload.unwrap_or(&EMPTY);
    if data.contains_key("matrix") {
        return Ok(StructureDomain::Matrix);
    }
    if ["edges", "adjacency", "adjacency_matrix"]
        .iter()
        .any(|key| data.contains_key(*key))
    {
        return Ok(StructureDomain::Graph);
    }
    if ["elements", "pairs", "relation"]
        .iter()
        .any(|key| data.contains_key(*key))
    {
        return Ok(StructureDomain::SetRelation);
    }
    if data.contains_key("coefficients") || data.contains_key("recurrence") {
        return Ok(StructureDomain::Recurrence);
    }
    if data.contains_key("sequence") {
        return Ok(StructureDomain::Sequence);
    }
    if let Some(text) = expression.filter(|text| !text.trim().is_empty()) {
        if let Some(elements) = try_parse_bracket_elements(text) {
            if !elements.is_empty()
                && elements
                    .iter()
                    .all(|element| element.starts_with('[') && element.ends_with(']'))
            {
                return Ok(StructureDomain::Matrix);
            }
            return Ok(StructureDomain::Sequence);
        }
        let (lhs, rhs) = split_equation(text)?;
        if rhs.is_some() {
            if looks_like_recurrence(text, data) {
                return Ok(StructureDomain::Recurrence);
            }
            return Ok(StructureDomain::Equation);
        }
        if has_combinatorics_marker(&lhs) {
            return Ok(StructureDomain::Combinatorics);
        }
        return Ok(StructureDomain::Expression);
    }
    Err(MathMindError::unsupported_notation(
        "No mathematical expression or structured payload provided",
    ))
}

fn resolve_domain(
    domain: AnalyzeDomain,
    expression: Option<&str>,
    payload: &JsonMap,
) -> Result<StructureDomain, MathMindError> {
    match domain {
        AnalyzeDomain::Auto => detect_domain(expression, Some(payload)),
        AnalyzeDomain::Expression => Ok(StructureDomain::Expression),
        AnalyzeDomain::Equation => Ok(StructureDomain::Equation),
        AnalyzeDomain::Sequence => Ok(StructureDomain::Sequence),
        AnalyzeDomain::Recurrence => Ok(StructureDomain::Recurrence),
        AnalyzeDomain::Matrix => Ok(StructureDomain::Matrix),
        AnalyzeDomain::Graph => Ok(StructureDomain::Graph),
        AnalyzeDomain::SetRelation => Ok(StructureDomain::SetRelation),
        AnalyzeDomain::Combinatorics => Ok(StructureDomain::Combinatorics),
    }
}

// ---------------------------------------------------------------------------
// AST, DAG, histogram
// ---------------------------------------------------------------------------

/// Build the serializable AST of an expression.
pub fn ast_tree(expr: &Expr) -> ASTNode {
    let mut counter = 0usize;
    build_ast(expr, &mut counter)
}

fn build_ast(expr: &Expr, counter: &mut usize) -> ASTNode {
    let id = format!("n_{}", *counter);
    *counter += 1;
    let (op, children): (String, Vec<ASTNode>) = match expr {
        Expr::Number(_) => ("Number".to_owned(), Vec::new()),
        Expr::Symbol(_) => ("Symbol".to_owned(), Vec::new()),
        Expr::Unary { op, operand } => (
            match op {
                UnaryOp::Neg => "Neg".to_owned(),
                UnaryOp::Pos => "Pos".to_owned(),
            },
            vec![build_ast(operand, counter)],
        ),
        Expr::Binary { op, lhs, rhs } => (
            match op {
                BinaryOp::Add => "Add",
                BinaryOp::Sub => "Sub",
                BinaryOp::Mul => "Mul",
                BinaryOp::Div => "Div",
                BinaryOp::Pow => "Pow",
            }
            .to_owned(),
            vec![build_ast(lhs, counter), build_ast(rhs, counter)],
        ),
        Expr::Call { name, args } => (
            format!("Call:{name}"),
            args.iter().map(|arg| build_ast(arg, counter)).collect(),
        ),
    };
    ASTNode {
        id,
        op,
        value: expr.to_string(),
        children,
    }
}

/// Build the deduplicated subexpression dependency DAG.
pub fn dependency_dag(expr: &Expr) -> DependencyDag {
    let mut dag = DependencyDag::default();
    let mut seen: BTreeMap<String, (String, usize)> = BTreeMap::new();
    walk_dag(expr, &mut dag, &mut seen);
    dag
}

fn walk_dag(
    expr: &Expr,
    dag: &mut DependencyDag,
    seen: &mut BTreeMap<String, (String, usize)>,
) -> (String, usize) {
    let key = structural_signature(expr);
    if let Some((id, depth)) = seen.get(&key) {
        return (id.clone(), *depth);
    }
    let mut child_ids = Vec::new();
    let mut max_child_depth = 0;
    match expr {
        Expr::Number(_) | Expr::Symbol(_) => {}
        Expr::Unary { operand, .. } => {
            let (id, depth) = walk_dag(operand, dag, seen);
            child_ids.push(id);
            max_child_depth = max_child_depth.max(depth);
        }
        Expr::Binary { lhs, rhs, .. } => {
            for child in [lhs, rhs] {
                let (id, depth) = walk_dag(child, dag, seen);
                child_ids.push(id);
                max_child_depth = max_child_depth.max(depth);
            }
        }
        Expr::Call { args, .. } => {
            for arg in args {
                let (id, depth) = walk_dag(arg, dag, seen);
                child_ids.push(id);
                max_child_depth = max_child_depth.max(depth);
            }
        }
    }
    let node_id = format!("dag_{}", dag.nodes.len());
    let depth = max_child_depth + 1;
    dag.nodes.push(DagNode {
        id: node_id.clone(),
        op: operation_name(expr),
        expr: expr.to_string(),
        depth,
    });
    for child in child_ids {
        if !dag
            .edges
            .iter()
            .any(|edge| edge.from == node_id && edge.to == child)
        {
            dag.edges.push(DagEdge {
                from: node_id.clone(),
                to: child,
                relation: "DEPENDS_ON".to_owned(),
            });
        }
    }
    seen.insert(key, (node_id.clone(), depth));
    (node_id, depth)
}

fn operation_name(expr: &Expr) -> String {
    match expr {
        Expr::Number(_) => "Number".to_owned(),
        Expr::Symbol(_) => "Symbol".to_owned(),
        Expr::Unary { op, .. } => match op {
            UnaryOp::Neg => "Neg".to_owned(),
            UnaryOp::Pos => "Pos".to_owned(),
        },
        Expr::Binary { op, .. } => match op {
            BinaryOp::Add => "Add",
            BinaryOp::Sub => "Sub",
            BinaryOp::Mul => "Mul",
            BinaryOp::Div => "Div",
            BinaryOp::Pow => "Pow",
        }
        .to_owned(),
        Expr::Call { name, .. } => name.clone(),
    }
}

/// Count operations of an expression, excluding numeric and symbol leaves.
pub fn operation_histogram(expr: &Expr) -> BTreeMap<String, usize> {
    let mut histogram = BTreeMap::new();
    visit_histogram(expr, &mut histogram);
    histogram
}

fn visit_histogram(expr: &Expr, histogram: &mut BTreeMap<String, usize>) {
    match expr {
        Expr::Number(_) | Expr::Symbol(_) => {}
        Expr::Unary { operand, .. } => {
            *histogram.entry("Unary".to_owned()).or_insert(0) += 1;
            visit_histogram(operand, histogram);
        }
        Expr::Binary { op, lhs, rhs } => {
            let name = match op {
                BinaryOp::Add => "Add",
                BinaryOp::Sub => "Sub",
                BinaryOp::Mul => "Mul",
                BinaryOp::Div => "Div",
                BinaryOp::Pow => "Pow",
            };
            *histogram.entry(name.to_owned()).or_insert(0) += 1;
            visit_histogram(lhs, histogram);
            visit_histogram(rhs, histogram);
        }
        Expr::Call { name, args } => {
            *histogram.entry(name.clone()).or_insert(0) += 1;
            for arg in args {
                visit_histogram(arg, histogram);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Canonical forms and symmetries
// ---------------------------------------------------------------------------

/// Deterministic canonical form of a symbolic expression.
///
/// Polynomial expressions are normalized with exact sparse arithmetic;
/// anything else falls back to bounded expansion plus local simplification.
pub fn canonical_expression(expr: &Expr) -> String {
    if let Some(poly) = Poly::from_expr_auto(expr) {
        return poly.to_canonical_string();
    }
    if expr.node_count() <= 128 {
        let expanded = expr.expand();
        if expanded.node_count() <= 1024 {
            return normalize_whitespace(&expanded.simplify().to_string());
        }
    }
    normalize_whitespace(&expr.simplify().to_string())
}

fn expression_is_zero(expr: &Expr) -> bool {
    match expr {
        Expr::Number(value) => value.is_zero(),
        _ => Poly::from_expr_auto(expr).is_some_and(|poly| poly.is_zero()),
    }
}

fn rational_points(symbols: &[String]) -> BTreeMap<String, BigRational> {
    const TEST_VALUES: [(i64, i64); 8] = [
        (2, 1),
        (3, 1),
        (5, 1),
        (7, 1),
        (11, 3),
        (-3, 2),
        (13, 5),
        (-5, 7),
    ];
    symbols
        .iter()
        .enumerate()
        .map(|(index, symbol)| {
            let (numerator, denominator) = TEST_VALUES[index % TEST_VALUES.len()];
            (
                symbol.clone(),
                BigRational::new(
                    BigInt::from(numerator + index as i64),
                    BigInt::from(denominator),
                ),
            )
        })
        .collect()
}

fn permutation_is_invariant(expr: &Expr, mapping: &BTreeMap<String, String>) -> bool {
    let substituted: BTreeMap<String, Expr> = mapping
        .iter()
        .map(|(from, to)| (from.clone(), Expr::symbol(to.clone())))
        .collect();
    let permuted = substitute_symbols(expr, &substituted);
    if let (Some(original), Some(permuted_poly)) =
        (Poly::from_expr_auto(expr), Poly::from_expr_auto(&permuted))
    {
        if original.sub(&permuted_poly).is_zero() {
            return true;
        }
    }
    let symbols: Vec<String> = expr_symbols(expr).into_iter().collect();
    let point = rational_points(&symbols);
    let left = eval_at(expr, &point);
    let right = eval_at(&permuted, &point);
    if left.is_none() || left != right {
        return false;
    }
    let difference = Expr::binary(BinaryOp::Sub, permuted, expr.clone());
    expression_is_zero(&difference.expand().simplify())
}

/// Find variable permutations that leave `expr` invariant.
///
/// Exact for polynomial expressions (sparse coefficient comparison). For
/// non-polynomial expressions a generator is only reported when exact sample
/// evaluations agree and the expanded difference simplifies to zero.
pub fn compute_variable_symmetries(expr: &Expr) -> Vec<BTreeMap<String, String>> {
    let symbols: Vec<String> = expr_symbols(expr).into_iter().collect();
    if symbols.len() < 2 || symbols.len() > 6 {
        return Vec::new();
    }
    let mut generators: Vec<BTreeMap<String, String>> = Vec::new();
    let n = symbols.len();
    for i in 0..n {
        for j in i + 1..n {
            let mapping = BTreeMap::from([
                (symbols[i].clone(), symbols[j].clone()),
                (symbols[j].clone(), symbols[i].clone()),
            ]);
            if permutation_is_invariant(expr, &mapping) {
                generators.push(mapping);
            }
        }
    }
    if generators.is_empty() && n <= 5 {
        for shift in 1..n {
            let mapping: BTreeMap<String, String> = (0..n)
                .map(|index| (symbols[index].clone(), symbols[(index + shift) % n].clone()))
                .collect();
            if permutation_is_invariant(expr, &mapping) {
                generators.push(mapping);
                break;
            }
        }
    }
    if generators.is_empty() && n <= 4 {
        for permutation in permutations_of(&symbols) {
            if permutation == symbols {
                continue;
            }
            let mapping: BTreeMap<String, String> =
                symbols.iter().cloned().zip(permutation).collect();
            if permutation_is_invariant(expr, &mapping) {
                generators.push(mapping);
                break;
            }
        }
    }
    generators
}

fn permutations_of(items: &[String]) -> Vec<Vec<String>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut result = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let mut rest = items.to_vec();
        rest.remove(index);
        for mut permutation in permutations_of(&rest) {
            permutation.insert(0, item.clone());
            result.push(permutation);
        }
    }
    result
}

// ---------------------------------------------------------------------------
// Symbolic equivalence
// ---------------------------------------------------------------------------

/// Compare two expressions with exact trial points and exact simplification.
///
/// - `CANDIDATE` when the difference simplifies to exactly zero,
/// - `REFUTED` only with concrete evidence (non-zero constant difference, an
///   exact trial point with a non-zero difference, or a trial point where
///   exactly one side is undefined, i.e. a domain mismatch),
/// - `INCONCLUSIVE` otherwise, in particular for a non-constant non-zero
///   residual: a non-zero normal form is not a proof of non-equivalence.
pub fn check_symbolic_equivalence(lhs: &Expr, rhs: &Expr) -> (VerificationStatus, EvidenceItem) {
    let difference = Expr::binary(BinaryOp::Sub, lhs.clone(), rhs.clone());
    let symbols: Vec<String> = expr_symbols(&difference).into_iter().collect();

    if symbols.is_empty() {
        if let Ok(value) = difference.evaluate() {
            if value.is_zero() {
                return (
                    VerificationStatus::Candidate,
                    EvidenceItem {
                        kind: "symbolic_equivalence".to_owned(),
                        description: "Constant expressions are exactly equal (pending Lean 4 check for formal VERIFIED)"
                            .to_owned(),
                        symbolic_check: Some(true),
                        numerical_trials: Some(1),
                        counterexample: None,
                        data: crate::support::json_map([
                            ("simplified_diff", json!("0")),
                            ("domain", json!("exact rational arithmetic")),
                        ]),
                    },
                );
            }
            return (
                VerificationStatus::Refuted,
                EvidenceItem {
                    kind: "counterexample".to_owned(),
                    description: "lhs and rhs evaluate to different constants".to_owned(),
                    symbolic_check: Some(false),
                    numerical_trials: Some(1),
                    counterexample: Some(crate::support::json_map([(
                        "difference",
                        json!(value.to_string()),
                    )])),
                    data: JsonMap::new(),
                },
            );
        }
    }

    // 0 is included deliberately: many algebraic identities (x/x = 1, ...)
    // only fail at a pole, and a trial set without 0 would certify them.
    const TEST_VALUES: [(i64, i64); 9] = [
        (0, 1),
        (2, 1),
        (3, 1),
        (5, 1),
        (7, 1),
        (11, 3),
        (-3, 2),
        (13, 5),
        (-5, 7),
    ];
    let mut trials = 0u64;
    for offset in 0..TEST_VALUES.len() {
        let point: BTreeMap<String, BigRational> = symbols
            .iter()
            .enumerate()
            .map(|(index, symbol)| {
                let (numerator, denominator) = TEST_VALUES[(offset + index) % TEST_VALUES.len()];
                (
                    symbol.clone(),
                    BigRational::new(BigInt::from(numerator), BigInt::from(denominator)),
                )
            })
            .collect();
        let lhs_value = eval_at(lhs, &point);
        let rhs_value = eval_at(rhs, &point);
        match (lhs_value, rhs_value) {
            // Both sides share a domain hole (e.g. 1/x vs 1/x at 0): that is
            // a conditional identity, not a refutation.
            (None, None) => continue,
            (Some(lhs_value), Some(rhs_value)) => {
                trials += 1;
                if lhs_value == rhs_value {
                    continue;
                }
                return (
                    VerificationStatus::Refuted,
                    EvidenceItem {
                        kind: "counterexample".to_owned(),
                        description:
                            "Multi-point exact rational check found a verified counterexample"
                                .to_owned(),
                        symbolic_check: Some(false),
                        numerical_trials: Some(trials),
                        counterexample: Some(crate::support::json_map(
                            point
                                .iter()
                                .map(|(symbol, value)| (symbol.clone(), json!(value.to_string())))
                                .chain([
                                    ("lhs_value".to_owned(), json!(lhs_value.to_string())),
                                    ("rhs_value".to_owned(), json!(rhs_value.to_string())),
                                ]),
                        )),
                        data: JsonMap::new(),
                    },
                );
            }
            // Exactly one side undefined is a domain mismatch, which refutes
            // unconditional equivalence (x/x is undefined at 0, 1 is not).
            (lhs_value, rhs_value) => {
                return (
                    VerificationStatus::Refuted,
                    EvidenceItem {
                        kind: "counterexample".to_owned(),
                        description: "Trial point is outside the domain of exactly one side; \
                                      the expressions are not unconditionally equivalent"
                            .to_owned(),
                        symbolic_check: Some(false),
                        numerical_trials: Some(trials + 1),
                        counterexample: Some(crate::support::json_map(
                            point
                                .iter()
                                .map(|(symbol, value)| (symbol.clone(), json!(value.to_string())))
                                .chain([
                                    (
                                        "lhs_value".to_owned(),
                                        json!(
                                            lhs_value
                                                .as_ref()
                                                .map(ToString::to_string)
                                                .unwrap_or_else(|| "undefined".to_owned())
                                        ),
                                    ),
                                    (
                                        "rhs_value".to_owned(),
                                        json!(
                                            rhs_value
                                                .as_ref()
                                                .map(ToString::to_string)
                                                .unwrap_or_else(|| "undefined".to_owned())
                                        ),
                                    ),
                                ]),
                        )),
                        data: crate::support::json_map([("domain_mismatch", json!(true))]),
                    },
                );
            }
        }
    }

    let simplified = difference.simplify();
    if expression_is_zero(&simplified) {
        return (
            VerificationStatus::Candidate,
            EvidenceItem {
                kind: "symbolic_equivalence".to_owned(),
                description:
                    "Symbolic simplification confirmed simplify(lhs - rhs) == 0 (pending Lean 4 check for formal VERIFIED)"
                        .to_owned(),
                symbolic_check: Some(true),
                numerical_trials: Some(trials),
                counterexample: None,
                data: crate::support::json_map([
                    ("simplified_diff", json!("0")),
                    ("domain", json!("exact rational arithmetic")),
                ]),
            },
        );
    }
    if let Expr::Number(value) = &simplified {
        if !value.is_zero() {
            return (
                VerificationStatus::Refuted,
                EvidenceItem {
                    kind: "counterexample".to_owned(),
                    description: format!("lhs and rhs differ by the non-zero constant {value}"),
                    symbolic_check: Some(false),
                    numerical_trials: Some(trials),
                    counterexample: Some(crate::support::json_map([(
                        "difference",
                        json!(value.to_string()),
                    )])),
                    data: JsonMap::new(),
                },
            );
        }
    }
    (
        VerificationStatus::Inconclusive,
        EvidenceItem {
            kind: "symbolic_equivalence".to_owned(),
            description: format!(
                "Equivalence undecided: simplify(lhs - rhs) = {simplified} is non-zero, but a \
                 non-zero normal form is not a proof of non-equivalence and no verified \
                 counterexample was found"
            ),
            symbolic_check: None,
            numerical_trials: Some(trials),
            counterexample: None,
            data: crate::support::json_map([
                ("simplified_diff", json!(simplified.to_string())),
                ("domain", json!("exact rational arithmetic")),
            ]),
        },
    )
}

// ---------------------------------------------------------------------------
// Domain parsers
// ---------------------------------------------------------------------------

fn scalar_entry(value: &Value) -> Result<Expr, MathMindError> {
    parse_scalar_json(value)
}

/// Parse a JSON scalar (number, string expression) into an exact expression.
pub fn parse_scalar_json(value: &Value) -> Result<Expr, MathMindError> {
    match value {
        Value::Bool(_) => Err(MathMindError::unsupported_notation(
            "Boolean values are not valid matrix/sequence scalars",
        )),
        Value::Number(number) => crate::support::json_number_rational(number)
            .map(Expr::Number)
            .ok_or_else(|| {
                MathMindError::unsupported_notation(format!("Unsupported numeric scalar {number}"))
            }),
        Value::String(text) => parse_expression(text),
        other => Err(MathMindError::unsupported_notation(format!(
            "Unsupported scalar entry type: {other}"
        ))),
    }
}

/// Parse a matrix from `payload["matrix"]` or a literal list expression.
pub fn parse_matrix(
    expression: Option<&str>,
    payload: &JsonMap,
) -> Result<Vec<Vec<Expr>>, MathMindError> {
    if let Some(raw) = payload.get("matrix") {
        let Value::Array(rows) = raw else {
            return Err(MathMindError::unsupported_notation(
                "Matrix payload must be a non-empty 2D list",
            ));
        };
        return parse_matrix_rows(rows);
    }
    let Some(elements) = expression.and_then(try_parse_bracket_elements) else {
        return Err(MathMindError::unsupported_notation(
            "Matrix payload must be a non-empty 2D list",
        ));
    };
    if elements.is_empty() {
        return Err(MathMindError::unsupported_notation(
            "Matrix payload must be a non-empty 2D list",
        ));
    }
    let mut rows: Vec<Vec<Expr>> = Vec::with_capacity(elements.len());
    for element in &elements {
        let Some(cells) = try_parse_bracket_elements(element) else {
            return Err(MathMindError::unsupported_notation(
                "Each matrix row must be a non-empty list",
            ));
        };
        if cells.is_empty() {
            return Err(MathMindError::unsupported_notation(
                "Each matrix row must be a non-empty list",
            ));
        }
        rows.push(
            cells
                .iter()
                .map(|cell| parse_expression(cell))
                .collect::<Result<_, _>>()?,
        );
    }
    ensure_rectangular(&rows)?;
    Ok(rows)
}

fn parse_matrix_rows(rows: &[Value]) -> Result<Vec<Vec<Expr>>, MathMindError> {
    if rows.is_empty() {
        return Err(MathMindError::unsupported_notation(
            "Matrix payload must be a non-empty 2D list",
        ));
    }
    let mut parsed = Vec::with_capacity(rows.len());
    for row in rows {
        let Value::Array(cells) = row else {
            return Err(MathMindError::unsupported_notation(
                "Each matrix row must be a non-empty list",
            ));
        };
        if cells.is_empty() {
            return Err(MathMindError::unsupported_notation(
                "Each matrix row must be a non-empty list",
            ));
        }
        parsed.push(
            cells
                .iter()
                .map(scalar_entry)
                .collect::<Result<Vec<_>, _>>()?,
        );
    }
    ensure_rectangular(&parsed)?;
    Ok(parsed)
}

fn ensure_rectangular(rows: &[Vec<Expr>]) -> Result<(), MathMindError> {
    let width = rows.first().map_or(0, Vec::len);
    if rows.iter().any(|row| row.len() != width) {
        return Err(MathMindError::unsupported_notation(
            "Matrix rows must all have equal length",
        ));
    }
    Ok(())
}

/// Parse a sequence from `payload["sequence"]` or a literal list expression.
pub fn parse_sequence(
    expression: Option<&str>,
    payload: &JsonMap,
) -> Result<Vec<Expr>, MathMindError> {
    if let Some(Value::Array(items)) = payload.get("sequence") {
        if items.is_empty() {
            return Err(MathMindError::unsupported_notation(
                "Sequence input must be a non-empty list",
            ));
        }
        return items.iter().map(scalar_entry).collect();
    }
    if let Some(elements) = expression.and_then(try_parse_bracket_elements) {
        if elements.is_empty() {
            return Err(MathMindError::unsupported_notation(
                "Sequence input must be a non-empty list",
            ));
        }
        return elements
            .iter()
            .map(|element| parse_expression(element))
            .collect();
    }
    Err(MathMindError::unsupported_notation(
        "Sequence input must be a non-empty list",
    ))
}

/// Parse a graph from `payload` (`edges`, `nodes`, or `adjacency`).
pub fn parse_graph(payload: &JsonMap) -> Result<Graph, MathMindError> {
    let directed = payload
        .get("directed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut graph = Graph::new(directed);
    if let Some(Value::Array(nodes)) = payload.get("nodes") {
        for node in nodes {
            graph.add_node(json_label(node));
        }
    }
    if let Some(edges) = payload.get("edges") {
        let Value::Array(edges) = edges else {
            return Err(MathMindError::unsupported_notation(
                "Graph 'edges' must be a list",
            ));
        };
        for edge in edges {
            let Value::Array(parts) = edge else {
                return Err(MathMindError::unsupported_notation(
                    "Each graph edge must be a 2-tuple (u, v) or 3-tuple (u, v, w)",
                ));
            };
            match parts.as_slice() {
                [u, v] => graph.add_unweighted_edge(json_label(u), json_label(v)),
                [u, v, w] => {
                    let weight = crate::graph::json_to_rational(w).ok_or_else(|| {
                        MathMindError::unsupported_notation(format!(
                            "Unsupported graph edge weight {w}"
                        ))
                    })?;
                    graph.add_edge(json_label(u), json_label(v), weight);
                }
                _ => {
                    return Err(MathMindError::unsupported_notation(
                        "Each graph edge must be a 2-tuple (u, v) or 3-tuple (u, v, w)",
                    ));
                }
            }
        }
        return Ok(graph);
    }
    let adjacency = payload
        .get("adjacency")
        .or_else(|| payload.get("adjacency_matrix"));
    if let Some(Value::Array(rows)) = adjacency {
        if rows.is_empty() {
            return Err(MathMindError::unsupported_notation(
                "Graph adjacency matrix must be a non-empty 2D list",
            ));
        }
        let n = rows.len();
        let mut matrix = Vec::with_capacity(n);
        for row in rows {
            let Value::Array(cells) = row else {
                return Err(MathMindError::unsupported_notation(
                    "Graph adjacency matrix must be a non-empty 2D list",
                ));
            };
            if cells.len() != n {
                return Err(MathMindError::unsupported_notation(
                    "Graph adjacency matrix must be square",
                ));
            }
            let mut parsed_row = Vec::with_capacity(n);
            for cell in cells {
                parsed_row.push(crate::graph::json_to_rational(cell).ok_or_else(|| {
                    MathMindError::unsupported_notation(format!(
                        "Unsupported adjacency entry {cell}"
                    ))
                })?);
            }
            matrix.push(parsed_row);
        }
        for index in 0..n {
            graph.add_node(index.to_string());
        }
        for (i, row) in matrix.iter().enumerate() {
            for (j, value) in row.iter().enumerate() {
                if value.is_zero() {
                    continue;
                }
                if directed || i <= j {
                    graph.add_edge(i.to_string(), j.to_string(), value.clone());
                }
            }
        }
        return Ok(graph);
    }
    Err(MathMindError::unsupported_notation(
        "Graph input must provide 'edges' or 'adjacency'",
    ))
}

/// Carrier set and relation pairs of a finite relation.
pub type SetRelation = (Vec<String>, Vec<(String, String)>);

/// Parse a finite set relation from `payload["elements"]` and `payload["pairs"]`.
pub fn parse_set_relation(payload: &JsonMap) -> Result<SetRelation, MathMindError> {
    let elements_value = payload.get("elements");
    let pairs_value = payload.get("pairs").or_else(|| payload.get("relation"));
    let (Some(Value::Array(elements)), Some(Value::Array(pairs))) = (elements_value, pairs_value)
    else {
        return Err(MathMindError::unsupported_notation(
            "Set/relation domain requires 'elements' (list) and 'pairs' (list of 2-element pairs)",
        ));
    };
    let labels: Vec<String> = elements.iter().map(json_label).collect();
    let carrier: BTreeSet<&String> = labels.iter().collect();
    let mut parsed_pairs = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let Value::Array(parts) = pair else {
            return Err(MathMindError::unsupported_notation(
                "Each relation pair must have exactly 2 elements",
            ));
        };
        if parts.len() != 2 {
            return Err(MathMindError::unsupported_notation(
                "Each relation pair must have exactly 2 elements",
            ));
        }
        let u = json_label(&parts[0]);
        let v = json_label(&parts[1]);
        if !carrier.contains(&u) || !carrier.contains(&v) {
            return Err(MathMindError::unsupported_notation(format!(
                "Relation pair ({u}, {v}) references element outside carrier set"
            )));
        }
        parsed_pairs.push((u, v));
    }
    Ok((labels, parsed_pairs))
}

// ---------------------------------------------------------------------------
// Matrix helpers
// ---------------------------------------------------------------------------

/// Convert every entry to an exact rational, when the matrix is constant.
pub fn rational_entries(matrix: &[Vec<Expr>]) -> Option<Matrix> {
    matrix
        .iter()
        .map(|row| {
            row.iter()
                .map(|entry| entry.evaluate().ok())
                .collect::<Option<Vec<BigRational>>>()
        })
        .collect()
}

fn matrix_shape(matrix: &[Vec<Expr>]) -> (usize, usize) {
    (matrix.len(), matrix.first().map_or(0, Vec::len))
}

fn matrix_display(matrix: &[Vec<Expr>]) -> String {
    let rows: Vec<Vec<String>> = matrix
        .iter()
        .map(|row| row.iter().map(ToString::to_string).collect())
        .collect();
    serde_json::to_string(&rows).unwrap_or_default()
}

fn matrix_is_square(matrix: &[Vec<Expr>]) -> bool {
    let (rows, cols) = matrix_shape(matrix);
    rows == cols && rows > 0
}

fn matrix_is_symmetric(matrix: &[Vec<Expr>]) -> bool {
    let (rows, cols) = matrix_shape(matrix);
    if rows != cols {
        return false;
    }
    (0..rows).all(|i| {
        (0..cols).all(|j| {
            let left = matrix
                .get(i)
                .and_then(|row| row.get(j))
                .cloned()
                .unwrap_or_else(|| Expr::int(0));
            let right = matrix
                .get(j)
                .and_then(|row| row.get(i))
                .cloned()
                .unwrap_or_else(|| Expr::int(0));
            let difference = Expr::binary(BinaryOp::Sub, left, right);
            expression_is_zero(&difference.simplify())
        })
    })
}

fn matrix_trace(matrix: &[Vec<Expr>]) -> Expr {
    let mut total: Option<Expr> = None;
    for (index, row) in matrix.iter().enumerate() {
        if let Some(entry) = row.get(index) {
            total = Some(match total {
                None => entry.clone(),
                Some(accumulated) => {
                    Expr::binary(BinaryOp::Add, accumulated, entry.clone()).simplify()
                }
            });
        }
    }
    total.unwrap_or_else(|| Expr::int(0))
}

fn matrix_determinant(matrix: &[Vec<Expr>]) -> Option<Expr> {
    let n = matrix.len();
    if !matrix_is_square(matrix) || n > 6 {
        return None;
    }
    let indices: Vec<usize> = (0..n).collect();
    let mut total = Expr::int(0);
    for permutation in permutations_of_indices(&indices) {
        let sign = permutation_sign(&permutation);
        let mut term = Expr::int(1);
        for (row, &column) in permutation.iter().enumerate() {
            term = Expr::binary(BinaryOp::Mul, term, matrix[row][column].clone());
        }
        if sign < 0 {
            term = crate::support::negate(term);
        }
        total = Expr::binary(BinaryOp::Add, total, term).simplify();
    }
    Some(total)
}

fn permutations_of_indices(items: &[usize]) -> Vec<Vec<usize>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut result = Vec::new();
    for (index, &item) in items.iter().enumerate() {
        let mut rest = items.to_vec();
        rest.remove(index);
        for mut permutation in permutations_of_indices(&rest) {
            permutation.insert(0, item);
            result.push(permutation);
        }
    }
    result
}

fn permutation_sign(permutation: &[usize]) -> i64 {
    let mut inversions = 0i64;
    for i in 0..permutation.len() {
        for j in i + 1..permutation.len() {
            if permutation[i] > permutation[j] {
                inversions += 1;
            }
        }
    }
    if inversions % 2 == 0 { 1 } else { -1 }
}

// ---------------------------------------------------------------------------
// Main entrypoint
// ---------------------------------------------------------------------------

/// Parse and analyze any supported mathematical object (Module A core).
pub fn parse_and_analyze(input: &AnalyzeStructureInput) -> Result<StructureResult, MathMindError> {
    let payload = &input.payload;
    let expression = input.expression.as_deref();
    let domain = resolve_domain(input.domain, expression, payload)?;

    let mut known_limitations: Vec<String> = Vec::new();
    let mut evidence: Vec<EvidenceItem> = Vec::new();
    let mut explanations: Vec<String> = Vec::new();
    let mut suggested: Vec<SuggestedOperation> = Vec::new();
    let mut metadata: BTreeMap<String, Value> =
        BTreeMap::from([("resolved_domain".to_owned(), json!(domain.as_str()))]);
    let mut status = VerificationStatus::Candidate;

    let ast: ASTNode;
    let dag: DependencyDag;
    let histogram: BTreeMap<String, usize>;
    let variables: Vec<String>;
    let symmetries: Vec<BTreeMap<String, String>>;
    let canonical_form: String;
    let parsed: ParsedStructure;
    let expression_for_compare: Option<Expr>;

    match domain {
        StructureDomain::Expression | StructureDomain::Combinatorics => {
            let source = expression.ok_or_else(|| {
                MathMindError::unsupported_notation(format!(
                    "Domain {:?} requires 'expression'",
                    domain.as_str()
                ))
            })?;
            let prepared = rewrite_combinatorics_notation(source)?;
            let expr = parse_expression(&prepared)?;
            canonical_form = canonical_expression(&expr);
            parsed = ParsedStructure::Expr(expr.clone());
            expression_for_compare = Some(expr.clone());
            ast = ast_tree(&expr);
            dag = dependency_dag(&expr);
            histogram = operation_histogram(&expr);
            variables = expr_symbols(&expr).into_iter().collect();
            symmetries = compute_variable_symmetries(&expr);
            metadata.insert("operation_count".to_owned(), json!(expr.node_count()));
            explanations.push(format!(
                "Parsed {} into canonical form '{canonical_form}' with {} free variable(s).",
                domain.as_str(),
                variables.len()
            ));
            if !symmetries.is_empty() {
                explanations.push(format!(
                    "Detected {} variable symmetry generator(s).",
                    symmetries.len()
                ));
            }
            suggested.push(SuggestedOperation {
                operator_name: "search_representations".to_owned(),
                reason: "Explore algebraic/variable-change representations of this expression"
                    .to_owned(),
                suggested_parameters: crate::support::json_map([
                    ("expression", json!(source)),
                    ("domain", json!(domain.as_str())),
                ]),
            });
        }
        StructureDomain::Equation => {
            let source = expression.ok_or_else(|| {
                MathMindError::unsupported_notation("Domain 'equation' requires 'expression'")
            })?;
            let prepared = rewrite_combinatorics_notation(source)?;
            let (lhs_text, rhs_text) = split_equation(&prepared)?;
            let lhs = parse_expression(&lhs_text)?;
            let rhs = rhs_text.as_deref().map(parse_expression).transpose()?;
            let Some(rhs_expr) = rhs.clone() else {
                return Err(MathMindError::unsupported_notation(
                    "Equation domain requires '=' between LHS and RHS",
                ));
            };
            let residual = Expr::binary(BinaryOp::Sub, lhs.clone(), rhs_expr.clone());
            canonical_form = format!("{} = 0", canonical_expression(&residual));
            parsed = ParsedStructure::Equation {
                lhs: lhs.clone(),
                rhs,
            };
            expression_for_compare = Some(residual.clone());
            let equation_node = Expr::call("Eq", vec![lhs.clone(), rhs_expr.clone()]);
            ast = ASTNode {
                id: "n_0".to_owned(),
                op: "Eq".to_owned(),
                value: format!("{lhs} = {rhs_expr}"),
                children: vec![ast_tree(&lhs), ast_tree(&rhs_expr)],
            };
            dag = dependency_dag(&equation_node);
            histogram = operation_histogram(&equation_node);
            variables = expr_symbols(&residual).into_iter().collect();
            symmetries = compute_variable_symmetries(&residual);
            metadata.insert("lhs".to_owned(), json!(lhs.to_string()));
            metadata.insert("rhs".to_owned(), json!(rhs_expr.to_string()));
            metadata.insert(
                "normalized_difference".to_owned(),
                json!(canonical_expression(&residual)),
            );
            explanations.push(format!(
                "Parsed equation and normalized to residual '{canonical_form}'."
            ));
            suggested.push(SuggestedOperation {
                operator_name: "attack_conjecture".to_owned(),
                reason: "Test whether equation holds identically or admits counterexamples"
                    .to_owned(),
                suggested_parameters: crate::support::json_map([("conjecture", json!(source))]),
            });
        }
        StructureDomain::Sequence => {
            let terms = parse_sequence(expression, payload)?;
            canonical_form = format!(
                "[{}]",
                terms
                    .iter()
                    .map(canonical_expression)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            parsed = ParsedStructure::Sequence(terms.clone());
            expression_for_compare = None;
            ast = ASTNode {
                id: "n_0".to_owned(),
                op: "Sequence".to_owned(),
                value: canonical_form.clone(),
                children: terms
                    .iter()
                    .enumerate()
                    .map(|(index, term)| ASTNode {
                        id: format!("n_{}", index + 1),
                        op: "Term".to_owned(),
                        value: term.to_string(),
                        children: Vec::new(),
                    })
                    .collect(),
            };
            dag = {
                let mut dag = DependencyDag {
                    nodes: vec![DagNode {
                        id: "dag_root".to_owned(),
                        op: "Sequence".to_owned(),
                        expr: canonical_form.clone(),
                        depth: 2,
                    }],
                    edges: Vec::new(),
                };
                for (index, term) in terms.iter().enumerate() {
                    let id = format!("dag_{index}");
                    dag.nodes.push(DagNode {
                        id: id.clone(),
                        op: operation_name(term),
                        expr: term.to_string(),
                        depth: 1,
                    });
                    dag.edges.push(DagEdge {
                        from: "dag_root".to_owned(),
                        to: id,
                        relation: "DEPENDS_ON".to_owned(),
                    });
                }
                dag
            };
            metadata.insert("length".to_owned(), json!(terms.len()));
            histogram =
                BTreeMap::from([("Sequence".to_owned(), 1), ("Term".to_owned(), terms.len())]);
            variables = terms
                .iter()
                .flat_map(expr_symbols)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            symmetries = Vec::new();
            explanations.push(format!(
                "Parsed sequence of length {}: {canonical_form}.",
                terms.len()
            ));
            suggested.push(SuggestedOperation {
                operator_name: "find_recursive_structure".to_owned(),
                reason:
                    "Detect linear recurrence, finite-difference polynomial, or generating function"
                        .to_owned(),
                suggested_parameters: crate::support::json_map([(
                    "sequence",
                    json!(terms.iter().map(ToString::to_string).collect::<Vec<_>>()),
                )]),
            });
        }
        StructureDomain::Recurrence => {
            let initial_conditions: JsonMap = payload
                .get("initial_conditions")
                .and_then(Value::as_object)
                .cloned()
                .map(|map| map.into_iter().collect())
                .unwrap_or_default();
            if let Some(source) = expression {
                let prepared = rewrite_combinatorics_notation(source)?;
                let (lhs_text, rhs_text) = split_equation(&prepared)?;
                let lhs = parse_expression(&lhs_text)?;
                let rhs = rhs_text.as_deref().map(parse_expression).transpose()?;
                canonical_form = match &rhs {
                    Some(rhs) => format!("{lhs} = {rhs}"),
                    None => lhs.to_string(),
                };
                parsed = ParsedStructure::Recurrence {
                    lhs: lhs.clone(),
                    rhs: rhs.clone(),
                    coefficients: None,
                    initial_conditions: initial_conditions.clone(),
                };
                let equation = match rhs {
                    Some(rhs) => Expr::binary(BinaryOp::Sub, lhs, rhs),
                    None => lhs,
                };
                ast = ast_tree(&equation);
                dag = dependency_dag(&equation);
                histogram = operation_histogram(&equation);
                variables = expr_symbols(&equation).into_iter().collect();
                let calls: Vec<Value> = recurrence_calls(source)
                    .into_iter()
                    .map(|call| json!({"func": call.func, "index_var": call.index_var}))
                    .collect();
                metadata.insert("recurrence_calls".to_owned(), Value::Array(calls));
            } else if let Some(Value::Array(coefficients)) = payload.get("coefficients") {
                if coefficients.is_empty() {
                    return Err(MathMindError::unsupported_notation(
                        "Recurrence domain requires an equation expression or 'coefficients' list",
                    ));
                }
                let coefficients: Vec<Expr> = coefficients
                    .iter()
                    .map(scalar_entry)
                    .collect::<Result<_, _>>()?;
                let order = coefficients.len();
                let rhs_terms: Vec<String> = coefficients
                    .iter()
                    .enumerate()
                    .map(|(index, coefficient)| {
                        format!("({coefficient})*a(n+{})", order - 1 - index)
                    })
                    .collect();
                canonical_form = format!("a(n+{order}) = {}", rhs_terms.join(" + "));
                parsed = ParsedStructure::Recurrence {
                    lhs: Expr::symbol("a"),
                    rhs: None,
                    coefficients: Some(coefficients.clone()),
                    initial_conditions: initial_conditions.clone(),
                };
                ast = ASTNode {
                    id: "n_0".to_owned(),
                    op: "Recurrence".to_owned(),
                    value: canonical_form.clone(),
                    children: coefficients
                        .iter()
                        .enumerate()
                        .map(|(index, coefficient)| ASTNode {
                            id: format!("n_{}", index + 1),
                            op: "Coefficient".to_owned(),
                            value: coefficient.to_string(),
                            children: Vec::new(),
                        })
                        .collect(),
                };
                dag = DependencyDag {
                    nodes: vec![DagNode {
                        id: "dag_0".to_owned(),
                        op: "Recurrence".to_owned(),
                        expr: canonical_form.clone(),
                        depth: 1,
                    }],
                    edges: Vec::new(),
                };
                histogram = BTreeMap::from([
                    ("Recurrence".to_owned(), 1),
                    ("Coefficient".to_owned(), order),
                ]);
                variables = vec!["n".to_owned()];
                metadata.insert("order".to_owned(), json!(order));
                metadata.insert(
                    "coefficients".to_owned(),
                    json!(
                        coefficients
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                    ),
                );
            } else {
                return Err(MathMindError::unsupported_notation(
                    "Recurrence domain requires an equation expression or 'coefficients' list",
                ));
            }
            symmetries = Vec::new();
            expression_for_compare = None;
            metadata.insert("initial_conditions".to_owned(), json!(initial_conditions));
            explanations.push(format!("Parsed recurrence relation '{canonical_form}'."));
            suggested.push(SuggestedOperation {
                operator_name: "search_representations".to_owned(),
                reason: "Derive companion matrix or rational generating function".to_owned(),
                suggested_parameters: crate::support::json_map([
                    ("expression", json!(expression)),
                    ("domain", json!("recurrence")),
                ]),
            });
        }
        StructureDomain::Matrix => {
            let matrix = parse_matrix(expression, payload)?;
            let (rows, cols) = matrix_shape(&matrix);
            canonical_form = matrix_display(&matrix);
            parsed = ParsedStructure::Matrix(matrix.clone());
            expression_for_compare = None;
            ast = ASTNode {
                id: "n_0".to_owned(),
                op: "Matrix".to_owned(),
                value: format!("{rows}x{cols}"),
                children: matrix
                    .iter()
                    .enumerate()
                    .map(|(index, row)| ASTNode {
                        id: format!("n_r{index}"),
                        op: "Row".to_owned(),
                        value: format!(
                            "[{}]",
                            row.iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        children: Vec::new(),
                    })
                    .collect(),
            };
            dag = DependencyDag {
                nodes: vec![DagNode {
                    id: "dag_0".to_owned(),
                    op: "Matrix".to_owned(),
                    expr: canonical_form.clone(),
                    depth: 1,
                }],
                edges: Vec::new(),
            };
            histogram = BTreeMap::from([
                ("Matrix".to_owned(), 1),
                ("Entry".to_owned(), rows.saturating_mul(cols)),
            ]);
            variables = matrix
                .iter()
                .flatten()
                .flat_map(expr_symbols)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            symmetries = Vec::new();
            metadata.insert("shape".to_owned(), json!([rows, cols]));
            metadata.insert("is_square".to_owned(), json!(rows == cols));
            if rows == cols {
                metadata.insert(
                    "is_symmetric".to_owned(),
                    json!(matrix_is_symmetric(&matrix)),
                );
                metadata.insert(
                    "trace".to_owned(),
                    json!(canonical_expression(&matrix_trace(&matrix))),
                );
                if rows <= 5 {
                    if let Some(determinant) = matrix_determinant(&matrix) {
                        metadata.insert(
                            "determinant".to_owned(),
                            json!(canonical_expression(&determinant)),
                        );
                    }
                }
            }
            explanations.push(format!("Parsed {rows}x{cols} symbolic matrix."));
            suggested.push(SuggestedOperation {
                operator_name: "discover_invariants".to_owned(),
                reason:
                    "Extract trace, determinant, characteristic polynomial, and spectral invariants"
                        .to_owned(),
                suggested_parameters: crate::support::json_map([
                    ("system_type", json!("matrix")),
                    (
                        "matrix",
                        json!(
                            matrix
                                .iter()
                                .map(|row| row.iter().map(ToString::to_string).collect::<Vec<_>>())
                                .collect::<Vec<_>>()
                        ),
                    ),
                ]),
            });
        }
        StructureDomain::Graph => {
            let graph = parse_graph(payload)?;
            canonical_form = graph.canonical_form();
            parsed = ParsedStructure::Graph(graph.clone());
            expression_for_compare = None;
            let edges = graph.edges();
            ast = ASTNode {
                id: "n_0".to_owned(),
                op: if graph.is_directed() {
                    "DiGraph".to_owned()
                } else {
                    "Graph".to_owned()
                },
                value: format!("|V|={}, |E|={}", graph.node_count(), graph.edge_count()),
                children: edges
                    .iter()
                    .enumerate()
                    .map(|(index, (u, v, _))| ASTNode {
                        id: format!("n_e{index}"),
                        op: "Edge".to_owned(),
                        value: if graph.is_directed() {
                            format!("{u}->{v}")
                        } else {
                            format!("{u}-{v}")
                        },
                        children: Vec::new(),
                    })
                    .collect(),
            };
            dag = DependencyDag {
                nodes: vec![DagNode {
                    id: "dag_0".to_owned(),
                    op: "Graph".to_owned(),
                    expr: canonical_form.clone(),
                    depth: 1,
                }],
                edges: Vec::new(),
            };
            histogram = BTreeMap::from([
                ("Graph".to_owned(), 1),
                ("Node".to_owned(), graph.node_count()),
                ("Edge".to_owned(), graph.edge_count()),
            ]);
            variables = Vec::new();
            symmetries = Vec::new();
            metadata.insert("directed".to_owned(), json!(graph.is_directed()));
            metadata.insert("num_nodes".to_owned(), json!(graph.node_count()));
            metadata.insert("num_edges".to_owned(), json!(graph.edge_count()));
            metadata.insert("degree_sequence".to_owned(), json!(graph.degree_sequence()));
            explanations.push(format!(
                "Parsed {} graph with {} vertices and {} edges.",
                if graph.is_directed() {
                    "directed"
                } else {
                    "undirected"
                },
                graph.node_count(),
                graph.edge_count()
            ));
            suggested.push(SuggestedOperation {
                operator_name: "discover_invariants".to_owned(),
                reason: "Compute topological, parity, bipartiteness, and Laplacian invariants"
                    .to_owned(),
                suggested_parameters: crate::support::json_map([
                    ("system_type", json!("graph")),
                    (
                        "edges",
                        json!(
                            graph
                                .edges()
                                .iter()
                                .map(|(u, v, _)| json!([u, v]))
                                .collect::<Vec<_>>()
                        ),
                    ),
                ]),
            });
        }
        StructureDomain::SetRelation => {
            let (elements, pairs) = parse_set_relation(payload)?;
            let mut normalized_pairs: Vec<(String, String)> = pairs.clone();
            normalized_pairs.sort();
            canonical_form = json!({
                "elements": elements,
                "pairs": normalized_pairs,
            })
            .to_string();
            parsed = ParsedStructure::SetRelation {
                elements: elements.clone(),
                pairs: pairs.clone(),
            };
            expression_for_compare = None;
            ast = ASTNode {
                id: "n_0".to_owned(),
                op: "SetRelation".to_owned(),
                value: format!("|S|={}, |R|={}", elements.len(), pairs.len()),
                children: normalized_pairs
                    .iter()
                    .enumerate()
                    .map(|(index, (u, v))| ASTNode {
                        id: format!("n_p{index}"),
                        op: "Pair".to_owned(),
                        value: format!("({u}, {v})"),
                        children: Vec::new(),
                    })
                    .collect(),
            };
            dag = DependencyDag {
                nodes: vec![DagNode {
                    id: "dag_0".to_owned(),
                    op: "SetRelation".to_owned(),
                    expr: canonical_form.clone(),
                    depth: 1,
                }],
                edges: Vec::new(),
            };
            histogram = BTreeMap::from([
                ("SetRelation".to_owned(), 1),
                ("Element".to_owned(), elements.len()),
                ("Pair".to_owned(), pairs.len()),
            ]);
            variables = Vec::new();
            symmetries = Vec::new();
            let pair_set: BTreeSet<(String, String)> = pairs.iter().cloned().collect();
            let reflexive = elements
                .iter()
                .all(|element| pair_set.contains(&(element.clone(), element.clone())));
            let symmetric = pairs
                .iter()
                .all(|(u, v)| pair_set.contains(&(v.clone(), u.clone())));
            let antisymmetric = pairs
                .iter()
                .all(|(u, v)| !pair_set.contains(&(v.clone(), u.clone())) || u == v);
            let transitive = pairs.iter().all(|(u, v)| {
                pairs
                    .iter()
                    .filter(|(v2, _)| v2 == v)
                    .all(|(_, w)| pair_set.contains(&(u.clone(), w.clone())))
            });
            metadata.insert("cardinality".to_owned(), json!(elements.len()));
            metadata.insert("pair_count".to_owned(), json!(pairs.len()));
            metadata.insert("reflexive".to_owned(), json!(reflexive));
            metadata.insert("symmetric".to_owned(), json!(symmetric));
            metadata.insert("antisymmetric".to_owned(), json!(antisymmetric));
            metadata.insert("transitive".to_owned(), json!(transitive));
            explanations.push(format!(
                "Parsed finite relation on {} elements ({} pairs): reflexive={reflexive}, \
                 symmetric={symmetric}, antisymmetric={antisymmetric}, transitive={transitive}.",
                elements.len(),
                pairs.len()
            ));
        }
    }

    if let Some(compare_with) = &input.compare_with {
        match &expression_for_compare {
            None => known_limitations.push(
                "compare_with is only supported for symbolic expression, equation, and \
                 combinatorics domains."
                    .to_owned(),
            ),
            Some(target_left) => {
                let prepared = rewrite_combinatorics_notation(compare_with)?;
                let (cmp_lhs_text, cmp_rhs_text) = split_equation(&prepared)?;
                let cmp_lhs = parse_expression(&cmp_lhs_text)?;
                let cmp_rhs = cmp_rhs_text.as_deref().map(parse_expression).transpose()?;
                let cmp_target = match cmp_rhs {
                    Some(rhs) => Expr::binary(BinaryOp::Sub, cmp_lhs, rhs),
                    None => cmp_lhs,
                };
                let (verdict, item) = check_symbolic_equivalence(target_left, &cmp_target);
                status = verdict;
                explanations.push(item.description.clone());
                evidence.push(item);
            }
        }
    } else {
        evidence.push(EvidenceItem {
            kind: "structural_parse".to_owned(),
            description: format!(
                "Deterministic structural parse completed for domain '{}'",
                domain.as_str()
            ),
            symbolic_check: expression_for_compare.as_ref().map(|_| true),
            numerical_trials: None,
            counterexample: None,
            data: crate::support::json_map([(
                "fingerprint_prefix",
                json!(
                    structural_fingerprint(&canonical_form, domain.as_str())
                        .chars()
                        .take(16)
                        .collect::<String>()
                ),
            )]),
        });
    }

    if variables.len() > 6 {
        known_limitations.push(
            "Symmetry group generator search is bounded to <= 6 variables for tractability."
                .to_owned(),
        );
    }
    if status == VerificationStatus::Candidate {
        known_limitations.push(
            "Symbolic analysis produces CANDIDATE results only; formal proof requires Lean 4 \
             verification."
                .to_owned(),
        );
    }

    Ok(finish_result(
        domain,
        canonical_form,
        ast,
        dag,
        histogram,
        variables,
        symmetries,
        parsed,
        evidence,
        explanations,
        status,
        known_limitations,
        suggested,
        metadata,
    ))
}

/// Alias entrypoint mirroring the Python `run_structure_analysis`.
pub fn run_structure_analysis(
    input: &AnalyzeStructureInput,
) -> Result<StructureResult, MathMindError> {
    parse_and_analyze(input)
}

#[allow(clippy::too_many_arguments)]
fn finish_result(
    domain: StructureDomain,
    canonical_form: String,
    ast: ASTNode,
    dag: DependencyDag,
    histogram: BTreeMap<String, usize>,
    variables: Vec<String>,
    symmetries: Vec<BTreeMap<String, String>>,
    parsed: ParsedStructure,
    evidence: Vec<EvidenceItem>,
    explanations: Vec<String>,
    status: VerificationStatus,
    known_limitations: Vec<String>,
    suggested: Vec<SuggestedOperation>,
    metadata: BTreeMap<String, Value>,
) -> StructureResult {
    let fingerprint = structural_fingerprint(&canonical_form, domain.as_str());
    let tokens = crate::support::ast_tokens(&canonical_form);
    let mut features = feature_vector(&canonical_form, domain.as_str());
    for (operation, count) in &histogram {
        features.insert(format!("ast_op:{operation}"), *count as f64);
    }
    let candidate = CandidateResult {
        id: candidate_id(&fingerprint, "canonical"),
        title: format!("Canonical {} structure", domain.as_str()),
        domain: domain.as_str().to_owned(),
        expression: canonical_form.clone(),
        canonical_form: canonical_form.clone(),
        score: if status == VerificationStatus::Refuted {
            0.0
        } else {
            1.0
        },
        verification_status: status,
        holding_conditions: Vec::new(),
        formalizable_lean: None,
        metadata: {
            let mut map = crate::support::json_map([
                ("structural_fingerprint", json!(fingerprint)),
                ("variables", json!(variables)),
                ("symmetry_group_generators", json!(symmetries)),
            ]);
            map.extend(metadata.clone());
            map
        },
    };
    StructureResult {
        domain: domain.as_str().to_owned(),
        canonical_form,
        structural_fingerprint: fingerprint,
        ast_tree: ast,
        dependency_dag: dag,
        operation_histogram: histogram,
        variables,
        symmetry_group_generators: symmetries,
        feature_vector: features,
        ast_tokens: tokens,
        candidates: vec![candidate],
        evidence,
        mathematical_explanations: explanations,
        verification_status: status,
        known_limitations,
        suggested_next_operations: suggested,
        metadata,
        parsed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze(expression: &str) -> StructureResult {
        parse_and_analyze(&AnalyzeStructureInput {
            expression: Some(expression.to_owned()),
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn supported_domains_cover_eight_names() {
        assert_eq!(StructureDomain::ALL.len(), 8);
        for domain in StructureDomain::ALL {
            assert!(SUPPORTED_DOMAINS.contains(&domain.as_str()));
            assert_eq!(
                StructureDomain::parse_name(domain.as_str()).unwrap(),
                domain
            );
        }
        assert!(StructureDomain::parse_name("topology").is_err());
    }

    #[test]
    fn detects_each_domain_deterministically() {
        let empty = JsonMap::new();
        assert_eq!(
            detect_domain(Some("x^2 + 1"), Some(&empty)).unwrap(),
            StructureDomain::Expression
        );
        assert_eq!(
            detect_domain(Some("x^2 + 1 = 0"), Some(&empty)).unwrap(),
            StructureDomain::Equation
        );
        assert_eq!(
            detect_domain(Some("a(n+1) = a(n) + a(n-1)"), Some(&empty)).unwrap(),
            StructureDomain::Recurrence
        );
        assert_eq!(
            detect_domain(Some("[1, 2, 3]"), Some(&empty)).unwrap(),
            StructureDomain::Sequence
        );
        assert_eq!(
            detect_domain(Some("[[1, 2], [3, 4]]"), Some(&empty)).unwrap(),
            StructureDomain::Matrix
        );
        assert_eq!(
            detect_domain(Some("5!"), Some(&empty)).unwrap(),
            StructureDomain::Combinatorics
        );
        let graph_payload = crate::support::json_map([("edges", json!([[0, 1]]))]);
        assert_eq!(
            detect_domain(None, Some(&graph_payload)).unwrap(),
            StructureDomain::Graph
        );
        let relation_payload =
            crate::support::json_map([("elements", json!([1, 2])), ("pairs", json!([[1, 2]]))]);
        assert_eq!(
            detect_domain(None, Some(&relation_payload)).unwrap(),
            StructureDomain::SetRelation
        );
        assert!(detect_domain(None, Some(&empty)).is_err());
    }

    #[test]
    fn rewrites_combinatorics_notation() {
        assert_eq!(
            rewrite_combinatorics_notation("C(5, 2)").unwrap(),
            "binomial(5, 2)"
        );
        assert_eq!(
            rewrite_combinatorics_notation("P(5, 2)").unwrap(),
            "(factorial(5) / factorial((5) - (2)))"
        );
        assert_eq!(
            rewrite_combinatorics_notation("x + C(3, 1) * 2").unwrap(),
            "x + binomial(3, 1) * 2"
        );
        assert!(rewrite_combinatorics_notation("C(5)").is_err());
        assert_eq!(
            rewrite_combinatorics_notation("P(5) + 1").unwrap(),
            "P(5) + 1"
        );
    }

    #[test]
    fn expression_analysis_builds_ast_dag_and_metadata() {
        let result = analyze("(x + 1)^2 + (x + 1)");
        assert_eq!(result.domain, "expression");
        assert_eq!(result.canonical_form, "x^2 + 3*x + 2");
        assert_eq!(result.variables, vec!["x"]);
        assert_eq!(result.ast_tree.op, "Add");
        assert!(result.dependency_dag.nodes.len() >= 5);
        assert!(
            result
                .dependency_dag
                .edges
                .iter()
                .all(|edge| edge.relation == "DEPENDS_ON")
        );
        assert_eq!(result.operation_histogram["Add"], 3);
        assert_eq!(result.operation_histogram["Pow"], 1);
        assert_eq!(result.structural_fingerprint.len(), 64);
        assert_eq!(result.verification_status, VerificationStatus::Candidate);
        assert!(matches!(result.parsed, ParsedStructure::Expr(_)));
        assert_eq!(result.metadata["operation_count"], json!(9));
        assert!(result.feature_vector.contains_key("ast_op:Add"));
    }

    #[test]
    fn ast_dag_deduplicates_shared_subexpressions() {
        let expr: Expr = "(x + 1) * (x + 1)".parse().unwrap();
        let dag = dependency_dag(&expr);
        let plus_nodes = dag.nodes.iter().filter(|node| node.expr == "x + 1").count();
        assert_eq!(plus_nodes, 1);
        let x_nodes = dag.nodes.iter().filter(|node| node.expr == "x").count();
        assert_eq!(x_nodes, 1);
    }

    #[test]
    fn symmetry_generators_are_exact() {
        let symmetric: Expr = "x*y + y*z + z*x".parse().unwrap();
        let generators = compute_variable_symmetries(&symmetric);
        assert!(!generators.is_empty());
        let asymmetric: Expr = "x^2 + y".parse().unwrap();
        assert!(compute_variable_symmetries(&asymmetric).is_empty());
    }

    #[test]
    fn equivalence_verdicts_are_guarded() {
        let (status, evidence) = check_symbolic_equivalence(
            &"(x + 1)^2".parse().unwrap(),
            &"x^2 + 2x + 1".parse().unwrap(),
        );
        assert_eq!(status, VerificationStatus::Candidate);
        assert_eq!(evidence.symbolic_check, Some(true));

        let (status, evidence) =
            check_symbolic_equivalence(&"x^2".parse().unwrap(), &"(x + 1)^2".parse().unwrap());
        assert_eq!(status, VerificationStatus::Refuted);
        assert_eq!(evidence.kind, "counterexample");

        let (status, _) =
            check_symbolic_equivalence(&"x + 1".parse().unwrap(), &"x + 2".parse().unwrap());
        assert_eq!(status, VerificationStatus::Refuted);

        let (status, evidence) = check_symbolic_equivalence(
            &"sin(x)^2".parse().unwrap(),
            &"1 - cos(x)^2".parse().unwrap(),
        );
        assert_eq!(status, VerificationStatus::Inconclusive);
        assert_eq!(evidence.symbolic_check, None);

        let (status, _) = check_symbolic_equivalence(&Expr::int(3), &Expr::int(3));
        assert_eq!(status, VerificationStatus::Candidate);
        let (status, _) = check_symbolic_equivalence(&Expr::int(3), &Expr::int(4));
        assert_eq!(status, VerificationStatus::Refuted);
    }

    #[test]
    fn poles_are_trial_points_and_domain_mismatches_refute() {
        // x/x simplifies to 1, but it is undefined at x = 0 while 1 is not:
        // the equivalence is conditional and must not be certified.
        let (status, evidence) = check_symbolic_equivalence(&"x/x".parse().unwrap(), &Expr::int(1));
        assert_eq!(status, VerificationStatus::Refuted);
        assert_eq!(evidence.symbolic_check, Some(false));
        assert_eq!(evidence.data.get("domain_mismatch"), Some(&json!(true)));

        // A shared domain hole is a conditional identity, not a refutation.
        let (status, _) =
            check_symbolic_equivalence(&"1/x".parse().unwrap(), &"1/x".parse().unwrap());
        assert_eq!(status, VerificationStatus::Candidate);
    }

    #[test]
    fn equation_domain_normalizes_residual() {
        let result = analyze("x^2 - 1 = (x - 1)(x + 1)");
        assert_eq!(result.domain, "equation");
        assert_eq!(result.canonical_form, "0 = 0");
        assert_eq!(result.metadata["lhs"], json!("x^2 - 1"));
    }

    #[test]
    fn comparison_domain_is_used_for_compare_with() {
        let result = parse_and_analyze(&AnalyzeStructureInput {
            expression: Some("(x + 1)^2".to_owned()),
            compare_with: Some("x^2 + 2x + 1".to_owned()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(result.verification_status, VerificationStatus::Candidate);
        assert_eq!(result.evidence.len(), 1);
        assert_eq!(result.evidence[0].kind, "symbolic_equivalence");
        assert!(
            result
                .mathematical_explanations
                .iter()
                .any(|text| text.contains("simplification"))
        );

        let undecided = parse_and_analyze(&AnalyzeStructureInput {
            expression: Some("sin(x)^2".to_owned()),
            compare_with: Some("1 - cos(x)^2".to_owned()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            undecided.verification_status,
            VerificationStatus::Inconclusive
        );
    }

    #[test]
    fn sequence_domain_parses_literals_and_payloads() {
        let result = analyze("[1, 2/3, x + 1]");
        assert_eq!(result.domain, "sequence");
        assert_eq!(result.canonical_form, "[1, 2/3, x + 1]");
        assert_eq!(result.variables, vec!["x"]);
        assert_eq!(result.metadata["length"], json!(3));
        match result.parsed {
            ParsedStructure::Sequence(terms) => assert_eq!(terms.len(), 3),
            other => panic!("unexpected parse: {other:?}"),
        }
        let payload = JsonMap::from([("sequence".to_owned(), json!([3, 4, 5]))]);
        let result = parse_and_analyze(&AnalyzeStructureInput {
            payload,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(result.domain, "sequence");
    }

    #[test]
    fn recurrence_domain_handles_equations_and_coefficients() {
        let result = analyze("a(n+1) = a(n) + a(n-1)");
        assert_eq!(result.domain, "recurrence");
        assert_eq!(result.metadata["recurrence_calls"][0]["func"], json!("a"));
        assert!(matches!(result.parsed, ParsedStructure::Recurrence { .. }));

        let payload = JsonMap::from([("coefficients".to_owned(), json!([1, 1]))]);
        let result = parse_and_analyze(&AnalyzeStructureInput {
            payload,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(result.domain, "recurrence");
        assert_eq!(result.metadata["order"], json!(2));
        assert_eq!(result.variables, vec!["n"]);
    }

    #[test]
    fn matrix_domain_computes_shape_trace_and_determinant() {
        let result = analyze("[[1, 2], [3, 4]]");
        assert_eq!(result.domain, "matrix");
        assert_eq!(result.metadata["shape"], json!([2, 2]));
        assert_eq!(result.metadata["is_square"], json!(true));
        assert_eq!(result.metadata["is_symmetric"], json!(false));
        assert_eq!(result.metadata["trace"], json!("5"));
        assert_eq!(result.metadata["determinant"], json!("-2"));
        assert_eq!(result.operation_histogram["Entry"], 4);

        let symbolic = parse_and_analyze(&AnalyzeStructureInput {
            payload: JsonMap::from([("matrix".to_owned(), json!([["x", 1], [1, "x"]]))]),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(symbolic.domain, "matrix");
        assert_eq!(symbolic.variables, vec!["x"]);
        assert_eq!(symbolic.metadata["trace"], json!("2*x"));
        assert_eq!(symbolic.metadata["determinant"], json!("x^2 - 1"));
    }

    #[test]
    fn graph_domain_metadata() {
        let payload = JsonMap::from([
            ("edges".to_owned(), json!([[0, 1], [1, 2], [2, 0]])),
            ("nodes".to_owned(), json!([0, 1, 2])),
        ]);
        let result = parse_and_analyze(&AnalyzeStructureInput {
            payload,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(result.domain, "graph");
        assert_eq!(result.metadata["num_nodes"], json!(3));
        assert_eq!(result.metadata["num_edges"], json!(3));
        assert_eq!(result.metadata["degree_sequence"], json!([2, 2, 2]));
        assert_eq!(result.operation_histogram["Graph"], 1);
    }

    #[test]
    fn set_relation_domain_properties() {
        let payload = JsonMap::from([
            ("elements".to_owned(), json!([1, 2, 3])),
            (
                "pairs".to_owned(),
                json!([[1, 1], [2, 2], [3, 3], [1, 2], [2, 1]]),
            ),
        ]);
        let result = parse_and_analyze(&AnalyzeStructureInput {
            payload,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(result.domain, "set_relation");
        assert_eq!(result.metadata["reflexive"], json!(true));
        assert_eq!(result.metadata["symmetric"], json!(true));
        assert_eq!(result.metadata["antisymmetric"], json!(false));
        assert_eq!(result.metadata["transitive"], json!(true));
    }

    #[test]
    fn vanishing_trial_points_never_refute_a_non_constant_residual() {
        // This product vanishes at all nine exact trial values (0 included),
        // so no counterexample is found; a non-zero non-constant normal form
        // must still be reported INCONCLUSIVE, never REFUTED.
        let witness: Expr =
            "x*(x - 2)*(x - 3)*(x - 5)*(x - 7)*(x - 11/3)*(x + 3/2)*(x - 13/5)*(x + 5/7)"
                .parse()
                .unwrap();
        let (status, evidence) = check_symbolic_equivalence(&witness, &Expr::int(0));
        assert_eq!(status, VerificationStatus::Inconclusive);
        assert_eq!(evidence.symbolic_check, None);
        assert!(evidence.numerical_trials.unwrap() >= 1);
        assert_eq!(evidence.kind, "symbolic_equivalence");
    }

    #[test]
    fn invalid_inputs_are_rejected() {
        assert!(parse_and_analyze(&AnalyzeStructureInput::default()).is_err());
        let result = parse_and_analyze(&AnalyzeStructureInput {
            expression: Some("1 +".to_owned()),
            ..Default::default()
        });
        assert!(result.is_err());
        let result = parse_and_analyze(&AnalyzeStructureInput {
            expression: Some("[[1, 2], [3]]".to_owned()),
            domain: AnalyzeDomain::Matrix,
            ..Default::default()
        });
        assert!(result.is_err());
    }
}
