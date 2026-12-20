//! Module D: cross-domain analogy.
//!
//! Extracts domain-independent structural signatures across graphs, matrices,
//! permutation matrices, finite groups/Cayley tables, linear recurrences,
//! companion operators, posets/DAGs, and algebraic expressions. Computes
//! rigorous cross-domain alignments, classifies correspondences into
//! [`AlignmentClass`] (`EXACT_ISOMORPHISM`, `HOMOMORPHISM`,
//! `PARTIAL_CORRESPONDENCE`, `HEURISTIC_ANALOGY`, `SUPERFICIAL_RESEMBLANCE`),
//! and transfers plus independently validates a source claim in the target.
//!
//! Claim validation is deliberately guarded: an algebraic claim is `REFUTED`
//! only by an exact non-zero constant residual, and a non-constant symbolic
//! residual is reported as `INCONCLUSIVE`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use mathmind_core::AlignmentClass;
use mathmind_core::MathMindError;
use mathmind_core::VerificationStatus;
use mathmind_core::expr::{Expr, split_equation};
use mathmind_core::schemas::{
    CandidateResult, EvidenceItem, JsonMap, SuggestedOperation, TransferAnalogyInput,
};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, Zero};
use serde_json::{Value, json};

use crate::graph::Graph;
use crate::linalg::{self, Matrix};
use crate::polynomial::Poly;
use crate::support::{
    candidate_id, expr_symbols, json_map, json_number_rational, structural_fingerprint,
    substitute_symbols,
};

/// Graph-direction-preserving alignment triple `(classification, score, map)`.
type Alignment = (AlignmentClass, f64, BTreeMap<String, String>, Vec<String>);

/// Largest group order accepted for exact Cayley-table analysis.
pub const MAX_GROUP_ORDER: usize = 256;
/// Largest graph order for which a transitive closure is materialized.
pub const MAX_TRANSITIVE_CLOSURE_NODES: usize = 256;
/// Largest numerator/denominator degree accepted for a generating function.
pub const MAX_GENERATING_FUNCTION_DEGREE: usize = 32;

/// Domain-independent structural signature for cross-domain analogy.
#[derive(Clone, Debug, PartialEq)]
pub struct StructuralSignature {
    /// Detected domain label.
    pub domain: String,
    /// Number of structural elements (vertices, group order, recurrence order).
    pub size: usize,
    /// Operation arity.
    pub arity: usize,
    /// Commutativity, when meaningful.
    pub commutativity: Option<bool>,
    /// Associativity, when meaningful.
    pub associativity: Option<bool>,
    /// Identity element existence.
    pub has_identity: Option<bool>,
    /// Inverses existence.
    pub has_inverses: Option<bool>,
    /// 1-WL colour histogram.
    pub wl1_histogram: BTreeMap<String, usize>,
    /// 1-WL hash.
    pub wl1_hash: String,
    /// Spectral signature (exact characteristic polynomial, plus rounded
    /// eigenvalues for symmetric matrices).
    pub eigenvalue_signature: Vec<String>,
    /// Recurrence order, for companion operators.
    pub recurrence_order: Option<usize>,
    /// Characteristic roots (spectral signature for companion operators).
    pub characteristic_roots: Vec<String>,
    /// Sorted degree sequence rendered as strings.
    pub degree_sequence: Vec<String>,
    /// Domain-specific extras.
    pub extra: BTreeMap<String, Value>,
}

/// Concrete object backing a [`StructuralSignature`].
#[derive(Clone, Debug, PartialEq)]
pub enum AnalogyData {
    /// Graph with its exact adjacency matrix.
    Graph {
        /// Graph object.
        graph: Graph,
        /// Exact adjacency matrix.
        adjacency: Matrix,
        /// Sorted node labels.
        nodes: Vec<String>,
        /// Whether any edge weight differs from one.
        weighted: bool,
    },
    /// Matrix object (possibly a permutation or companion matrix).
    Matrix {
        /// Exact matrix.
        matrix: Matrix,
        /// Support graph used for WL-1.
        graph: Graph,
        /// Generated cyclic group when the matrix has finite multiplicative order.
        cyclic_group: Option<(Vec<String>, Vec<Vec<usize>>)>,
        /// First row when the matrix is companion-shaped.
        coefficients: Option<Vec<BigRational>>,
        /// Whether the matrix has entries outside `{0, 1}`.
        weighted: bool,
    },
    /// Finite group given by a Cayley table.
    Group {
        /// Element labels.
        elements: Vec<String>,
        /// Multiplication table of 0-based indices.
        table: Vec<Vec<usize>>,
        /// Identity index, when one exists.
        identity_index: Option<usize>,
        /// Element orders.
        element_orders: Vec<usize>,
    },
    /// Constant linear recurrence via its companion matrix.
    LinearRecurrence {
        /// Coefficients `[c_1, ..., c_k]`.
        coefficients: Vec<BigRational>,
        /// Companion matrix.
        matrix: Matrix,
        /// Support graph of the companion matrix.
        graph: Graph,
    },
    /// Partially ordered set / DAG (transitive closure).
    Poset {
        /// Transitive closure.
        graph: Graph,
        /// Original relation.
        raw: Graph,
        /// Sorted node labels.
        nodes: Vec<String>,
    },
    /// Algebraic expression with its AST graph.
    Algebraic {
        /// Residual expression.
        expr: Expr,
        /// Free symbols, sorted.
        symbols: Vec<String>,
        /// AST graph.
        graph: Graph,
    },
    /// Markov chain with a row-stochastic transition matrix.
    MarkovChain {
        /// Exact transition matrix (every row is a probability distribution).
        matrix: Matrix,
        /// Directed weighted graph: `state_i -> state_j` has weight `P_ij`.
        graph: Graph,
        /// Unique stationary distribution, when the chain has one.
        stationary: Option<Vec<BigRational>>,
        /// Period of an irreducible chain.
        period: Option<usize>,
    },
    /// Rational generating function `P(x)/Q(x)`.
    GeneratingFunction {
        /// Numerator coefficients.
        numerator: Vec<BigRational>,
        /// Denominator coefficients.
        denominator: Vec<BigRational>,
        /// Recurrence `a_n = sum c_k*a_(n-k)` implied by `Q`.
        recurrence: Vec<BigRational>,
        /// Initial terms `a_0 ..`.
        initial_terms: Vec<BigRational>,
    },
}

impl AnalogyData {
    fn graph(&self) -> Option<&Graph> {
        match self {
            Self::Graph { graph, .. }
            | Self::Matrix { graph, .. }
            | Self::LinearRecurrence { graph, .. }
            | Self::MarkovChain { graph, .. }
            | Self::Poset { graph, .. }
            | Self::Algebraic { graph, .. } => Some(graph),
            Self::Group { .. } | Self::GeneratingFunction { .. } => None,
        }
    }

    fn group(&self) -> Option<(&[String], &[Vec<usize>])> {
        match self {
            Self::Group {
                elements, table, ..
            } => Some((elements, table)),
            Self::Matrix {
                cyclic_group: Some((elements, table)),
                ..
            } => Some((elements, table)),
            _ => None,
        }
    }

    fn matrix(&self) -> Option<&Matrix> {
        match self {
            Self::Matrix { matrix, .. }
            | Self::LinearRecurrence { matrix, .. }
            | Self::MarkovChain { matrix, .. } => Some(matrix),
            Self::Graph { adjacency, .. } => Some(adjacency),
            _ => None,
        }
    }

    fn expression(&self) -> Option<(&Expr, &[String])> {
        match self {
            Self::Algebraic { expr, symbols, .. } => Some((expr, symbols)),
            _ => None,
        }
    }

    fn weighted(&self) -> bool {
        match self {
            Self::Graph { weighted, .. } | Self::Matrix { weighted, .. } => *weighted,
            Self::MarkovChain { matrix, .. } => matrix
                .iter()
                .flatten()
                .any(|value| *value != BigRational::zero() && *value != BigRational::one()),
            _ => false,
        }
    }
}

/// Result returned by the cross-domain analogy engine.
#[derive(Clone, Debug, PartialEq)]
pub struct AnalogyTransferResult {
    /// Structural classification.
    pub classification: AlignmentClass,
    /// Similarity score in `[0, 1]`.
    pub similarity_score: f64,
    /// Source signature.
    pub source_signature: StructuralSignature,
    /// Target signature.
    pub target_signature: StructuralSignature,
    /// Element mapping when a correspondence was established.
    pub mapping: BTreeMap<String, String>,
    /// Claim transfer verdict, when a claim was supplied.
    pub claim_transfer_status: Option<VerificationStatus>,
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
}

// ---------------------------------------------------------------------------
// Exact matrix helpers
// ---------------------------------------------------------------------------

fn rational(value: i64) -> BigRational {
    BigRational::from_integer(BigInt::from(value))
}

fn matrix_from_json(value: &Value) -> Result<Matrix, MathMindError> {
    let Value::Array(rows) = value else {
        return Err(MathMindError::unsupported_notation(
            "Matrix object must be a non-empty 2D list",
        ));
    };
    if rows.is_empty() {
        return Err(MathMindError::unsupported_notation(
            "Matrix object must be a non-empty 2D list",
        ));
    }
    let mut matrix = Vec::with_capacity(rows.len());
    for row in rows {
        let Value::Array(cells) = row else {
            return Err(MathMindError::unsupported_notation(
                "Matrix object must be a non-empty 2D list",
            ));
        };
        let mut parsed_row = Vec::with_capacity(cells.len());
        for cell in cells {
            let entry = match cell {
                Value::Number(number) => json_number_rational(number).ok_or_else(|| {
                    MathMindError::unsupported_notation(format!(
                        "Unsupported matrix entry {number}"
                    ))
                })?,
                Value::String(text) => {
                    let expr: Expr = text.parse()?;
                    expr.evaluate().map_err(|_| {
                        MathMindError::unsupported_notation(format!(
                            "Matrix entry {text:?} is not a constant rational expression"
                        ))
                    })?
                }
                other => {
                    return Err(MathMindError::unsupported_notation(format!(
                        "Unsupported matrix entry {other}"
                    )));
                }
            };
            parsed_row.push(entry);
        }
        matrix.push(parsed_row);
    }
    let width = matrix[0].len();
    if matrix.iter().any(|row| row.len() != width) {
        return Err(MathMindError::unsupported_notation(
            "Matrix rows must all have equal length",
        ));
    }
    Ok(matrix)
}

fn matrix_is_square(matrix: &Matrix) -> bool {
    !matrix.is_empty() && matrix.iter().all(|row| row.len() == matrix.len())
}

fn matrix_is_symmetric(matrix: &Matrix) -> bool {
    matrix_is_square(matrix)
        && matrix.iter().enumerate().all(|(i, row)| {
            row.iter()
                .enumerate()
                .all(|(j, value)| *value == matrix[j][i])
        })
}

/// Symmetry of a relation given by its adjacency matrix.
///
/// Missing entries count as zero, so ragged and empty matrices are handled
/// without panicking. A directed graph whose adjacency happens to be
/// symmetric is reported symmetric, unlike a plain `!directed` flag.
fn adjacency_is_symmetric(adjacency: &Matrix) -> bool {
    let zero = BigRational::zero();
    adjacency.iter().enumerate().all(|(i, row)| {
        row.iter().enumerate().all(|(j, value)| {
            adjacency
                .get(j)
                .and_then(|other| other.get(i))
                .unwrap_or(&zero)
                == value
        })
    })
}

fn matrix_is_permutation(matrix: &Matrix) -> bool {
    if !matrix_is_square(matrix) {
        return false;
    }
    for row in matrix {
        let ones = row
            .iter()
            .filter(|value| **value == BigRational::one())
            .count();
        if ones != 1
            || row
                .iter()
                .any(|value| *value != BigRational::zero() && *value != BigRational::one())
        {
            return false;
        }
    }
    let transposed = linalg::transpose(matrix);
    for row in &transposed {
        let sum: BigRational = row.iter().cloned().sum();
        if sum != BigRational::one() {
            return false;
        }
    }
    true
}

fn matrix_is_companion(matrix: &Matrix) -> bool {
    if !matrix_is_square(matrix) || matrix.len() < 2 {
        return false;
    }
    for (i, row) in matrix.iter().enumerate().skip(1) {
        for (j, value) in row.iter().enumerate() {
            let expected = if j == i - 1 {
                BigRational::one()
            } else {
                BigRational::zero()
            };
            if *value != expected {
                return false;
            }
        }
    }
    true
}

fn spectral_signature(matrix: &Matrix) -> Vec<String> {
    if !matrix_is_square(matrix)
        || matrix.is_empty()
        || matrix.len() > linalg::MAX_EXACT_MATRIX_DIMENSION
    {
        return Vec::new();
    }
    let mut signature: Vec<String> = linalg::charpoly_signature(matrix)
        .into_iter()
        .map(|coefficient| format!("cp:{coefficient}"))
        .collect();
    if matrix_is_symmetric(matrix) {
        for eigenvalue in linalg::jacobi_eigenvalues(matrix) {
            let rounded = (eigenvalue * 1e6).round() / 1e6;
            let cleaned = if rounded == 0.0 { 0.0 } else { rounded };
            signature.push(format!("ev:{cleaned:.6}"));
        }
    }
    signature
}

fn matrix_to_cyclic_group(
    matrix: &Matrix,
    max_order: usize,
) -> Option<(Vec<String>, Vec<Vec<usize>>)> {
    if !matrix_is_square(matrix) || matrix.len() > linalg::MAX_EXACT_MATRIX_DIMENSION {
        return None;
    }
    let n = matrix.len();
    let identity = linalg::identity(n);
    let mut current = identity.clone();
    for step in 1..=max_order {
        current = linalg::mul(&current, matrix);
        if current == identity {
            let elements: Vec<String> = (0..step).map(|k| format!("M^{k}")).collect();
            let table: Vec<Vec<usize>> = (0..step)
                .map(|i| (0..step).map(|j| (i + j) % step).collect())
                .collect();
            return Some((elements, table));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Group helpers
// ---------------------------------------------------------------------------

fn build_cyclic_group_table(n: usize) -> (Vec<String>, Vec<Vec<usize>>) {
    let elements: Vec<String> = (0..n).map(|i| i.to_string()).collect();
    let table: Vec<Vec<usize>> = (0..n)
        .map(|i| (0..n).map(|j| (i + j) % n).collect())
        .collect();
    (elements, table)
}

fn build_s3_table() -> (Vec<String>, Vec<Vec<usize>>) {
    let permutations: Vec<Vec<usize>> = permutations_of_indices(&[0, 1, 2]);
    let index_of = |permutation: &[usize]| -> usize {
        permutations
            .iter()
            .position(|candidate| candidate.as_slice() == permutation)
            .unwrap_or(0)
    };
    let elements: Vec<String> = permutations
        .iter()
        .map(|permutation| {
            permutation
                .iter()
                .map(|value| (value + 1).to_string())
                .collect::<String>()
        })
        .collect();
    let table: Vec<Vec<usize>> = (0..permutations.len())
        .map(|i| {
            (0..permutations.len())
                .map(|j| {
                    let composed: Vec<usize> = (0..3)
                        .map(|k| permutations[i][permutations[j][k]])
                        .collect();
                    index_of(&composed)
                })
                .collect()
        })
        .collect();
    (elements, table)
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

fn analyze_cayley_table(table: &[Vec<usize>]) -> (bool, bool, bool, bool, Option<usize>) {
    let n = table.len();
    if table.iter().any(|row| row.len() != n) || table.iter().flatten().any(|&entry| entry >= n) {
        return (false, false, false, false, None);
    }
    let commutative = (0..n).all(|i| (0..n).all(|j| table[i][j] == table[j][i]));
    let associative = (0..n)
        .all(|i| (0..n).all(|j| (0..n).all(|k| table[table[i][j]][k] == table[i][table[j][k]])));
    let identity_index = (0..n).find(|&e| (0..n).all(|x| table[e][x] == x && table[x][e] == x));
    let has_identity = identity_index.is_some();
    let has_inverses = identity_index.is_some_and(|identity| {
        (0..n).all(|x| (0..n).any(|y| table[x][y] == identity && table[y][x] == identity))
    });
    (
        commutative,
        associative,
        has_identity,
        has_inverses,
        identity_index,
    )
}

fn element_orders(table: &[Vec<usize>], identity: Option<usize>) -> Vec<usize> {
    let Some(identity) = identity else {
        return vec![0; table.len()];
    };
    let n = table.len();
    if identity >= n
        || table.iter().any(|row| row.len() != n)
        || table.iter().flatten().any(|&entry| entry >= n)
    {
        return vec![0; n];
    }
    (0..n)
        .map(|element| {
            let mut current = element;
            let mut order = 1;
            while current != identity && order <= n {
                current = table[current][element];
                order += 1;
            }
            order
        })
        .collect()
}

fn normalize_group_object(
    object: &JsonMap,
) -> Result<(Vec<String>, Vec<Vec<usize>>), MathMindError> {
    if let Some(Value::Array(raw_table)) = object.get("cayley_table") {
        if raw_table.is_empty() {
            return Err(MathMindError::unsupported_notation(
                "Group 'cayley_table' must be a non-empty 2D list",
            ));
        }
        let n = raw_table.len();
        if n > MAX_GROUP_ORDER {
            return Err(MathMindError::unsupported_notation(format!(
                "Group order {n} exceeds the supported bound {MAX_GROUP_ORDER}"
            )));
        }
        let mut rows: Vec<Vec<Value>> = Vec::with_capacity(n);
        for row in raw_table {
            let Value::Array(cells) = row else {
                return Err(MathMindError::unsupported_notation(
                    "Group 'cayley_table' must be square",
                ));
            };
            if cells.len() != n {
                return Err(MathMindError::unsupported_notation(
                    "Group 'cayley_table' must be square",
                ));
            }
            rows.push(cells.clone());
        }
        let elements: Vec<String> = match object.get("elements") {
            Some(Value::Array(elements)) if elements.len() == n => {
                elements.iter().map(crate::support::json_label).collect()
            }
            _ => (0..n).map(|index| index.to_string()).collect(),
        };
        let label_to_index: BTreeMap<String, usize> = elements
            .iter()
            .enumerate()
            .map(|(index, label)| (label.clone(), index))
            .collect();
        let mut table = Vec::with_capacity(n);
        for row in rows {
            let mut mapped = Vec::with_capacity(n);
            for cell in row {
                let label = crate::support::json_label(&cell);
                if let Some(&index) = label_to_index.get(&label) {
                    mapped.push(index);
                } else if let Some(index) =
                    cell.as_u64().and_then(|value| usize::try_from(value).ok())
                {
                    if index < n {
                        mapped.push(index);
                    } else {
                        return Err(MathMindError::unsupported_notation(format!(
                            "Cayley table entry {cell} is outside the group"
                        )));
                    }
                } else {
                    return Err(MathMindError::unsupported_notation(format!(
                        "Cayley table entry {cell} not found in group elements"
                    )));
                }
            }
            table.push(mapped);
        }
        return Ok((elements, table));
    }
    let group_name = object
        .get("group_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_uppercase();
    if let Some(rest) = group_name
        .strip_prefix("Z_")
        .or_else(|| group_name.strip_prefix("C_"))
    {
        if let Ok(order) = rest.parse::<usize>() {
            if (1..=20).contains(&order) {
                return Ok(build_cyclic_group_table(order));
            }
        }
    }
    match group_name.as_str() {
        "S_3" | "S3" | "D_3" | "D3" => return Ok(build_s3_table()),
        "V_4" | "V4" | "KLEIN_4" => {
            return Ok((
                vec![
                    "e".to_owned(),
                    "a".to_owned(),
                    "b".to_owned(),
                    "c".to_owned(),
                ],
                vec![
                    vec![0, 1, 2, 3],
                    vec![1, 0, 3, 2],
                    vec![2, 3, 0, 1],
                    vec![3, 2, 1, 0],
                ],
            ));
        }
        _ => {}
    }
    Err(MathMindError::unsupported_notation(
        "Group object must supply 'cayley_table' (2D list) or supported 'group_name'",
    ))
}

fn find_group_isomorphism(
    elements_a: &[String],
    table_a: &[Vec<usize>],
    elements_b: &[String],
    table_b: &[Vec<usize>],
) -> Option<BTreeMap<String, String>> {
    let n = table_a.len();
    if n != table_b.len() || n > 16 {
        return None;
    }
    let table_ok = |table: &[Vec<usize>]| {
        table.len() == n
            && table.iter().all(|row| row.len() == n)
            && table.iter().flatten().all(|&entry| entry < n)
    };
    if !table_ok(table_a) || !table_ok(table_b) {
        return None;
    }
    let (_, _, _, _, identity_a) = analyze_cayley_table(table_a);
    let (_, _, _, _, identity_b) = analyze_cayley_table(table_b);
    if identity_a.is_some() != identity_b.is_some() {
        return None;
    }
    let orders_a = element_orders(table_a, identity_a);
    let orders_b = element_orders(table_b, identity_b);
    let mut sorted_a = orders_a.clone();
    let mut sorted_b = orders_b.clone();
    sorted_a.sort_unstable();
    sorted_b.sort_unstable();
    if sorted_a != sorted_b {
        return None;
    }
    let mut mapping: Vec<Option<usize>> = vec![None; n];
    let mut used = vec![false; n];
    if let (Some(identity_a), Some(identity_b)) = (identity_a, identity_b) {
        mapping[identity_a] = Some(identity_b);
        used[identity_b] = true;
    }
    let mut order_indices: Vec<usize> = (0..n).filter(|&index| mapping[index].is_none()).collect();
    order_indices.sort_by_key(|&index| (0..n).filter(|&j| orders_b[j] == orders_a[index]).count());

    fn consistent(
        position: usize,
        candidate: usize,
        mapping: &[Option<usize>],
        table_a: &[Vec<usize>],
        table_b: &[Vec<usize>],
    ) -> bool {
        let n = mapping.len();
        for i in 0..n {
            let Some(mapped_i) = mapping[i] else {
                continue;
            };
            if let Some(mapped_product) = mapping[table_a[position][i]] {
                if table_b[candidate][mapped_i] != mapped_product {
                    return false;
                }
            }
            if let Some(mapped_product) = mapping[table_a[i][position]] {
                if table_b[mapped_i][candidate] != mapped_product {
                    return false;
                }
            }
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn backtrack(
        step: usize,
        order_indices: &[usize],
        orders_a: &[usize],
        orders_b: &[usize],
        mapping: &mut [Option<usize>],
        used: &mut [bool],
        table_a: &[Vec<usize>],
        table_b: &[Vec<usize>],
    ) -> bool {
        let n = mapping.len();
        if step == order_indices.len() {
            return (0..n).all(|i| {
                (0..n).all(|j| match (mapping[i], mapping[j]) {
                    (Some(mi), Some(mj)) => mapping[table_a[i][j]] == Some(table_b[mi][mj]),
                    _ => false,
                })
            });
        }
        let u = order_indices[step];
        for v in 0..n {
            if used[v] || orders_b[v] != orders_a[u] {
                continue;
            }
            if !consistent(u, v, mapping, table_a, table_b) {
                continue;
            }
            mapping[u] = Some(v);
            used[v] = true;
            if backtrack(
                step + 1,
                order_indices,
                orders_a,
                orders_b,
                mapping,
                used,
                table_a,
                table_b,
            ) {
                return true;
            }
            mapping[u] = None;
            used[v] = false;
        }
        false
    }

    if backtrack(
        0,
        &order_indices,
        &orders_a,
        &orders_b,
        &mut mapping,
        &mut used,
        table_a,
        table_b,
    ) {
        let mut result = BTreeMap::new();
        for (index, mapped) in mapping.iter().enumerate() {
            if let Some(mapped) = mapped {
                result.insert(elements_a[index].clone(), elements_b[*mapped].clone());
            }
        }
        Some(result)
    } else {
        None
    }
}

fn find_non_trivial_homomorphism(
    elements_a: &[String],
    table_a: &[Vec<usize>],
    elements_b: &[String],
    table_b: &[Vec<usize>],
) -> Option<BTreeMap<String, String>> {
    let na = table_a.len();
    let nb = table_b.len();
    if na > 12 || nb > 12 {
        return None;
    }
    let table_ok = |table: &[Vec<usize>], size: usize| {
        table.len() == size
            && table.iter().all(|row| row.len() == size)
            && table.iter().flatten().all(|&entry| entry < size)
    };
    if !table_ok(table_a, na) || !table_ok(table_b, nb) {
        return None;
    }
    let (_, _, _, _, identity_a) = analyze_cayley_table(table_a);
    let (_, _, _, _, identity_b) = analyze_cayley_table(table_b);
    let (Some(identity_a), Some(identity_b)) = (identity_a, identity_b) else {
        return None;
    };
    let mut mapping: Vec<Option<usize>> = vec![None; na];
    mapping[identity_a] = Some(identity_b);
    let remaining: Vec<usize> = (0..na).filter(|&index| index != identity_a).collect();

    fn backtrack(
        step: usize,
        remaining: &[usize],
        mapping: &mut [Option<usize>],
        table_a: &[Vec<usize>],
        table_b: &[Vec<usize>],
        nb: usize,
    ) -> bool {
        let na = mapping.len();
        if step == remaining.len() {
            let images: BTreeSet<usize> = mapping.iter().flatten().copied().collect();
            if images.len() <= 1 {
                return false;
            }
            return (0..na).all(|i| {
                (0..na).all(|j| match (mapping[i], mapping[j]) {
                    (Some(mi), Some(mj)) => mapping[table_a[i][j]] == Some(table_b[mi][mj]),
                    _ => false,
                })
            });
        }
        let u = remaining[step];
        for v in 0..nb {
            mapping[u] = Some(v);
            let mut ok = true;
            for i in 0..na {
                let (Some(mapped_i), Some(mapped_product)) = (mapping[i], mapping[table_a[u][i]])
                else {
                    continue;
                };
                if table_b[v][mapped_i] != mapped_product {
                    ok = false;
                    break;
                }
                if let Some(mapped_left) = mapping[table_a[i][u]] {
                    if table_b[mapped_i][v] != mapped_left {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && backtrack(step + 1, remaining, mapping, table_a, table_b, nb) {
                return true;
            }
            mapping[u] = None;
        }
        false
    }

    if backtrack(0, &remaining, &mut mapping, table_a, table_b, nb) {
        let mut result = BTreeMap::new();
        for (index, mapped) in mapping.iter().enumerate() {
            if let Some(mapped) = mapped {
                result.insert(elements_a[index].clone(), elements_b[*mapped].clone());
            }
        }
        Some(result)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Jordan blocks
// ---------------------------------------------------------------------------

fn matrix_without_eigenvalue(matrix: &Matrix, eigenvalue: &BigRational) -> Matrix {
    let mut shifted = matrix.clone();
    for (index, row) in shifted.iter_mut().enumerate() {
        row[index] -= eigenvalue;
    }
    shifted
}

/// Multiset of `(eigenvalue, block size)` from an exact Jordan form.
///
/// Only matrices whose characteristic polynomial splits into rational linear
/// factors are handled; otherwise `None` is returned.
pub fn jordan_blocks(matrix: &Matrix) -> Option<Vec<(String, usize)>> {
    if !matrix_is_square(matrix) || matrix.len() > linalg::MAX_EXACT_MATRIX_DIMENSION {
        return None;
    }
    let n = matrix.len();
    let coefficients = linalg::charpoly(matrix)?;
    let roots = linalg::rational_roots(&coefficients)?;
    let mut blocks: Vec<(String, usize)> = Vec::new();
    for (root, multiplicity) in roots {
        if multiplicity == 0 {
            continue;
        }
        let shifted = matrix_without_eigenvalue(matrix, &root);
        let mut nullities = vec![0usize];
        let mut power = linalg::identity(n);
        for _ in 0..multiplicity {
            power = linalg::mul(&power, &shifted);
            nullities.push(n - linalg::rank(&power));
        }
        let at_least: Vec<usize> = nullities[1..]
            .iter()
            .enumerate()
            .map(|(index, &nullity)| nullity - nullities[index])
            .collect();
        for size in (1..=multiplicity).rev() {
            let exact = at_least[size - 1] - at_least.get(size).copied().unwrap_or(0);
            for _ in 0..exact {
                blocks.push((root.to_string(), size));
            }
        }
    }
    blocks.sort();
    Some(blocks)
}

// ---------------------------------------------------------------------------
// Object extraction
// ---------------------------------------------------------------------------

fn detect_object_domain(object: &JsonMap) -> Result<String, MathMindError> {
    let explicit = object
        .get("domain")
        .or_else(|| object.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_lowercase();
    const KNOWN: &[&str] = &[
        "graph",
        "matrix",
        "permutation_matrix",
        "adjacency_matrix",
        "group",
        "linear_recurrence",
        "recurrence",
        "companion_operator",
        "poset",
        "dag",
        "algebraic",
        "expression",
        "markov_chain",
        "stochastic_matrix",
        "generating_function",
    ];
    if KNOWN.contains(&explicit.as_str()) {
        return Ok(explicit);
    }
    if object.contains_key("cayley_table") || object.contains_key("group_name") {
        return Ok("group".to_owned());
    }
    if object.contains_key("transition_matrix") {
        return Ok("markov_chain".to_owned());
    }
    if object.contains_key("generating_function")
        || (object.contains_key("numerator") && object.contains_key("denominator"))
    {
        return Ok("generating_function".to_owned());
    }
    if object.contains_key("coefficients") {
        return Ok("linear_recurrence".to_owned());
    }
    if object.contains_key("pairs") || object.contains_key("relations") {
        return Ok("poset".to_owned());
    }
    if object.contains_key("edges")
        || object.contains_key("adjacency")
        || object.contains_key("adjacency_matrix")
    {
        if object
            .get("directed")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            && object
                .get("is_dag")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            return Ok("dag".to_owned());
        }
        return Ok("graph".to_owned());
    }
    if let Some(raw_matrix) = object.get("matrix") {
        let matrix = matrix_from_json(raw_matrix)?;
        if matrix_is_permutation(&matrix) {
            return Ok("permutation_matrix".to_owned());
        }
        if matrix_is_companion(&matrix) {
            return Ok("companion_operator".to_owned());
        }
        return Ok("matrix".to_owned());
    }
    if object.contains_key("expression") {
        return Ok("algebraic".to_owned());
    }
    Err(MathMindError::unsupported_notation(
        "Could not detect domain of analogy object",
    ))
}

fn graph_from_object(object: &JsonMap) -> Result<Graph, MathMindError> {
    let directed = object
        .get("directed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut graph = Graph::new(directed);
    if let Some(Value::Array(nodes)) = object.get("nodes") {
        for node in nodes {
            graph.add_node(crate::support::json_label(node));
        }
    }
    if let Some(Value::Array(edges)) = object.get("edges") {
        for edge in edges {
            let Value::Array(parts) = edge else {
                return Err(MathMindError::unsupported_notation(
                    "Each graph edge must be a 2-tuple (u, v) or 3-tuple (u, v, w)",
                ));
            };
            match parts.as_slice() {
                [u, v] => graph.add_unweighted_edge(
                    crate::support::json_label(u),
                    crate::support::json_label(v),
                ),
                [u, v, w] => {
                    let weight = crate::graph::json_to_rational(w).ok_or_else(|| {
                        MathMindError::unsupported_notation(format!(
                            "Unsupported graph edge weight {w}"
                        ))
                    })?;
                    graph.add_edge(
                        crate::support::json_label(u),
                        crate::support::json_label(v),
                        weight,
                    );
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
    let adjacency = object
        .get("adjacency")
        .or_else(|| object.get("adjacency_matrix"));
    if let Some(raw) = adjacency {
        let matrix = matrix_from_json(raw)?;
        return Ok(crate::graph::from_adjacency(&matrix, directed));
    }
    Ok(graph)
}

fn degree_labels(graph: &Graph, nodes: &[String]) -> Vec<String> {
    if graph.is_directed() {
        let mut pairs: Vec<(usize, usize)> = nodes
            .iter()
            .map(|node| (graph.in_degree(node), graph.out_degree(node)))
            .collect();
        pairs.sort_unstable();
        pairs
            .into_iter()
            .map(|(in_degree, out_degree)| format!("{in_degree}:{out_degree}"))
            .collect()
    } else {
        let mut degrees: Vec<usize> = nodes.iter().map(|node| graph.degree(node)).collect();
        degrees.sort_unstable();
        degrees
            .into_iter()
            .map(|degree| degree.to_string())
            .collect()
    }
}

fn extra_map(entries: Vec<(&str, Value)>) -> BTreeMap<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

/// Zero-padded state label so lexicographic order matches index order.
fn state_label(index: usize, count: usize) -> String {
    let width = count.saturating_sub(1).to_string().len().max(1);
    format!("state_{index:0width$}")
}

/// Unique stationary distribution of a stochastic matrix, when it exists.
///
/// Solves `pi*P = pi` with `sum(pi) = 1` through an exact nullspace of
/// `P^T - I`. Returns `None` when the nullspace is not one-dimensional (several
/// closed classes) or when the basis vector cannot be normalized to a
/// non-negative distribution.
fn stationary_distribution(matrix: &Matrix) -> Option<Vec<BigRational>> {
    if !matrix_is_square(matrix) || matrix.is_empty() {
        return None;
    }
    if matrix.len() > linalg::MAX_EXACT_MATRIX_DIMENSION {
        return None;
    }
    let mut system = linalg::transpose(matrix);
    for (index, row) in system.iter_mut().enumerate() {
        if let Some(entry) = row.get_mut(index) {
            *entry -= BigRational::one();
        }
    }
    let basis = linalg::nullspace(&system);
    if basis.len() != 1 {
        return None;
    }
    let vector = basis.first()?;
    let sum: BigRational = vector.iter().cloned().sum();
    if sum.is_zero() {
        return None;
    }
    let sign = if sum.is_negative() {
        -BigRational::one()
    } else {
        BigRational::one()
    };
    let normalized: Vec<BigRational> = vector.iter().map(|value| value * &sign / &sum).collect();
    if normalized.iter().any(|value| value.is_negative()) {
        return None;
    }
    Some(normalized)
}

/// Period of a strongly connected directed graph: the gcd of all cycle
/// lengths, computed from a BFS level function as
/// `gcd(level(u) + 1 - level(v))` over edges.
fn markov_period(graph: &Graph) -> Option<usize> {
    if graph.node_count() == 0 || !is_strongly_connected(graph) {
        return None;
    }
    let root = graph.nodes().first()?.clone();
    let mut level: BTreeMap<String, usize> = BTreeMap::from([(root.clone(), 0)]);
    let mut queue = VecDeque::from([root]);
    while let Some(node) = queue.pop_front() {
        let Some(current) = level.get(&node).copied() else {
            continue;
        };
        for successor in graph.neighbors(&node) {
            if !level.contains_key(&successor) {
                level.insert(successor.clone(), current + 1);
                queue.push_back(successor);
            }
        }
    }
    let mut period = 0usize;
    for (u, v, _) in graph.edges() {
        let (Some(level_u), Some(level_v)) = (level.get(&u), level.get(&v)) else {
            continue;
        };
        period = gcd_usize(period, (level_u + 1).abs_diff(*level_v));
    }
    Some(if period == 0 { 1 } else { period })
}

fn gcd_usize(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let remainder = a % b;
        a = b;
        b = remainder;
    }
    a
}

/// Parse a JSON list of exact rationals (numbers or rational expressions).
fn rational_coefficient_list(
    value: Option<&Value>,
    name: &str,
) -> Result<Vec<BigRational>, MathMindError> {
    let Some(Value::Array(items)) = value else {
        return Err(MathMindError::unsupported_notation(format!(
            "Generating function requires a '{name}' coefficient list"
        )));
    };
    let mut coefficients = Vec::with_capacity(items.len());
    for item in items {
        let parsed = match item {
            Value::Number(number) => json_number_rational(number),
            Value::String(text) => text
                .parse::<Expr>()
                .ok()
                .and_then(|expr| expr.evaluate().ok()),
            _ => None,
        };
        let Some(parsed) = parsed else {
            return Err(MathMindError::unsupported_notation(format!(
                "Generating-function coefficient {item} is not an exact rational"
            )));
        };
        coefficients.push(parsed);
    }
    Ok(coefficients)
}

fn extract_object_bundle(
    object: &JsonMap,
) -> Result<(StructuralSignature, AnalogyData), MathMindError> {
    let raw_domain = detect_object_domain(object)?;

    if raw_domain == "graph" {
        let graph = graph_from_object(object)?;
        let nodes = graph.nodes();
        let adjacency = graph.adjacency_matrix(&nodes);
        let (histogram, hash) = graph.wl1(3);
        let degree_sequence = degree_labels(&graph, &nodes);
        let signature = StructuralSignature {
            domain: "graph".to_owned(),
            size: graph.node_count(),
            arity: 2,
            commutativity: Some(adjacency_is_symmetric(&adjacency)),
            associativity: None,
            has_identity: None,
            has_inverses: None,
            wl1_histogram: histogram,
            wl1_hash: hash,
            eigenvalue_signature: spectral_signature(&adjacency),
            recurrence_order: None,
            characteristic_roots: Vec::new(),
            degree_sequence,
            extra: extra_map(vec![
                ("directed", json!(graph.is_directed())),
                ("num_edges", json!(graph.edge_count())),
                ("weighted", json!(graph.is_weighted())),
            ]),
        };
        let data = AnalogyData::Graph {
            graph,
            adjacency,
            nodes,
            weighted: signature.extra["weighted"] == json!(true),
        };
        return Ok((signature, data));
    }

    if matches!(raw_domain.as_str(), "markov_chain" | "stochastic_matrix") {
        let raw = object
            .get("transition_matrix")
            .or_else(|| object.get("matrix"))
            .ok_or_else(|| {
                MathMindError::unsupported_notation(
                    "Markov chain requires a 'transition_matrix' (or 'matrix')",
                )
            })?;
        let matrix = matrix_from_json(raw)?;
        if !matrix_is_square(&matrix) {
            return Err(MathMindError::unsupported_notation(
                "Markov transition matrix must be non-empty and square",
            ));
        }
        let n = matrix.len();
        if n > linalg::MAX_EXACT_MATRIX_DIMENSION {
            return Err(MathMindError::unsupported_notation(format!(
                "Markov transition matrix exceeds the {}-state exact cap",
                linalg::MAX_EXACT_MATRIX_DIMENSION
            )));
        }
        for (index, row) in matrix.iter().enumerate() {
            if row.iter().any(|value| value.is_negative()) {
                return Err(MathMindError::unsupported_notation(format!(
                    "Transition row {index} contains a negative probability"
                )));
            }
            let total: BigRational = row.iter().cloned().sum();
            if total != BigRational::one() {
                return Err(MathMindError::unsupported_notation(format!(
                    "Transition row {index} sums to {total}, not 1; a stochastic matrix is \
                     required"
                )));
            }
        }
        let mut graph = Graph::new(true);
        for index in 0..n {
            graph.add_node(state_label(index, n));
        }
        for (i, row) in matrix.iter().enumerate() {
            for (j, value) in row.iter().enumerate() {
                if !value.is_zero() {
                    graph.add_edge(state_label(i, n), state_label(j, n), value.clone());
                }
            }
        }
        let nodes = graph.nodes();
        let (histogram, hash) = graph.wl1(3);
        let stationary = stationary_distribution(&matrix);
        let irreducible = is_strongly_connected(&graph);
        let period = if irreducible {
            markov_period(&graph)
        } else {
            None
        };
        let determinant = linalg::determinant(&matrix);
        let signature = StructuralSignature {
            domain: "markov_chain".to_owned(),
            size: n,
            arity: 2,
            commutativity: Some(matrix_is_symmetric(&matrix)),
            associativity: Some(true),
            has_identity: Some(matrix == linalg::identity(n)),
            has_inverses: determinant.as_ref().map(|value| !value.is_zero()),
            wl1_histogram: histogram,
            wl1_hash: hash,
            eigenvalue_signature: spectral_signature(&matrix),
            recurrence_order: None,
            characteristic_roots: Vec::new(),
            degree_sequence: degree_labels(&graph, &nodes),
            extra: extra_map(vec![
                ("stochastic", json!(true)),
                ("irreducible", json!(irreducible)),
                ("aperiodic", json!(period == Some(1))),
                ("period", json!(period)),
                (
                    "stationary",
                    json!(stationary.as_ref().map(|distribution| {
                        distribution
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                    })),
                ),
            ]),
        };
        let data = AnalogyData::MarkovChain {
            matrix,
            graph,
            stationary,
            period,
        };
        return Ok((signature, data));
    }

    if raw_domain == "generating_function" {
        let nested = object.get("generating_function");
        let (numerator_value, denominator_value) = match nested {
            Some(Value::Object(inner)) => (inner.get("numerator"), inner.get("denominator")),
            _ => (object.get("numerator"), object.get("denominator")),
        };
        let numerator = rational_coefficient_list(numerator_value, "numerator")?;
        let denominator = rational_coefficient_list(denominator_value, "denominator")?;
        if denominator.is_empty() {
            return Err(MathMindError::unsupported_notation(
                "Generating function denominator must be non-empty",
            ));
        }
        if numerator.len() > MAX_GENERATING_FUNCTION_DEGREE + 1
            || denominator.len() > MAX_GENERATING_FUNCTION_DEGREE + 1
        {
            return Err(MathMindError::unsupported_notation(format!(
                "Generating function exceeds the degree-{MAX_GENERATING_FUNCTION_DEGREE} cap"
            )));
        }
        let Some(constant) = denominator.first().cloned() else {
            return Err(MathMindError::unsupported_notation(
                "Generating function denominator must be non-empty",
            ));
        };
        if constant.is_zero() {
            return Err(MathMindError::unsupported_notation(
                "Generating function denominator must satisfy Q(0) != 0",
            ));
        }
        let recurrence: Vec<BigRational> = denominator
            .iter()
            .skip(1)
            .map(|coefficient| -coefficient / &constant)
            .collect();
        let order = recurrence.len();
        let initial_terms = crate::number_theory::generating_function_coefficients(
            &numerator,
            &denominator,
            order.max(1),
        )
        .ok_or_else(|| {
            MathMindError::unsupported_notation(
                "Generating function coefficients exceed the exact extraction cap",
            )
        })?;
        let companion = if order == 0 {
            vec![vec![BigRational::zero()]]
        } else {
            let mut companion = vec![vec![BigRational::zero(); order]; order];
            for (column, coefficient) in recurrence.iter().enumerate() {
                companion[0][column] = coefficient.clone();
            }
            for row in 1..order {
                companion[row][row - 1] = BigRational::one();
            }
            companion
        };
        let mut support = Graph::new(true);
        for index in 0..companion.len() {
            support.add_node(index.to_string());
        }
        for (i, row) in companion.iter().enumerate() {
            for (j, value) in row.iter().enumerate() {
                if !value.is_zero() {
                    support.add_unweighted_edge(i.to_string(), j.to_string());
                }
            }
        }
        let (histogram, hash) = support.wl1(3);
        let nodes = support.nodes();
        let eigenvalues = spectral_signature(&companion);
        let signature = StructuralSignature {
            domain: "generating_function".to_owned(),
            size: order.max(1),
            arity: 1,
            commutativity: if order <= 1 { Some(true) } else { None },
            associativity: Some(true),
            has_identity: None,
            has_inverses: Some(true),
            wl1_histogram: histogram,
            wl1_hash: hash,
            eigenvalue_signature: eigenvalues.clone(),
            recurrence_order: Some(order),
            characteristic_roots: eigenvalues,
            degree_sequence: degree_labels(&support, &nodes),
            extra: extra_map(vec![
                (
                    "numerator",
                    json!(
                        numerator
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                    ),
                ),
                (
                    "denominator",
                    json!(
                        denominator
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                    ),
                ),
                (
                    "recurrence",
                    json!(
                        recurrence
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                    ),
                ),
                (
                    "initial_terms",
                    json!(
                        initial_terms
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                    ),
                ),
            ]),
        };
        let data = AnalogyData::GeneratingFunction {
            numerator,
            denominator,
            recurrence,
            initial_terms,
        };
        return Ok((signature, data));
    }

    if matches!(
        raw_domain.as_str(),
        "matrix" | "permutation_matrix" | "adjacency_matrix" | "companion_operator"
    ) && object.contains_key("matrix")
    {
        let matrix = matrix_from_json(object.get("matrix").unwrap_or(&Value::Null))?;
        let n = matrix.len();
        let m = matrix.first().map_or(0, Vec::len);
        let square = matrix_is_square(&matrix);
        let is_permutation = matrix_is_permutation(&matrix);
        let is_companion = matrix_is_companion(&matrix);
        let domain_label = if raw_domain == "permutation_matrix" || is_permutation {
            "permutation_matrix"
        } else if raw_domain == "companion_operator" || is_companion {
            "companion_operator"
        } else {
            "matrix"
        };
        let symmetric = square && matrix_is_symmetric(&matrix);
        let has_identity = square && matrix == linalg::identity(n);
        let determinant = if square && n <= linalg::MAX_EXACT_MATRIX_DIMENSION {
            linalg::determinant(&matrix)
        } else {
            None
        };
        let has_inverses = determinant.as_ref().map(|value| !value.is_zero());
        let eigenvalues = spectral_signature(&matrix);
        let support = if symmetric {
            Graph::new(false)
        } else {
            Graph::new(true)
        };
        let mut support = support;
        for index in 0..n.max(m) {
            support.add_node(index.to_string());
        }
        for (i, row) in matrix.iter().enumerate() {
            for (j, value) in row.iter().enumerate() {
                if value.is_zero() {
                    continue;
                }
                if !symmetric || i <= j {
                    support.add_unweighted_edge(i.to_string(), j.to_string());
                }
            }
        }
        let (histogram, hash) = support.wl1(3);
        let nodes = support.nodes();
        let degree_sequence = degree_labels(&support, &nodes);
        let cyclic_group = if is_permutation
            || (square
                && n <= 8
                && determinant
                    .as_ref()
                    .is_some_and(|value| (value.abs() - BigRational::one()).is_zero()))
        {
            matrix_to_cyclic_group(&matrix, 16)
        } else {
            None
        };
        let coefficients = if is_companion {
            Some(matrix[0].clone())
        } else {
            None
        };
        let mut extra = extra_map(vec![
            ("shape", json!([n, m])),
            (
                "det",
                determinant
                    .as_ref()
                    .map_or(Value::Null, |value| json!(value.to_string())),
            ),
            (
                "trace",
                if square {
                    json!(linalg::trace(&matrix).to_string())
                } else {
                    Value::Null
                },
            ),
        ]);
        if let Some((elements, _)) = &cyclic_group {
            extra.insert("generated_cyclic_order".to_owned(), json!(elements.len()));
        }
        let recurrence_order = if domain_label == "companion_operator" {
            Some(n)
        } else {
            None
        };
        let characteristic_roots = if is_companion {
            eigenvalues.clone()
        } else {
            Vec::new()
        };
        let signature = StructuralSignature {
            domain: domain_label.to_owned(),
            size: n,
            arity: if square { 2 } else { 1 },
            commutativity: if square { Some(symmetric) } else { None },
            associativity: Some(true),
            has_identity: Some(has_identity),
            has_inverses,
            wl1_histogram: histogram,
            wl1_hash: hash,
            eigenvalue_signature: eigenvalues,
            recurrence_order,
            characteristic_roots,
            degree_sequence,
            extra,
        };
        let weighted = matrix
            .iter()
            .flatten()
            .any(|value| *value != BigRational::zero() && *value != BigRational::one());
        let data = AnalogyData::Matrix {
            matrix,
            graph: support,
            cyclic_group,
            coefficients,
            weighted,
        };
        return Ok((signature, data));
    }

    if raw_domain == "group" {
        let (elements, table) = normalize_group_object(object)?;
        let n = elements.len();
        let (commutative, associative, has_identity, has_inverses, identity_index) =
            analyze_cayley_table(&table);
        let element_orders = element_orders(&table, identity_index);
        let mut commuting_graph = Graph::new(false);
        for index in 0..n {
            commuting_graph.add_node(index.to_string());
        }
        for i in 0..n {
            for j in i + 1..n {
                if table[i][j] == table[j][i] {
                    commuting_graph.add_unweighted_edge(i.to_string(), j.to_string());
                }
            }
        }
        let (histogram, hash) = commuting_graph.wl1(3);
        let mut sorted_orders = element_orders.clone();
        sorted_orders.sort_unstable();
        let degree_sequence = if element_orders.is_empty() {
            degree_labels(&commuting_graph, &commuting_graph.nodes())
        } else {
            sorted_orders.iter().map(ToString::to_string).collect()
        };
        let signature = StructuralSignature {
            domain: "group".to_owned(),
            size: n,
            arity: 2,
            commutativity: Some(commutative),
            associativity: Some(associative),
            has_identity: Some(has_identity),
            has_inverses: Some(has_inverses),
            wl1_histogram: histogram,
            wl1_hash: hash,
            eigenvalue_signature: Vec::new(),
            recurrence_order: None,
            characteristic_roots: Vec::new(),
            degree_sequence,
            extra: extra_map(vec![
                ("identity_index", json!(identity_index)),
                ("element_orders", json!(sorted_orders)),
            ]),
        };
        let data = AnalogyData::Group {
            elements,
            table,
            identity_index,
            element_orders,
        };
        return Ok((signature, data));
    }

    if matches!(
        raw_domain.as_str(),
        "linear_recurrence" | "recurrence" | "companion_operator"
    ) {
        let Some(Value::Array(raw_coefficients)) = object.get("coefficients") else {
            return Err(MathMindError::unsupported_notation(
                "Linear recurrence requires non-empty 'coefficients' list",
            ));
        };
        if raw_coefficients.is_empty() {
            return Err(MathMindError::unsupported_notation(
                "Linear recurrence requires non-empty 'coefficients' list",
            ));
        }
        let mut coefficients = Vec::with_capacity(raw_coefficients.len());
        for coefficient in raw_coefficients {
            let value = match coefficient {
                Value::Number(number) => json_number_rational(number),
                Value::String(text) => {
                    let expr: Expr = text.parse()?;
                    expr.evaluate().ok()
                }
                _ => None,
            }
            .ok_or_else(|| {
                MathMindError::unsupported_notation(format!(
                    "Recurrence coefficient {coefficient} is not an exact rational"
                ))
            })?;
            coefficients.push(value);
        }
        let k = coefficients.len();
        let mut companion = vec![vec![BigRational::zero(); k]; k];
        for (column, coefficient) in coefficients.iter().enumerate() {
            companion[0][column] = coefficient.clone();
        }
        for row in 1..k {
            companion[row][row - 1] = BigRational::one();
        }
        let eigenvalues = spectral_signature(&companion);
        let mut support = Graph::new(true);
        for index in 0..k {
            support.add_node(index.to_string());
        }
        for (i, row) in companion.iter().enumerate() {
            for (j, value) in row.iter().enumerate() {
                if !value.is_zero() {
                    support.add_unweighted_edge(i.to_string(), j.to_string());
                }
            }
        }
        let (histogram, hash) = support.wl1(3);
        let nodes = support.nodes();
        let degree_sequence = degree_labels(&support, &nodes);
        let signature = StructuralSignature {
            domain: "linear_recurrence".to_owned(),
            size: k,
            arity: 1,
            commutativity: if k <= 1 { Some(true) } else { None },
            associativity: Some(true),
            has_identity: None,
            has_inverses: Some(coefficients.last().is_some_and(|value| !value.is_zero())),
            wl1_histogram: histogram,
            wl1_hash: hash,
            eigenvalue_signature: eigenvalues.clone(),
            recurrence_order: Some(k),
            characteristic_roots: eigenvalues,
            degree_sequence,
            extra: extra_map(vec![(
                "coefficients",
                json!(
                    coefficients
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                ),
            )]),
        };
        let data = AnalogyData::LinearRecurrence {
            coefficients,
            matrix: companion,
            graph: support,
        };
        return Ok((signature, data));
    }

    if matches!(raw_domain.as_str(), "poset" | "dag") {
        let mut raw = Graph::new(true);
        if let Some(Value::Array(elements)) = object.get("elements") {
            for element in elements {
                raw.add_node(crate::support::json_label(element));
            }
        } else if let Some(Value::Array(nodes)) = object.get("nodes") {
            for node in nodes {
                raw.add_node(crate::support::json_label(node));
            }
        }
        let pairs = object
            .get("pairs")
            .or_else(|| object.get("relations"))
            .or_else(|| object.get("edges"));
        if let Some(Value::Array(pairs)) = pairs {
            for pair in pairs {
                let Value::Array(parts) = pair else {
                    return Err(MathMindError::unsupported_notation(
                        "Poset/DAG relation pairs must have 2 elements",
                    ));
                };
                if parts.len() != 2 {
                    return Err(MathMindError::unsupported_notation(
                        "Poset/DAG relation pairs must have 2 elements",
                    ));
                }
                raw.add_unweighted_edge(
                    crate::support::json_label(&parts[0]),
                    crate::support::json_label(&parts[1]),
                );
            }
        }
        let is_dag = is_acyclic(&raw);
        let mut strict = Graph::new(true);
        for node in raw.nodes() {
            strict.add_node(node);
        }
        for (u, v, _) in raw.edges() {
            if u != v {
                strict.add_unweighted_edge(u, v);
            }
        }
        let closure_applied =
            is_acyclic(&strict) && strict.node_count() <= MAX_TRANSITIVE_CLOSURE_NODES;
        let closure = if closure_applied {
            transitive_closure(&strict)
        } else {
            strict
        };
        let (histogram, hash) = closure.wl1(3);
        let nodes = closure.nodes();
        let adjacency = closure.adjacency_matrix(&nodes);
        let signature = StructuralSignature {
            domain: raw_domain.clone(),
            size: closure.node_count(),
            arity: 2,
            commutativity: Some(adjacency_is_symmetric(&adjacency)),
            associativity: Some(true),
            has_identity: Some(raw.nodes().iter().all(|node| raw.has_edge(node, node))),
            has_inverses: Some(false),
            wl1_histogram: histogram,
            wl1_hash: hash,
            eigenvalue_signature: spectral_signature(&adjacency),
            recurrence_order: None,
            characteristic_roots: Vec::new(),
            degree_sequence: degree_labels(&closure, &nodes),
            extra: extra_map(vec![
                ("is_acyclic", json!(is_dag)),
                ("transitive_edge_count", json!(closure.edge_count())),
                ("transitive_closure_completed", json!(closure_applied)),
            ]),
        };
        let data = AnalogyData::Poset {
            graph: closure,
            raw,
            nodes,
        };
        return Ok((signature, data));
    }

    // Algebraic expression.
    let expression_text = object
        .get("expression")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if expression_text.is_empty() {
        return Err(MathMindError::unsupported_notation(
            "Algebraic object requires non-empty 'expression'",
        ));
    }
    let (lhs_text, rhs_text) = split_equation(expression_text)?;
    let lhs: Expr = lhs_text.parse()?;
    let expr = match rhs_text {
        Some(rhs_text) => crate::support::subtract(&lhs, &rhs_text.parse()?),
        None => lhs,
    };
    let symbols: Vec<String> = expr_symbols(&expr).into_iter().collect();
    // Only report a definite `false` with concrete evidence: a non-zero
    // residual that is an exact polynomial (a non-zero constant included).
    // Non-constant symbolic residuals and expressions with a different
    // number of variables stay undecided instead of being called REFUTED.
    let commutativity = if symbols.len() == 2 {
        let swapped = substitute_symbols(
            &expr,
            &BTreeMap::from([
                (symbols[0].clone(), Expr::symbol(symbols[1].clone())),
                (symbols[1].clone(), Expr::symbol(symbols[0].clone())),
            ]),
        );
        let residual = crate::support::subtract(&swapped, &expr).simplify();
        if residual == Expr::int(0) {
            Some(true)
        } else if Poly::from_expr_auto(&residual).is_some_and(|poly| !poly.is_zero()) {
            Some(false)
        } else {
            None
        }
    } else {
        None
    };
    let mut ast_graph = Graph::new(true);
    fn add_ast(expr: &Expr, parent: Option<&str>, graph: &mut Graph, counter: &mut usize) {
        let id = format!("n_{}", *counter);
        *counter += 1;
        graph.add_node(id.clone());
        if let Some(parent) = parent {
            graph.add_unweighted_edge(parent.to_owned(), id.clone());
        }
        match expr {
            Expr::Number(_) | Expr::Symbol(_) => {}
            Expr::Unary { operand, .. } => add_ast(operand, Some(&id), graph, counter),
            Expr::Binary { lhs, rhs, .. } => {
                add_ast(lhs, Some(&id), graph, counter);
                add_ast(rhs, Some(&id), graph, counter);
            }
            Expr::Call { args, .. } => {
                for arg in args {
                    add_ast(arg, Some(&id), graph, counter);
                }
            }
        }
    }
    let mut counter = 0usize;
    add_ast(&expr, None, &mut ast_graph, &mut counter);
    let (histogram, hash) = ast_graph.wl1(3);
    let nodes = ast_graph.nodes();
    let signature = StructuralSignature {
        domain: "algebraic".to_owned(),
        size: ast_graph.node_count(),
        arity: symbols.len(),
        commutativity,
        associativity: None,
        has_identity: None,
        has_inverses: None,
        wl1_histogram: histogram,
        wl1_hash: hash,
        eigenvalue_signature: Vec::new(),
        recurrence_order: None,
        characteristic_roots: Vec::new(),
        degree_sequence: degree_labels(&ast_graph, &nodes),
        extra: extra_map(vec![("variables", json!(symbols))]),
    };
    let data = AnalogyData::Algebraic {
        expr,
        symbols,
        graph: ast_graph,
    };
    Ok((signature, data))
}

fn is_acyclic(graph: &Graph) -> bool {
    if !graph.is_directed() {
        return true;
    }
    // Kahn's algorithm on the directed graph.
    let nodes = graph.nodes();
    let mut indegree: BTreeMap<String, usize> = nodes
        .iter()
        .map(|node| (node.clone(), graph.in_degree(node)))
        .collect();
    let mut queue: VecDeque<String> = indegree
        .iter()
        .filter(|(_, degree)| **degree == 0)
        .map(|(node, _)| node.clone())
        .collect();
    let mut visited = 0usize;
    while let Some(node) = queue.pop_front() {
        visited += 1;
        for successor in graph.neighbors(&node) {
            if let Some(degree) = indegree.get_mut(&successor) {
                *degree = degree.saturating_sub(1);
                if *degree == 0 {
                    queue.push_back(successor);
                }
            }
        }
    }
    visited == nodes.len()
}

fn transitive_closure(graph: &Graph) -> Graph {
    let nodes = graph.nodes();
    let mut reachable: BTreeSet<(String, String)> =
        graph.edges().into_iter().map(|(u, v, _)| (u, v)).collect();
    for intermediate in &nodes {
        for start in &nodes {
            for end in &nodes {
                if reachable.contains(&(start.clone(), intermediate.clone()))
                    && reachable.contains(&(intermediate.clone(), end.clone()))
                {
                    reachable.insert((start.clone(), end.clone()));
                }
            }
        }
    }
    let mut closure = Graph::new(true);
    for node in nodes {
        closure.add_node(node);
    }
    for (u, v) in reachable {
        closure.add_unweighted_edge(u, v);
    }
    closure
}

fn is_strongly_connected(graph: &Graph) -> bool {
    if graph.node_count() == 0 {
        return false;
    }
    let start = graph.nodes()[0].clone();
    if bfs_reach(&start, graph, true).len() != graph.node_count() {
        return false;
    }
    bfs_reach(&start, graph, false).len() == graph.node_count()
}

fn bfs_reach(start: &str, graph: &Graph, forward: bool) -> BTreeSet<String> {
    let mut seen = BTreeSet::from([start.to_owned()]);
    let mut queue = VecDeque::from([start.to_owned()]);
    while let Some(node) = queue.pop_front() {
        let next: Vec<String> = if forward {
            graph.neighbors(&node)
        } else {
            graph.predecessors(&node)
        };
        for neighbor in next {
            if seen.insert(neighbor.clone()) {
                queue.push_back(neighbor);
            }
        }
    }
    seen
}

// ---------------------------------------------------------------------------
// Alignment
// ---------------------------------------------------------------------------

fn expressions_equivalent(left: &Expr, right: &Expr) -> bool {
    if let (Some(left_poly), Some(right_poly)) =
        (Poly::from_expr_auto(left), Poly::from_expr_auto(right))
    {
        return left_poly.sub(&right_poly).is_zero();
    }
    let difference = crate::support::subtract(left, right);
    let symbols: Vec<String> = expr_symbols(&difference).into_iter().collect();
    let points: Vec<BTreeMap<String, BigRational>> = (0..3)
        .map(|offset| {
            symbols
                .iter()
                .enumerate()
                .map(|(index, symbol)| {
                    let value = ((offset + index) as i64 % 7) + 2;
                    (symbol.clone(), rational(value))
                })
                .collect()
        })
        .collect();
    for point in &points {
        let Some(left_value) = crate::support::eval_at(left, point) else {
            continue;
        };
        let Some(right_value) = crate::support::eval_at(right, point) else {
            continue;
        };
        if left_value != right_value {
            return false;
        }
    }
    difference.expand().simplify() == Expr::int(0)
}

fn compute_alignment(
    signature_source: &StructuralSignature,
    data_source: &AnalogyData,
    signature_target: &StructuralSignature,
    data_target: &AnalogyData,
) -> Alignment {
    let mut notes: Vec<String> = Vec::new();
    let graph_domains = ["graph", "matrix", "permutation_matrix", "poset", "dag"];

    // 1. Graph-ish correspondence.
    if let (Some(graph_source), Some(graph_target)) = (data_source.graph(), data_target.graph()) {
        if graph_domains.contains(&signature_source.domain.as_str())
            && graph_domains.contains(&signature_target.domain.as_str())
        {
            if graph_source.is_directed() == graph_target.is_directed()
                && graph_source.node_count() == graph_target.node_count()
                && graph_source.edge_count() == graph_target.edge_count()
            {
                if let Some(mapping) = graph_source.is_isomorphic_to(graph_target) {
                    if data_source.weighted() || data_target.weighted() {
                        notes.push(
                            "VF2 matched only the unweighted support/nonzero pattern; edge or \
                             matrix weights are not part of the matching, so this is a partial \
                             correspondence, not an exact isomorphism."
                                .to_owned(),
                        );
                        return (AlignmentClass::PartialCorrespondence, 0.8, mapping, notes);
                    }
                    notes.push(format!(
                        "Verified graph isomorphism between {} and {} on {} vertices.",
                        signature_source.domain,
                        signature_target.domain,
                        graph_source.node_count()
                    ));
                    return (AlignmentClass::ExactIsomorphism, 1.0, mapping, notes);
                }
                // The weighted isomorphism failed but the support may still
                // coincide: report a partial correspondence, never an exact
                // isomorphism, and keep the support mapping as evidence.
                if (data_source.weighted() || data_target.weighted())
                    && let Some(mapping) = graph_source.support_is_isomorphic_to(graph_target)
                {
                    notes.push(
                        "Unweighted support is isomorphic but edge/matrix weights differ; this \
                         is a partial correspondence only, not a weighted isomorphism."
                            .to_owned(),
                    );
                    return (AlignmentClass::PartialCorrespondence, 0.8, mapping, notes);
                }
            }
            if graph_source.is_directed() == graph_target.is_directed()
                && graph_source.node_count() > 0
                && graph_target.node_count() > 0
            {
                let (host, pattern) = if graph_target.node_count() >= graph_source.node_count() {
                    (graph_target, graph_source)
                } else {
                    (graph_source, graph_target)
                };
                if let Some(mapping) = host.subgraph_embedding(pattern) {
                    notes.push(
                        "Verified subgraph monomorphism/embedding between source and target \
                         structures."
                            .to_owned(),
                    );
                    return (AlignmentClass::Homomorphism, 0.78, mapping, notes);
                }
            }
        }
    }

    // 2. Group <-> group or group <-> cyclic permutation matrix.
    if let (Some((elements_source, table_source)), Some((elements_target, table_target))) =
        (data_source.group(), data_target.group())
    {
        if let Some(mapping) =
            find_group_isomorphism(elements_source, table_source, elements_target, table_target)
        {
            notes.push(format!(
                "Verified exact group isomorphism between {} and {} (order {}).",
                signature_source.domain,
                signature_target.domain,
                elements_source.len()
            ));
            return (AlignmentClass::ExactIsomorphism, 1.0, mapping, notes);
        }
        if let Some(mapping) = find_non_trivial_homomorphism(
            elements_source,
            table_source,
            elements_target,
            table_target,
        ) {
            notes
                .push("Discovered non-trivial structure-preserving group homomorphism.".to_owned());
            return (AlignmentClass::Homomorphism, 0.75, mapping, notes);
        }
    }

    // 3. Linear recurrence <-> companion operator / matrix.
    let recurrence_family = ["linear_recurrence", "companion_operator", "matrix"];
    if recurrence_family.contains(&signature_source.domain.as_str())
        && recurrence_family.contains(&signature_target.domain.as_str())
        && (signature_source.domain == "linear_recurrence"
            || signature_target.domain == "linear_recurrence"
            || signature_source.domain == "companion_operator"
            || signature_target.domain == "companion_operator")
    {
        if let (Some(matrix_source), Some(matrix_target)) =
            (data_source.matrix(), data_target.matrix())
        {
            let same_shape = matrix_source.len() == matrix_target.len()
                && matrix_source.first().map_or(0, Vec::len)
                    == matrix_target.first().map_or(0, Vec::len);
            if same_shape && matrix_source == matrix_target {
                let mapping = (0..matrix_source.len())
                    .map(|index| (format!("state_{index}"), format!("basis_{index}")))
                    .collect();
                notes.push(format!(
                    "Exact operator equivalence: recurrence companion matrix matches {}x{} \
                     matrix identically.",
                    matrix_target.len(),
                    matrix_target.first().map_or(0, Vec::len)
                ));
                return (AlignmentClass::ExactIsomorphism, 1.0, mapping, notes);
            }
            if same_shape {
                let charpoly_source = linalg::charpoly(matrix_source);
                let charpoly_target = linalg::charpoly(matrix_target);
                if charpoly_source.is_some() && charpoly_source == charpoly_target {
                    let blocks_source = jordan_blocks(matrix_source);
                    let blocks_target = jordan_blocks(matrix_target);
                    if blocks_source.is_some() && blocks_source == blocks_target {
                        let mapping = (0..blocks_source.as_ref().map_or(0, Vec::len))
                            .map(|index| {
                                (
                                    format!("jordan_block_{index}"),
                                    format!("jordan_block_{index}"),
                                )
                            })
                            .collect();
                        notes.push(
                            "Verified exact similarity: identical characteristic polynomial and \
                             identical Jordan block multiset."
                                .to_owned(),
                        );
                        return (AlignmentClass::ExactIsomorphism, 0.98, mapping, notes);
                    }
                }
            }
            if !signature_source.eigenvalue_signature.is_empty()
                && signature_source.eigenvalue_signature == signature_target.eigenvalue_signature
            {
                notes.push(
                    "Eigenvalue signatures agree (necessary but not sufficient for similarity) \
                     and no exact Jordan/rational canonical form match was established; this is \
                     a partial spectral correspondence only."
                        .to_owned(),
                );
                return (
                    AlignmentClass::PartialCorrespondence,
                    0.7,
                    BTreeMap::new(),
                    notes,
                );
            }
        }
    }

    // 3b. Markov chain / stochastic matrix <-> directed weighted graph.
    if is_markov(data_source) || is_markov(data_target) {
        let source_view = adjacency_view(data_source);
        let target_view = adjacency_view(data_target);
        if let (
            Some((source_matrix, source_graph, source_labels)),
            Some((target_matrix, target_graph, target_labels)),
        ) = (source_view, target_view)
        {
            if let Some((mapping, weights_match)) = matrix_correspondence(
                source_matrix,
                source_graph,
                &source_labels,
                target_matrix,
                target_graph,
                &target_labels,
            ) {
                if weights_match {
                    notes.push(
                        "Exact operator correspondence: the (row-stochastic) transition matrix \
                         equals the target weighted adjacency matrix under the displayed \
                         state-to-vertex bijection."
                            .to_owned(),
                    );
                    return (AlignmentClass::ExactIsomorphism, 1.0, mapping, notes);
                }
                notes.push(
                    "Support/topology is isomorphic but transition weights differ from the target \
                     adjacency weights; this is a partial correspondence, not an exact transfer."
                        .to_owned(),
                );
                return (AlignmentClass::PartialCorrespondence, 0.8, mapping, notes);
            }
        }
    }

    // 3c. Generating function <-> linear recurrence / generating function.
    if is_generating_function(data_source) || is_generating_function(data_target) {
        let source_view = recurrence_view(data_source);
        let target_view = recurrence_view(data_target);
        if let (Some(source_view), Some(target_view)) = (source_view, target_view) {
            let source_recurrence = trim_trailing_zeros(source_view.recurrence);
            let target_recurrence = trim_trailing_zeros(target_view.recurrence);
            if !source_recurrence.is_empty() && source_recurrence == target_recurrence {
                let order = source_recurrence.len();
                let mapping: BTreeMap<String, String> = (0..order)
                    .map(|index| {
                        if is_generating_function(data_source) {
                            (format!("a_{index}"), format!("state_{index}"))
                        } else {
                            (format!("state_{index}"), format!("a_{index}"))
                        }
                    })
                    .collect();
                notes.push(format!(
                    "Exact transfer: the normalized denominator recurrence matches on {order} \
                     coefficient(s); generating-function coefficients a_n correspond to \
                     recurrence states."
                ));
                return (AlignmentClass::ExactIsomorphism, 1.0, mapping, notes);
            }
            if !source_recurrence.is_empty() && source_recurrence.len() == target_recurrence.len() {
                notes.push(
                    "Both sides have the same recurrence order but different coefficients; \
                     partial correspondence only."
                        .to_owned(),
                );
                return (
                    AlignmentClass::PartialCorrespondence,
                    0.6,
                    BTreeMap::new(),
                    notes,
                );
            }
            if let (Some((source_num, source_den)), Some((target_num, target_den))) = (
                source_view.numerator.zip(source_view.denominator),
                target_view.numerator.zip(target_view.denominator),
            ) {
                if let (Some(left), Some(right)) = (
                    polynomial_product(source_num, target_den),
                    polynomial_product(target_num, source_den),
                ) {
                    if left == right {
                        let order = source_view
                            .initial
                            .len()
                            .max(target_view.initial.len())
                            .max(1);
                        let mapping: BTreeMap<String, String> = (0..order)
                            .map(|index| (format!("a_{index}"), format!("b_{index}")))
                            .collect();
                        notes.push(
                            "Exact rational-function equivalence verified by cross \
                             multiplication P1*Q2 = P2*Q1."
                                .to_owned(),
                        );
                        return (AlignmentClass::ExactIsomorphism, 1.0, mapping, notes);
                    }
                }
                let common = source_view
                    .initial
                    .iter()
                    .zip(target_view.initial)
                    .take_while(|(left, right)| left == right)
                    .count();
                if common >= 2 {
                    notes.push(format!(
                        "The generating functions agree on {common} initial coefficient(s) but \
                         are not the same rational function."
                    ));
                    return (
                        AlignmentClass::PartialCorrespondence,
                        0.6,
                        BTreeMap::new(),
                        notes,
                    );
                }
            }
        }
    }

    // 4. Algebraic <-> algebraic alpha-renaming isomorphism.
    if let (Some((expr_source, symbols_source)), Some((expr_target, symbols_target))) =
        (data_source.expression(), data_target.expression())
    {
        if symbols_source.len() == symbols_target.len() && symbols_source.len() <= 5 {
            let target_exprs: Vec<Expr> = symbols_target
                .iter()
                .map(|symbol| Expr::symbol(symbol.clone()))
                .collect();
            for permutation in permutations_of_exprs(&target_exprs) {
                let mapping: BTreeMap<String, Expr> = symbols_source
                    .iter()
                    .cloned()
                    .zip(permutation.iter().cloned())
                    .collect();
                let substituted = substitute_symbols(expr_source, &mapping);
                if expressions_equivalent(&substituted, expr_target) {
                    notes.push(
                        "Verified exact algebraic alpha-equivalence under variable bijection."
                            .to_owned(),
                    );
                    let label_mapping = symbols_source
                        .iter()
                        .cloned()
                        .zip(permutation.iter().map(ToString::to_string))
                        .collect();
                    return (AlignmentClass::ExactIsomorphism, 1.0, label_mapping, notes);
                }
            }
        }
    }

    // 5. Quantitative multi-feature comparison fallback.
    let mut checks = 0u32;
    let mut matches = 0f64;
    let mut matched_properties: Vec<&str> = Vec::new();
    for (name, source, target) in [
        (
            "commutativity",
            signature_source.commutativity,
            signature_target.commutativity,
        ),
        (
            "associativity",
            signature_source.associativity,
            signature_target.associativity,
        ),
        (
            "has_identity",
            signature_source.has_identity,
            signature_target.has_identity,
        ),
        (
            "has_inverses",
            signature_source.has_inverses,
            signature_target.has_inverses,
        ),
    ] {
        if let (Some(source), Some(target)) = (source, target) {
            checks += 1;
            if source == target {
                matches += 1.0;
                matched_properties.push(name);
            }
        }
    }
    if signature_source.wl1_hash == signature_target.wl1_hash && signature_source.size > 0 {
        matches += 2.0;
        checks += 2;
        matched_properties.push("wl1_hash");
    } else {
        checks += 1;
    }
    if !signature_source.eigenvalue_signature.is_empty()
        && !signature_target.eigenvalue_signature.is_empty()
    {
        checks += 2;
        if signature_source.eigenvalue_signature == signature_target.eigenvalue_signature {
            matches += 2.0;
            matched_properties.push("eigenvalue_signature");
        } else {
            let source_set: BTreeSet<&String> =
                signature_source.eigenvalue_signature.iter().collect();
            let target_set: BTreeSet<&String> =
                signature_target.eigenvalue_signature.iter().collect();
            if !source_set.is_disjoint(&target_set) {
                matches += 1.0;
                matched_properties.push("partial_spectrum");
            }
        }
    }
    if signature_source.size == signature_target.size {
        checks += 1;
        matches += 0.5;
        matched_properties.push("size");
    }
    let similarity = (matches / f64::from(checks.max(1)) * 10_000.0).round() / 10_000.0;
    if similarity >= 0.72 && matched_properties.len() >= 2 {
        notes.push(format!(
            "Partial structural correspondence on properties: {matched_properties:?}."
        ));
        return (
            AlignmentClass::PartialCorrespondence,
            similarity,
            BTreeMap::new(),
            notes,
        );
    }
    if similarity >= 0.45 {
        notes.push(format!(
            "Heuristic structural analogy with partial overlap on: {matched_properties:?}."
        ));
        return (
            AlignmentClass::HeuristicAnalogy,
            similarity,
            BTreeMap::new(),
            notes,
        );
    }
    notes.push(format!(
        "Superficial resemblance only (score={similarity}); structural invariants diverge \
         between {} and {}.",
        signature_source.domain, signature_target.domain
    ));
    (
        AlignmentClass::SuperficialResemblance,
        similarity,
        BTreeMap::new(),
        notes,
    )
}

/// Exact matrix plus a label for every row/column index.
fn adjacency_view(data: &AnalogyData) -> Option<(&Matrix, &Graph, Vec<String>)> {
    match data {
        AnalogyData::Graph {
            adjacency, graph, ..
        } => Some((adjacency, graph, graph.nodes())),
        AnalogyData::Matrix { matrix, graph, .. } => Some((
            matrix,
            graph,
            (0..matrix.len()).map(|index| index.to_string()).collect(),
        )),
        AnalogyData::MarkovChain { matrix, graph, .. } => {
            let count = matrix.len();
            Some((
                matrix,
                graph,
                (0..count).map(|index| state_label(index, count)).collect(),
            ))
        }
        _ => None,
    }
}

fn is_markov(data: &AnalogyData) -> bool {
    matches!(data, AnalogyData::MarkovChain { .. })
}

fn is_generating_function(data: &AnalogyData) -> bool {
    matches!(data, AnalogyData::GeneratingFunction { .. })
}

/// Match two square matrices up to a permutation of the index set.
///
/// The permutation is found from the unweighted support graphs (VF2), then
/// every entry is compared exactly. Returns the node bijection and whether all
/// weights agree.
fn matrix_correspondence(
    source_matrix: &Matrix,
    source_graph: &Graph,
    source_labels: &[String],
    target_matrix: &Matrix,
    target_graph: &Graph,
    target_labels: &[String],
) -> Option<(BTreeMap<String, String>, bool)> {
    let n = source_matrix.len();
    if n == 0
        || target_matrix.len() != n
        || source_labels.len() != n
        || target_labels.len() != n
        || source_matrix.iter().any(|row| row.len() != n)
        || target_matrix.iter().any(|row| row.len() != n)
    {
        return None;
    }
    let direct: BTreeMap<String, String> = source_labels
        .iter()
        .cloned()
        .zip(target_labels.iter().cloned())
        .collect();
    if source_matrix
        .iter()
        .zip(target_matrix)
        .all(|(left, right)| left == right)
    {
        return Some((direct, true));
    }
    if source_graph.node_count() != n
        || target_graph.node_count() != n
        || source_graph.is_directed() != target_graph.is_directed()
    {
        return None;
    }
    let mapping = source_graph.support_is_isomorphic_to(target_graph)?;
    let target_positions: BTreeMap<&str, usize> = target_labels
        .iter()
        .enumerate()
        .map(|(index, label)| (label.as_str(), index))
        .collect();
    let mut exact = true;
    for (i, row) in source_matrix.iter().enumerate() {
        let mapped_i = *target_positions.get(mapping.get(source_labels.get(i)?)?.as_str())?;
        for (j, value) in row.iter().enumerate() {
            let mapped_j = *target_positions.get(mapping.get(source_labels.get(j)?)?.as_str())?;
            let target_value = target_matrix.get(mapped_i)?.get(mapped_j)?;
            if value != target_value {
                exact = false;
            }
        }
    }
    Some((mapping, exact))
}

fn trim_trailing_zeros(coefficients: &[BigRational]) -> &[BigRational] {
    let end = coefficients
        .iter()
        .rposition(|coefficient| !coefficient.is_zero())
        .map_or(0, |position| position + 1);
    &coefficients[..end]
}

/// Exact polynomial product with a length cap (no silently dropped terms).
fn polynomial_product(left: &[BigRational], right: &[BigRational]) -> Option<Vec<BigRational>> {
    let length = left.len() + right.len();
    if length > 2 * (MAX_GENERATING_FUNCTION_DEGREE + 1) {
        return None;
    }
    let mut product = vec![BigRational::zero(); length.saturating_sub(1)];
    for (i, a) in left.iter().enumerate() {
        for (j, b) in right.iter().enumerate() {
            if let Some(entry) = product.get_mut(i + j) {
                *entry += a * b;
            }
        }
    }
    while product.last().is_some_and(BigRational::is_zero) {
        product.pop();
    }
    Some(product)
}

/// Common view of a linear recurrence, whether given directly or through a
/// generating function.
struct RecurrenceView<'a> {
    recurrence: &'a [BigRational],
    initial: &'a [BigRational],
    numerator: Option<&'a [BigRational]>,
    denominator: Option<&'a [BigRational]>,
}

fn recurrence_view(data: &AnalogyData) -> Option<RecurrenceView<'_>> {
    match data {
        AnalogyData::GeneratingFunction {
            numerator,
            denominator,
            recurrence,
            initial_terms,
        } => Some(RecurrenceView {
            recurrence,
            initial: initial_terms,
            numerator: Some(numerator),
            denominator: Some(denominator),
        }),
        AnalogyData::LinearRecurrence { coefficients, .. } => Some(RecurrenceView {
            recurrence: coefficients,
            initial: &[],
            numerator: None,
            denominator: None,
        }),
        _ => None,
    }
}

fn permutations_of_exprs(items: &[Expr]) -> Vec<Vec<Expr>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut result = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let mut rest = items.to_vec();
        rest.remove(index);
        for mut permutation in permutations_of_exprs(&rest) {
            permutation.insert(0, item.clone());
            result.push(permutation);
        }
    }
    result
}

// ---------------------------------------------------------------------------
// Claim validation
// ---------------------------------------------------------------------------

const NEGATION_TOKENS: &[&str] = &[
    "not", "non", "no", "never", "neither", "nor", "cannot", "isn't", "isnt", "doesn't", "doesnt",
];
const NEGATION_PREFIXES: &[&str] = &["non", "dis", "in", "un", "a"];

/// Return `true` if the claim asserts a predicate, `false` if it asserts its
/// negation, and `None` if no stem occurs.
///
/// Matching is token based, so `disconnected` never counts as `connected` and
/// `not commutative` flips polarity. `antisymmetric` is a different predicate,
/// not `not symmetric`, and is therefore left undecided.
pub fn claim_predicate(claim: &str, stems: &[&str]) -> Option<bool> {
    let text = claim.to_lowercase().replace(['-', '_'], " ");
    let tokens: Vec<&str> = text
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .filter(|token| !token.is_empty())
        .collect();
    for (index, token) in tokens.iter().enumerate() {
        for stem in stems {
            let Some(position) = token.find(&stem.to_lowercase()) else {
                continue;
            };
            let prefix = &token[..position];
            if prefix == "anti" {
                return None;
            }
            if NEGATION_PREFIXES.contains(&prefix) {
                return Some(false);
            }
            if index > 0 && NEGATION_TOKENS.contains(&tokens[index - 1]) {
                return Some(false);
            }
            return Some(true);
        }
    }
    None
}

fn finish_claim(
    claim: &str,
    holds: Option<bool>,
    negated: bool,
    positive_text: &str,
    negative_text: &str,
    counterexample: Option<Value>,
) -> (Option<bool>, String, Option<Value>) {
    let Some(holds) = holds else {
        return (
            None,
            format!("Claim '{claim}' could not be decided automatically."),
            None,
        );
    };
    let result = if negated { !holds } else { holds };
    let text = if negated {
        format!(
            "Claim '{claim}' {}: {}",
            if result { "holds" } else { "is REFUTED" },
            if holds { positive_text } else { negative_text }
        )
    } else if holds {
        positive_text.to_owned()
    } else {
        negative_text.to_owned()
    };
    (
        Some(result),
        text,
        if result { None } else { counterexample },
    )
}

/// Independently test a mathematical claim in a concrete domain object.
///
/// Returns `(holds, explanation, counterexample)`. A `None` verdict means the
/// claim could not be decided automatically (for example a non-constant
/// symbolic residual).
pub fn evaluate_claim_in_domain(
    claim: &str,
    signature: &StructuralSignature,
    data: &AnalogyData,
) -> (Option<bool>, String, Option<Value>) {
    let claim_text = claim.trim().to_lowercase();

    let polarity = claim_predicate(&claim_text, &["abelian", "commutativ"]);
    if let Some(polarity) = polarity {
        let negated = !polarity;
        let holds = signature.commutativity;
        if let Some(holds) = holds {
            let mut counterexample: Option<Value> = None;
            if !holds {
                counterexample = Some(json!({"domain": signature.domain}));
                match data {
                    AnalogyData::Group {
                        table, elements, ..
                    } => {
                        'outer: for i in 0..table.len() {
                            for j in 0..table.len() {
                                if table[i][j] != table[j][i] {
                                    counterexample = Some(json!({
                                        "a": elements[i],
                                        "b": elements[j],
                                        "ab": elements[table[i][j]],
                                        "ba": elements[table[j][i]],
                                    }));
                                    break 'outer;
                                }
                            }
                        }
                    }
                    _ => {
                        if let Some(matrix) = data.matrix() {
                            for (i, row) in matrix.iter().enumerate() {
                                for (j, value) in row.iter().enumerate() {
                                    if i < matrix.len()
                                        && j < matrix.len()
                                        && *value != matrix[j][i]
                                    {
                                        counterexample = Some(json!({
                                            "i": i,
                                            "j": j,
                                            "M_ij": value.to_string(),
                                            "M_ji": matrix[j][i].to_string(),
                                        }));
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let positive = format!("Commutativity holds in {}.", signature.domain);
            return finish_claim(
                claim,
                Some(holds),
                negated,
                &positive,
                &format!("Commutativity REFUTED in {}.", signature.domain),
                counterexample,
            );
        }
    }

    let polarity = claim_predicate(&claim_text, &["symmetric", "symmetry"]);
    if let Some(polarity) = polarity {
        let mut counterexample: Option<Value> = None;
        if signature.commutativity == Some(false) {
            if let Some(matrix) = data.matrix() {
                for (i, row) in matrix.iter().enumerate() {
                    for (j, value) in row.iter().enumerate() {
                        if i < matrix.len() && j < matrix.len() && *value != matrix[j][i] {
                            counterexample = Some(json!({
                                "i": i,
                                "j": j,
                                "M_ij": value.to_string(),
                                "M_ji": matrix[j][i].to_string(),
                            }));
                            break;
                        }
                    }
                }
            }
        }
        return finish_claim(
            claim,
            signature.commutativity,
            !polarity,
            &format!("Symmetry holds in {}.", signature.domain),
            &format!("Symmetry REFUTED in {}.", signature.domain),
            counterexample,
        );
    }

    let polarity = claim_predicate(&claim_text, &["associativ"]);
    if let Some(polarity) = polarity {
        let mut counterexample: Option<Value> = None;
        if signature.associativity == Some(false) {
            if let AnalogyData::Group {
                table, elements, ..
            } = data
            {
                'outer: for i in 0..table.len() {
                    for j in 0..table.len() {
                        for k in 0..table.len() {
                            if table[table[i][j]][k] != table[i][table[j][k]] {
                                counterexample = Some(json!({
                                    "a": elements[i],
                                    "b": elements[j],
                                    "c": elements[k],
                                    "(ab)c": elements[table[table[i][j]][k]],
                                    "a(bc)": elements[table[i][table[j][k]]],
                                }));
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
        return finish_claim(
            claim,
            signature.associativity,
            !polarity,
            &format!("Associativity holds in {}.", signature.domain),
            &format!("Associativity REFUTED in {}.", signature.domain),
            counterexample,
        );
    }

    let polarity = claim_predicate(&claim_text, &["bipartite"]);
    if let Some(polarity) = polarity {
        if let Some(graph) = data.graph() {
            if graph.is_directed() {
                return (
                    None,
                    format!(
                        "Bipartiteness is only evaluated for undirected graphs (got directed {}).",
                        signature.domain
                    ),
                    None,
                );
            }
            if graph.is_bipartite() {
                return finish_claim(
                    claim,
                    Some(true),
                    !polarity,
                    "Graph is bipartite (2-colorable).",
                    "Graph is bipartite (2-colorable).",
                    None,
                );
            }
            let odd = graph.odd_cycle();
            let counterexample = match &odd {
                Some(edges) => json!({"odd_cycle": edges}),
                None => json!({"num_nodes": graph.node_count()}),
            };
            return finish_claim(
                claim,
                Some(false),
                !polarity,
                "Graph is bipartite (2-colorable).",
                if odd.is_some() {
                    "Graph is NOT bipartite (contains an odd cycle)."
                } else {
                    "Graph is NOT bipartite."
                },
                Some(counterexample),
            );
        }
    }

    let polarity = claim_predicate(&claim_text, &["connected"]);
    if let Some(polarity) = polarity {
        if let Some(graph) = data.graph() {
            let mut counterexample: Option<Value> = None;
            let holds: Option<bool>;
            let negative_text: String;
            if graph.node_count() == 0 {
                holds = Some(false);
                negative_text = "Empty graph is not connected (vacuous convention).".to_owned();
            } else if graph.is_directed() {
                if claim_text.contains("strongly") {
                    holds = Some(is_strongly_connected(graph));
                } else {
                    let components = graph.components();
                    holds = Some(components.len() == 1);
                    if holds == Some(false) {
                        counterexample = Some(json!({"components": components}));
                    }
                }
                negative_text = "Graph is disconnected.".to_owned();
            } else {
                let components = graph.components();
                holds = Some(components.len() == 1);
                if holds == Some(false) {
                    counterexample = Some(json!({"components": components}));
                }
                negative_text = "Graph is disconnected.".to_owned();
            }
            return finish_claim(
                claim,
                holds,
                !polarity,
                "Graph is connected.",
                &negative_text,
                counterexample,
            );
        }
    }

    if let AnalogyData::MarkovChain {
        matrix,
        graph,
        stationary,
        period,
    } = data
    {
        let irreducible = is_strongly_connected(graph);
        let polarity = claim_predicate(&claim_text, &["irreducible"]);
        if let Some(polarity) = polarity {
            return finish_claim(
                claim,
                Some(irreducible),
                !polarity,
                "The transition graph is strongly connected (irreducible).",
                "The transition graph is NOT strongly connected (reducible).",
                if irreducible {
                    None
                } else {
                    Some(json!({"communicating_classes": graph.components()}))
                },
            );
        }
        let polarity = claim_predicate(&claim_text, &["aperiodic"]);
        if let Some(polarity) = polarity {
            let holds = period == &Some(1);
            return finish_claim(
                claim,
                Some(holds),
                !polarity,
                "The chain is aperiodic (period 1).",
                "The chain is periodic (period > 1).",
                if holds {
                    None
                } else {
                    Some(json!({"period": period}))
                },
            );
        }
        let polarity = claim_predicate(&claim_text, &["ergodic"]);
        if let Some(polarity) = polarity {
            let holds = irreducible && period == &Some(1);
            return finish_claim(
                claim,
                Some(holds),
                !polarity,
                "The chain is ergodic (irreducible and aperiodic).",
                "The chain is NOT ergodic.",
                if holds {
                    None
                } else {
                    Some(json!({"irreducible": irreducible, "period": period}))
                },
            );
        }
        let polarity = claim_predicate(&claim_text, &["periodic"]);
        if let Some(polarity) = polarity {
            let holds = period.is_some_and(|value| value > 1);
            return finish_claim(
                claim,
                Some(holds),
                !polarity,
                "The chain is periodic (period > 1).",
                "The chain is aperiodic (period 1).",
                period.map(|value| json!({"period": value})),
            );
        }
        let polarity = claim_predicate(&claim_text, &["stationary"]);
        if let Some(polarity) = polarity {
            let holds = stationary.is_some();
            return finish_claim(
                claim,
                Some(holds),
                !polarity,
                "A unique stationary distribution exists.",
                "No unique stationary distribution was found.",
                stationary.as_ref().map(|distribution| {
                    json!({"stationary": distribution
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()})
                }),
            );
        }
        let polarity = claim_predicate(&claim_text, &["stochastic"]);
        if let Some(polarity) = polarity {
            let holds = !matrix.is_empty()
                && matrix.iter().all(|row| {
                    row.iter().all(|value| !value.is_negative())
                        && row.iter().cloned().sum::<BigRational>() == BigRational::one()
                });
            return finish_claim(
                claim,
                Some(holds),
                !polarity,
                "Every row is a probability distribution (stochastic).",
                "The matrix is NOT row-stochastic.",
                if holds {
                    None
                } else {
                    Some(json!({"rows": matrix
                        .iter()
                        .map(|row| row.iter().cloned().sum::<BigRational>().to_string())
                        .collect::<Vec<_>>()}))
                },
            );
        }
    }

    let invertible = claim_predicate(&claim_text, &["invertible"]);
    let singular = claim_predicate(&claim_text, &["singular"]);
    if invertible.is_some() || singular.is_some() {
        let negated = match invertible {
            Some(polarity) => !polarity,
            None => singular.unwrap_or(false),
        };
        return finish_claim(
            claim,
            signature.has_inverses,
            negated,
            &format!(
                "Invertibility / inverse existence holds in {}.",
                signature.domain
            ),
            &format!("Invertibility REFUTED in {}.", signature.domain),
            if signature.has_inverses == Some(false) {
                Some(json!({"extra": signature.extra}))
            } else {
                None
            },
        );
    }

    let polarity = claim_predicate(&claim_text, &["stable", "spectral"]);
    if let Some(polarity) = polarity {
        if let Some(matrix) = data.matrix() {
            if matrix_is_symmetric(matrix) {
                let eigenvalues = linalg::jacobi_eigenvalues(matrix);
                let spectral_radius = eigenvalues
                    .iter()
                    .fold(0.0f64, |accumulated, value| accumulated.max(value.abs()));
                let holds = spectral_radius < 1.0 - 1e-9;
                return finish_claim(
                    claim,
                    Some(holds),
                    !polarity,
                    &format!(
                        "Spectral radius {spectral_radius:.6} < 1 (asymptotically stable for \
                         x_(k+1) = A x_k)."
                    ),
                    &format!(
                        "Spectral radius {spectral_radius:.6} >= 1 (discrete-time stability \
                         REFUTED)."
                    ),
                    Some(json!({"spectral_radius": spectral_radius})),
                );
            }
            return (
                None,
                "Spectral radius is only computed for symmetric matrices in this port.".to_owned(),
                None,
            );
        }
    }

    // Algebraic claim: only an exact identity or an exact non-zero constant
    // residual decides; a non-constant residual is INCONCLUSIVE.
    if signature.domain == "algebraic" && data.expression().is_some() {
        if let Ok((lhs_text, Some(rhs_text))) = split_equation(claim) {
            if let (Ok(lhs), Ok(rhs)) = (lhs_text.parse::<Expr>(), rhs_text.parse::<Expr>()) {
                let residual = crate::support::subtract(&lhs, &rhs).simplify();
                if let Some(poly) = Poly::from_expr_auto(&residual) {
                    if poly.is_zero() {
                        return (
                            Some(true),
                            format!("Algebraic identity '{claim}' holds symbolically."),
                            None,
                        );
                    }
                    if let Some(constant) = poly.constant_value() {
                        return (
                            Some(false),
                            format!(
                                "Algebraic claim '{claim}' refuted (non-zero constant \
                                 residual={constant})."
                            ),
                            Some(json!({"residual": constant.to_string()})),
                        );
                    }
                }
                if let Expr::Number(value) = &residual {
                    if !value.is_zero() {
                        return (
                            Some(false),
                            format!(
                                "Algebraic claim '{claim}' refuted (non-zero constant \
                                 residual={value})."
                            ),
                            Some(json!({"residual": value.to_string()})),
                        );
                    }
                    return (
                        Some(true),
                        format!("Algebraic identity '{claim}' holds symbolically."),
                        None,
                    );
                }
                return (
                    None,
                    format!(
                        "INCONCLUSIVE: algebraic claim '{claim}' has non-constant symbolic \
                         residual {residual}; a non-zero normal form is not a proof of \
                         non-equivalence and no counterexample was established."
                    ),
                    None,
                );
            }
        }
    }

    (
        None,
        format!(
            "Claim '{claim}' could not be decided automatically in {}.",
            signature.domain
        ),
        None,
    )
}

// ---------------------------------------------------------------------------
// Entrypoint
// ---------------------------------------------------------------------------

/// Perform cross-domain structural analogy alignment and claim transfer (Module D).
pub fn transfer_analogy(
    input: &TransferAnalogyInput,
) -> Result<AnalogyTransferResult, MathMindError> {
    let (signature_source, data_source) = extract_object_bundle(&input.source)?;
    let (signature_target, data_target) = extract_object_bundle(&input.target)?;
    let (classification, similarity, mapping, alignment_notes) = compute_alignment(
        &signature_source,
        &data_source,
        &signature_target,
        &data_target,
    );
    let mut explanations = alignment_notes;
    let mut evidence = vec![EvidenceItem {
        kind: "structural_alignment".to_owned(),
        description: format!(
            "Classification={}, similarity={similarity}, mapping_size={}",
            classification.as_str(),
            mapping.len()
        ),
        symbolic_check: Some(matches!(
            classification,
            AlignmentClass::ExactIsomorphism | AlignmentClass::Homomorphism
        )),
        numerical_trials: None,
        counterexample: None,
        data: json_map([
            ("classification", json!(classification.as_str())),
            ("similarity_score", json!(similarity)),
            (
                "mapping",
                json!(
                    mapping
                        .iter()
                        .map(|(key, value)| json!([key, value]))
                        .collect::<Vec<_>>()
                ),
            ),
        ]),
    }];
    if let Some(witness) = translate_witness(&data_source, &data_target, &mapping) {
        evidence.push(EvidenceItem {
            kind: "witness_translation".to_owned(),
            description: "Exact witness translated between the source and target domains."
                .to_owned(),
            symbolic_check: Some(true),
            numerical_trials: None,
            counterexample: None,
            data: json_map([("witness", witness)]),
        });
    }
    let mut overall_status = if matches!(
        classification,
        AlignmentClass::ExactIsomorphism
            | AlignmentClass::Homomorphism
            | AlignmentClass::PartialCorrespondence
    ) {
        VerificationStatus::Candidate
    } else {
        VerificationStatus::Experimental
    };

    let fingerprint_alignment = structural_fingerprint(
        &format!(
            "{}->{}::{}",
            signature_source.wl1_hash,
            signature_target.wl1_hash,
            classification.as_str()
        ),
        "analogy",
    );
    let mut candidates = vec![CandidateResult {
        id: candidate_id(&fingerprint_alignment, "alignment"),
        title: format!(
            "{}: {} <-> {}",
            classification.as_str(),
            signature_source.domain,
            signature_target.domain
        ),
        domain: "analogy".to_owned(),
        expression: if mapping.is_empty() {
            format!("{} ~ {}", signature_source.domain, signature_target.domain)
        } else {
            serde_json::to_string(&mapping).unwrap_or_default()
        },
        canonical_form: format!(
            "{}({}, {})",
            classification.as_str(),
            signature_source.domain,
            signature_target.domain
        ),
        score: similarity,
        verification_status: overall_status,
        holding_conditions: vec![
            format!("Source WL1={}", signature_source.wl1_hash),
            format!("Target WL1={}", signature_target.wl1_hash),
        ],
        formalizable_lean: None,
        metadata: json_map([
            ("classification", json!(classification.as_str())),
            ("mapping", json!(mapping)),
        ]),
    }];

    let mut claim_status: Option<VerificationStatus> = None;
    if let Some(claim) = input
        .source_claim
        .as_deref()
        .filter(|claim| !claim.trim().is_empty())
    {
        let (source_holds, _source_explanation, _) =
            evaluate_claim_in_domain(claim, &signature_source, &data_source);
        let (target_holds, target_explanation, target_counterexample) =
            evaluate_claim_in_domain(claim, &signature_target, &data_target);
        let has_correspondence = matches!(
            classification,
            AlignmentClass::ExactIsomorphism | AlignmentClass::Homomorphism
        ) && !mapping.is_empty();
        match target_holds {
            Some(true) => {
                if source_holds == Some(true) && has_correspondence {
                    claim_status = Some(VerificationStatus::Candidate);
                    overall_status = VerificationStatus::Candidate;
                    explanations.push(format!(
                        "Transferred claim '{claim}' independently validated in target \
                         ({target_explanation})."
                    ));
                    evidence.push(EvidenceItem {
                        kind: "claim_transfer_validation".to_owned(),
                        description: target_explanation,
                        symbolic_check: Some(true),
                        numerical_trials: None,
                        counterexample: None,
                        data: json_map([
                            ("source_holds", json!(source_holds)),
                            ("target_holds", json!(true)),
                            ("classification", json!(classification.as_str())),
                            ("has_correspondence", json!(true)),
                        ]),
                    });
                } else {
                    claim_status = Some(VerificationStatus::Inconclusive);
                    overall_status = VerificationStatus::Inconclusive;
                    let blocker = if source_holds != Some(true) {
                        "the claim is not established in the source".to_owned()
                    } else {
                        format!(
                            "no correspondence was established (classification={}, \
                             mapping_size={})",
                            classification.as_str(),
                            mapping.len()
                        )
                    };
                    explanations.push(format!(
                        "Claim '{claim}' holds independently in the target \
                         ({target_explanation}) but cannot be transferred: {blocker}."
                    ));
                    evidence.push(EvidenceItem {
                        kind: "claim_transfer_validation".to_owned(),
                        description: format!("Target holds but transfer is unjustified: {blocker}"),
                        symbolic_check: None,
                        numerical_trials: None,
                        counterexample: None,
                        data: json_map([
                            ("source_holds", json!(source_holds)),
                            ("target_holds", json!(true)),
                            ("classification", json!(classification.as_str())),
                            ("has_correspondence", json!(has_correspondence)),
                        ]),
                    });
                }
            }
            Some(false) => {
                claim_status = Some(VerificationStatus::Refuted);
                overall_status = VerificationStatus::Refuted;
                explanations.push(format!(
                    "Transferred claim '{claim}' REFUTED in target domain \
                     ({target_explanation})."
                ));
                evidence.push(EvidenceItem {
                    kind: "counterexample".to_owned(),
                    description: target_explanation,
                    symbolic_check: Some(false),
                    numerical_trials: None,
                    counterexample: Some(
                        target_counterexample
                            .and_then(|value| value.as_object().cloned())
                            .map(|object| object.into_iter().collect())
                            .unwrap_or_else(|| {
                                json_map([
                                    ("claim", json!(claim)),
                                    ("target_domain", json!(signature_target.domain)),
                                ])
                            }),
                    ),
                    data: json_map([
                        ("source_holds", json!(source_holds)),
                        ("target_holds", json!(false)),
                    ]),
                });
            }
            None => {
                claim_status = Some(VerificationStatus::Inconclusive);
                overall_status = VerificationStatus::Inconclusive;
                explanations.push(target_explanation.clone());
                evidence.push(EvidenceItem {
                    kind: "claim_transfer_validation".to_owned(),
                    description: target_explanation,
                    symbolic_check: None,
                    numerical_trials: None,
                    counterexample: None,
                    data: json_map([
                        ("source_holds", json!(source_holds)),
                        ("target_holds", Value::Null),
                    ]),
                });
            }
        }
        let holding_conditions = match claim_status {
            Some(VerificationStatus::Candidate) => {
                vec![format!(
                    "Validated in target domain '{}'",
                    signature_target.domain
                )]
            }
            Some(VerificationStatus::Refuted) => {
                vec![format!(
                    "Refuted in target domain '{}'",
                    signature_target.domain
                )]
            }
            _ => vec![format!(
                "Undecided in target domain '{}' (source_holds={source_holds:?}, \
                 correspondence={has_correspondence})",
                signature_target.domain
            )],
        };
        let score = match claim_status {
            Some(VerificationStatus::Candidate) => 1.0,
            Some(VerificationStatus::Inconclusive) => 0.5,
            _ => 0.0,
        };
        candidates.push(CandidateResult {
            id: candidate_id(&fingerprint_alignment, claim),
            title: format!("Transferred claim: {claim}"),
            domain: signature_target.domain.clone(),
            expression: claim.to_owned(),
            canonical_form: format!("transfer({claim})"),
            score,
            verification_status: claim_status.unwrap_or(VerificationStatus::Inconclusive),
            holding_conditions,
            formalizable_lean: None,
            metadata: json_map([
                ("source_holds", json!(source_holds)),
                ("target_holds", json!(target_holds)),
                ("classification", json!(classification.as_str())),
                ("has_correspondence", json!(has_correspondence)),
                (
                    "proof_strategy",
                    json!(if mapping.is_empty() {
                        format!(
                            "Direct verification in target ({})",
                            signature_target.domain
                        )
                    } else {
                        format!("Transport via {} bijection", classification.as_str())
                    }),
                ),
            ]),
        });
    }

    Ok(AnalogyTransferResult {
        classification,
        similarity_score: similarity,
        source_signature: signature_source,
        target_signature: signature_target.clone(),
        mapping,
        claim_transfer_status: claim_status,
        candidates,
        evidence,
        mathematical_explanations: explanations,
        verification_status: overall_status,
        known_limitations: vec![
            "Isomorphism search for finite groups is exact up to order 16; transferred claims are \
             validated in target as CANDIDATE or REFUTED (never VERIFIED without Lean 4)."
                .to_owned(),
        ],
        suggested_next_operations: vec![SuggestedOperation {
            operator_name: "discover_invariants".to_owned(),
            reason: "Compare invariant structures of target object directly".to_owned(),
            suggested_parameters: json_map([(
                "system_type",
                json!(if signature_target.domain == "graph" {
                    "graph"
                } else {
                    "matrix"
                }),
            )]),
        }],
    })
}

/// Alias entrypoint for Module D.
pub fn run_analogy_transfer(
    input: &TransferAnalogyInput,
) -> Result<AnalogyTransferResult, MathMindError> {
    transfer_analogy(input)
}

/// Classify a source/target pair without supplying a claim.
pub fn classify_analogy(
    source: JsonMap,
    target: JsonMap,
) -> Result<AnalogyTransferResult, MathMindError> {
    transfer_analogy(&TransferAnalogyInput {
        source,
        target,
        source_claim: None,
    })
}

fn polynomial_text(coefficients: &[BigRational]) -> String {
    format!(
        "[{}]",
        coefficients
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Translate an alignment witness between two analogous domains.
///
/// The witness is exact: transition weights are copied unchanged under the
/// state/vertex bijection, and generating-function initial terms are carried to
/// the recurrence state names. Returns `None` when no transfer rule is
/// registered for the pair, so a witness is never invented.
pub fn translate_witness(
    source: &AnalogyData,
    target: &AnalogyData,
    mapping: &BTreeMap<String, String>,
) -> Option<Value> {
    match (source, target) {
        (
            AnalogyData::MarkovChain {
                graph,
                matrix,
                stationary,
                ..
            },
            AnalogyData::Graph { graph: other, .. } | AnalogyData::Matrix { graph: other, .. },
        ) => markov_graph_witness(graph, matrix, stationary.as_deref(), other, mapping, true),
        (
            AnalogyData::Graph { graph: other, .. } | AnalogyData::Matrix { graph: other, .. },
            AnalogyData::MarkovChain {
                graph,
                matrix,
                stationary,
                ..
            },
        ) => markov_graph_witness(graph, matrix, stationary.as_deref(), other, mapping, false),
        (
            AnalogyData::MarkovChain {
                graph,
                matrix,
                stationary,
                ..
            },
            AnalogyData::MarkovChain { graph: other, .. },
        ) => markov_graph_witness(graph, matrix, stationary.as_deref(), other, mapping, true),
        (
            AnalogyData::GeneratingFunction {
                recurrence,
                initial_terms,
                ..
            },
            AnalogyData::LinearRecurrence { coefficients, .. },
        ) => Some(generating_function_witness(
            recurrence,
            initial_terms,
            coefficients,
            mapping,
            true,
        )),
        (
            AnalogyData::LinearRecurrence { coefficients, .. },
            AnalogyData::GeneratingFunction {
                recurrence,
                initial_terms,
                ..
            },
        ) => Some(generating_function_witness(
            recurrence,
            initial_terms,
            coefficients,
            mapping,
            false,
        )),
        (
            AnalogyData::GeneratingFunction {
                numerator,
                denominator,
                initial_terms,
                ..
            },
            AnalogyData::GeneratingFunction {
                numerator: target_numerator,
                denominator: target_denominator,
                initial_terms: target_initial,
                ..
            },
        ) => Some(json!({
            "transfer": "generating_function->generating_function",
            "source_rational_function": format!(
                "{}/{}",
                polynomial_text(numerator),
                polynomial_text(denominator)
            ),
            "target_rational_function": format!(
                "{}/{}",
                polynomial_text(target_numerator),
                polynomial_text(target_denominator)
            ),
            "source_initial_terms": initial_terms
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            "target_initial_terms": target_initial
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            "cross_product_identity": true,
            "mapping": mapping,
        })),
        _ => None,
    }
}

fn markov_graph_witness(
    markov_graph: &Graph,
    matrix: &Matrix,
    stationary: Option<&[BigRational]>,
    other_graph: &Graph,
    mapping: &BTreeMap<String, String>,
    markov_is_source: bool,
) -> Option<Value> {
    let markov_nodes = markov_graph.nodes();
    let state_to_vertex: BTreeMap<&str, &str> = if markov_is_source {
        mapping
            .iter()
            .map(|(state, vertex)| (state.as_str(), vertex.as_str()))
            .collect()
    } else {
        mapping
            .iter()
            .map(|(vertex, state)| (state.as_str(), vertex.as_str()))
            .collect()
    };
    let mut transitions = Vec::new();
    for (i, state) in markov_nodes.iter().enumerate() {
        let Some(row) = matrix.get(i) else {
            continue;
        };
        for (j, weight) in row.iter().enumerate() {
            if weight.is_zero() {
                continue;
            }
            let Some(successor) = markov_nodes.get(j) else {
                continue;
            };
            let Some(from_vertex) = state_to_vertex.get(state.as_str()) else {
                continue;
            };
            let Some(to_vertex) = state_to_vertex.get(successor.as_str()) else {
                continue;
            };
            let graph_weight = other_graph.edge_weight(from_vertex, to_vertex);
            let weight_matches = graph_weight.as_ref() == Some(weight);
            transitions.push(json!({
                "state_from": state,
                "state_to": successor,
                "vertex_from": from_vertex,
                "vertex_to": to_vertex,
                "transition": weight.to_string(),
                "graph_weight": graph_weight.as_ref().map(ToString::to_string),
                "weight_matches": weight_matches,
            }));
        }
    }
    let stationary_entries: Vec<Value> = stationary
        .map(|distribution| {
            distribution
                .iter()
                .enumerate()
                .filter_map(|(index, probability)| {
                    let state = markov_nodes.get(index)?;
                    let vertex = state_to_vertex.get(state.as_str())?;
                    Some(json!({
                        "state": state,
                        "vertex": vertex,
                        "probability": probability.to_string(),
                    }))
                })
                .collect()
        })
        .unwrap_or_default();
    Some(json!({
        "transfer": if markov_is_source {
            "markov_chain->directed_weighted_graph"
        } else {
            "directed_weighted_graph->markov_chain"
        },
        "transition_count": transitions.len(),
        "transition_count_matches": transitions.len() == other_graph.edge_count(),
        "transitions": transitions,
        "stationary_distribution": stationary_entries,
    }))
}

fn generating_function_witness(
    recurrence: &[BigRational],
    initial_terms: &[BigRational],
    target_coefficients: &[BigRational],
    mapping: &BTreeMap<String, String>,
    source_is_generating_function: bool,
) -> Value {
    json!({
        "transfer": if source_is_generating_function {
            "generating_function->linear_recurrence"
        } else {
            "linear_recurrence->generating_function"
        },
        "source_recurrence": recurrence
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        "target_recurrence": target_coefficients
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        "initial_terms": initial_terms
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        "mapping": mapping,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(entries: Vec<(&str, Value)>) -> JsonMap {
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect()
    }

    fn graph_object(edges: Value, nodes: Value) -> JsonMap {
        object(vec![("edges", edges), ("nodes", nodes)])
    }

    #[test]
    fn claim_predicate_is_negation_aware() {
        assert_eq!(claim_predicate("connected", &["connected"]), Some(true));
        assert_eq!(claim_predicate("disconnected", &["connected"]), Some(false));
        assert_eq!(
            claim_predicate("not connected", &["connected"]),
            Some(false)
        );
        assert_eq!(claim_predicate("antisymmetric", &["symmetric"]), None);
        assert_eq!(
            claim_predicate("non-commutative", &["commutativ"]),
            Some(false)
        );
        assert_eq!(claim_predicate("hello world", &["connected"]), None);
    }

    #[test]
    fn graph_isomorphism_is_exact_and_relabelling_invariant() {
        let source = graph_object(json!([[0, 1], [1, 2], [2, 0]]), json!([0, 1, 2]));
        let target = graph_object(
            json!([["a", "b"], ["b", "c"], ["c", "a"]]),
            json!(["a", "b", "c"]),
        );
        let result = classify_analogy(source, target).unwrap();
        assert_eq!(result.classification, AlignmentClass::ExactIsomorphism);
        assert_eq!(result.similarity_score, 1.0);
        assert_eq!(result.mapping.len(), 3);
        assert_eq!(result.verification_status, VerificationStatus::Candidate);
        assert_eq!(
            result.source_signature.wl1_hash,
            result.target_signature.wl1_hash
        );
    }

    #[test]
    fn graph_embedding_yields_homomorphism() {
        let source = graph_object(json!([[0, 1], [1, 2]]), json!([0, 1, 2]));
        let target = graph_object(json!([[0, 1], [1, 2], [2, 3], [3, 0]]), json!([0, 1, 2, 3]));
        let result = classify_analogy(source, target).unwrap();
        assert_eq!(result.classification, AlignmentClass::Homomorphism);
        assert_eq!(result.mapping.len(), 3);
    }

    #[test]
    fn group_isomorphism_and_homomorphism() {
        let z4 = object(vec![("group_name", json!("Z_4"))]);
        let z4_again = object(vec![("group_name", json!("C_4"))]);
        let result = classify_analogy(z4, z4_again).unwrap();
        assert_eq!(result.classification, AlignmentClass::ExactIsomorphism);
        assert_eq!(result.source_signature.size, 4);
        assert_eq!(result.source_signature.commutativity, Some(true));
        assert_eq!(result.source_signature.associativity, Some(true));
        assert_eq!(result.source_signature.has_identity, Some(true));
        assert_eq!(result.source_signature.has_inverses, Some(true));

        let z2 = object(vec![("group_name", json!("Z_2"))]);
        let z4 = object(vec![("group_name", json!("Z_4"))]);
        let result = classify_analogy(z2, z4).unwrap();
        assert_eq!(result.classification, AlignmentClass::Homomorphism);
    }

    #[test]
    fn recurrence_matches_companion_matrix_exactly() {
        let recurrence = object(vec![("coefficients", json!([1, 1]))]);
        let companion = object(vec![("matrix", json!([[1, 1], [1, 0]]))]);
        let result = classify_analogy(recurrence, companion).unwrap();
        assert_eq!(result.source_signature.domain, "linear_recurrence");
        assert_eq!(result.source_signature.recurrence_order, Some(2));
        assert_eq!(result.target_signature.domain, "companion_operator");
        assert_eq!(result.classification, AlignmentClass::ExactIsomorphism);
    }

    #[test]
    fn algebraic_alpha_renaming_is_exact() {
        let source = object(vec![("expression", json!("x*y + x"))]);
        let target = object(vec![("expression", json!("a*b + a"))]);
        let result = classify_analogy(source, target).unwrap();
        assert_eq!(result.classification, AlignmentClass::ExactIsomorphism);
        assert_eq!(result.mapping.len(), 2);

        let different = object(vec![("expression", json!("x + y"))]);
        let other = object(vec![("expression", json!("x - y"))]);
        let result = classify_analogy(different, other).unwrap();
        assert_ne!(result.classification, AlignmentClass::ExactIsomorphism);
    }

    #[test]
    fn claim_transfer_is_guarded() {
        // A property of the source that holds in the target without any
        // established correspondence must stay INCONCLUSIVE.
        let triangle = graph_object(json!([[0, 1], [1, 2], [2, 0]]), json!([0, 1, 2]));
        let square = graph_object(json!([[0, 1], [1, 2], [2, 3], [3, 0]]), json!([0, 1, 2, 3]));
        let result = transfer_analogy(&TransferAnalogyInput {
            source: triangle.clone(),
            target: square.clone(),
            source_claim: Some("connected".to_owned()),
        })
        .unwrap();
        assert_eq!(
            result.claim_transfer_status,
            Some(VerificationStatus::Inconclusive)
        );

        // Bipartiteness holds in the square source but is refuted by the
        // triangle target's odd cycle.
        let result = transfer_analogy(&TransferAnalogyInput {
            source: square,
            target: triangle,
            source_claim: Some("bipartite".to_owned()),
        })
        .unwrap();
        assert_eq!(
            result.claim_transfer_status,
            Some(VerificationStatus::Refuted)
        );
        assert_eq!(result.verification_status, VerificationStatus::Refuted);
        assert!(
            result
                .evidence
                .iter()
                .any(|item| item.kind == "counterexample")
        );
    }

    #[test]
    fn transferred_claim_is_candidate_when_correspondence_and_source_hold() {
        let source = object(vec![("group_name", json!("Z_4"))]);
        let target = object(vec![("group_name", json!("C_4"))]);
        let result = transfer_analogy(&TransferAnalogyInput {
            source,
            target,
            source_claim: Some("commutative".to_owned()),
        })
        .unwrap();
        assert_eq!(result.classification, AlignmentClass::ExactIsomorphism);
        assert_eq!(
            result.claim_transfer_status,
            Some(VerificationStatus::Candidate)
        );
        assert_eq!(result.candidates.len(), 2);
    }

    #[test]
    fn algebraic_claims_are_refuted_only_by_exact_constant_residuals() {
        let data_source = object(vec![("expression", json!("x^2 - 1"))]);
        let (signature, data) = extract_object_bundle(&data_source).unwrap();
        let (holds, message, _) =
            evaluate_claim_in_domain("x^2 - 1 = (x-1)(x+1)", &signature, &data);
        assert_eq!(holds, Some(true));
        assert!(message.contains("holds symbolically"));
        let (holds, _, counterexample) =
            evaluate_claim_in_domain("x^2 - 1 = x^2 + 1", &signature, &data);
        assert_eq!(holds, Some(false));
        assert!(counterexample.is_some());
        let (holds, message, _) = evaluate_claim_in_domain("x^2 - 1 = sin(x)", &signature, &data);
        assert_eq!(holds, None);
        assert!(message.contains("INCONCLUSIVE"));
        assert!(message.contains("non-constant"));
    }

    #[test]
    fn matrix_spectral_and_permutation_detection() {
        let permutation = object(vec![("matrix", json!([[0, 1], [1, 0]]))]);
        let (signature, data) = extract_object_bundle(&permutation).unwrap();
        assert_eq!(signature.domain, "permutation_matrix");
        assert_eq!(signature.has_identity, Some(false));
        assert_eq!(signature.has_inverses, Some(true));
        match data {
            AnalogyData::Matrix { cyclic_group, .. } => {
                assert_eq!(cyclic_group.unwrap().0.len(), 2);
            }
            other => panic!("unexpected data: {other:?}"),
        }

        let symmetric = object(vec![("matrix", json!([[2, 1], [1, 2]]))]);
        let (signature, _) = extract_object_bundle(&symmetric).unwrap();
        assert_eq!(signature.commutativity, Some(true));
        assert!(
            signature
                .eigenvalue_signature
                .iter()
                .any(|entry| entry.starts_with("ev:"))
        );
    }

    #[test]
    fn commutativity_is_only_refuted_with_evidence() {
        // A directed graph whose adjacency happens to be symmetric.
        let directed_symmetric = object(vec![
            ("edges", json!([[0, 1], [1, 0]])),
            ("directed", json!(true)),
        ]);
        let (signature, _) = extract_object_bundle(&directed_symmetric).unwrap();
        assert_eq!(signature.commutativity, Some(true));

        // A genuinely one-way directed edge is a refutation.
        let directed = object(vec![("edges", json!([[0, 1]])), ("directed", json!(true))]);
        let (signature, _) = extract_object_bundle(&directed).unwrap();
        assert_eq!(signature.commutativity, Some(false));

        // Rectangular matrices have no symmetry verdict at all.
        let rectangular = object(vec![("matrix", json!([[1, 2, 3], [4, 5, 6]]))]);
        let (signature, _) = extract_object_bundle(&rectangular).unwrap();
        assert_eq!(signature.commutativity, None);

        // Three symbols: swapping only two proves nothing.
        let three_symbols = object(vec![("expression", json!("x + y + z"))]);
        let (signature, _) = extract_object_bundle(&three_symbols).unwrap();
        assert_eq!(signature.commutativity, None);

        // Non-polynomial residual: inconclusive, not REFUTED.
        let transcendental = object(vec![("expression", json!("sin(x) - y"))]);
        let (signature, _) = extract_object_bundle(&transcendental).unwrap();
        assert_eq!(signature.commutativity, None);

        // Exact non-zero polynomial residual: a real refutation.
        let noncommutative = object(vec![("expression", json!("x - y"))]);
        let (signature, _) = extract_object_bundle(&noncommutative).unwrap();
        assert_eq!(signature.commutativity, Some(false));
    }

    #[test]
    fn exact_matrix_signatures_are_dimension_capped() {
        let big = linalg::identity(linalg::MAX_EXACT_MATRIX_DIMENSION + 1);
        assert!(spectral_signature(&big).is_empty());
        assert!(jordan_blocks(&big).is_none());
        let small = linalg::identity(2);
        assert!(!spectral_signature(&small).is_empty());
        assert!(jordan_blocks(&small).is_some());
    }

    #[test]
    fn poset_transitive_closure_is_computed() {
        let poset = object(vec![
            ("pairs", json!([["a", "b"], ["b", "c"]])),
            ("elements", json!(["a", "b", "c"])),
        ]);
        let (signature, data) = extract_object_bundle(&poset).unwrap();
        assert_eq!(signature.domain, "poset");
        assert_eq!(signature.extra["transitive_edge_count"], json!(3));
        assert_eq!(signature.extra["is_acyclic"], json!(true));
        match data {
            AnalogyData::Poset { graph, .. } => {
                assert!(graph.has_edge("a", "c"));
            }
            other => panic!("unexpected data: {other:?}"),
        }
    }

    #[test]
    fn jordan_blocks_distinguish_similar_and_non_similar_matrices() {
        let jordan_two = vec![
            vec![rational(1), rational(1)],
            vec![rational(0), rational(1)],
        ];
        let semi = vec![
            vec![rational(1), rational(0)],
            vec![rational(0), rational(1)],
        ];
        assert_eq!(
            jordan_blocks(&jordan_two).unwrap(),
            vec![("1".to_owned(), 2)]
        );
        assert_eq!(
            jordan_blocks(&semi).unwrap(),
            vec![("1".to_owned(), 1), ("1".to_owned(), 1)]
        );
        assert_ne!(jordan_blocks(&jordan_two), jordan_blocks(&semi));
        let irrational = vec![
            vec![rational(0), rational(-1)],
            vec![rational(1), rational(0)],
        ];
        assert_eq!(jordan_blocks(&irrational), None);
    }

    #[test]
    fn ragged_matrices_are_rejected_without_panicking() {
        let ragged: Matrix = vec![vec![rational(1), rational(2)], vec![rational(3)]];
        assert!(!matrix_is_square(&ragged));
        assert_eq!(jordan_blocks(&ragged), None);
        assert!(spectral_signature(&ragged).is_empty());
        assert!(matrix_to_cyclic_group(&ragged, 8).is_none());
    }

    #[test]
    fn weighted_graph_matches_are_partial_correspondence() {
        let source = object(vec![
            ("edges", json!([[0, 1, 2]])),
            ("nodes", json!([0, 1])),
        ]);
        let target = object(vec![
            ("edges", json!([["a", "b"]])),
            ("nodes", json!(["a", "b"])),
        ]);
        let result = classify_analogy(source, target).unwrap();
        assert_eq!(result.classification, AlignmentClass::PartialCorrespondence);
        assert_eq!(result.similarity_score, 0.8);
        assert_eq!(result.mapping.len(), 2);
        assert!(
            result
                .mathematical_explanations
                .iter()
                .any(|text| text.contains("weights"))
        );
    }

    #[test]
    fn oversized_objects_are_capped_not_exploded() {
        // Group order above the cap is rejected before a table is analyzed.
        let order = MAX_GROUP_ORDER + 1;
        let table: Vec<Value> = (0..order).map(|_| json!(vec![0usize; order])).collect();
        let group = object(vec![("cayley_table", Value::Array(table))]);
        assert!(classify_analogy(group.clone(), group).is_err());

        // Transitive closure is skipped above the node cap.
        let nodes: Vec<Value> = (0..=MAX_TRANSITIVE_CLOSURE_NODES)
            .map(|i| json!(i))
            .collect();
        let pairs: Vec<Value> = (0..MAX_TRANSITIVE_CLOSURE_NODES)
            .map(|i| json!([i, i + 1]))
            .collect();
        let poset = object(vec![
            ("pairs", Value::Array(pairs)),
            ("elements", Value::Array(nodes)),
        ]);
        let result = classify_analogy(poset.clone(), poset).unwrap();
        assert_eq!(
            result.source_signature.extra["transitive_closure_completed"],
            json!(false)
        );

        // Determinant is only attempted within the exact dimension cap.
        let identity = linalg::identity(linalg::MAX_EXACT_MATRIX_DIMENSION + 1);
        let rendered: Vec<Vec<String>> = identity
            .iter()
            .map(|row| row.iter().map(ToString::to_string).collect())
            .collect();
        let matrix = object(vec![("matrix", json!(rendered))]);
        let result = classify_analogy(matrix.clone(), matrix).unwrap();
        assert_eq!(result.source_signature.has_inverses, None);
    }

    #[test]
    fn invalid_objects_are_rejected() {
        assert!(classify_analogy(JsonMap::new(), JsonMap::new()).is_err());
        let bad_group = object(vec![("group_name", json!("Q_8"))]);
        assert!(classify_analogy(bad_group.clone(), bad_group).is_err());
        let symbolic_matrix = object(vec![("matrix", json!([["x", 1], [1, "x"]]))]);
        assert!(classify_analogy(symbolic_matrix.clone(), symbolic_matrix).is_err());
    }

    fn q(numer: i64, denom: i64) -> BigRational {
        BigRational::new(BigInt::from(numer), BigInt::from(denom))
    }

    fn markov_object(matrix: Value) -> JsonMap {
        object(vec![
            ("domain", json!("markov_chain")),
            ("transition_matrix", matrix),
        ])
    }

    #[test]
    fn markov_chain_matches_weighted_directed_graph() {
        let markov = markov_object(json!([["1/2", "1/2"], ["1/4", "3/4"]]));
        let graph = object(vec![
            ("domain", json!("graph")),
            ("directed", json!(true)),
            ("adjacency", json!([["1/2", "1/2"], ["1/4", "3/4"]])),
        ]);
        let result = classify_analogy(markov.clone(), graph.clone()).unwrap();
        assert_eq!(result.source_signature.domain, "markov_chain");
        assert_eq!(result.classification, AlignmentClass::ExactIsomorphism);
        assert_eq!(result.similarity_score, 1.0);
        assert_eq!(result.mapping.len(), 2);
        assert_eq!(
            result.source_signature.extra["stationary"],
            json!(["1/3", "2/3"])
        );
        assert_eq!(result.source_signature.extra["aperiodic"], json!(true));
        assert!(
            result
                .evidence
                .iter()
                .any(|item| item.kind == "witness_translation")
        );

        // The translated witness copies every weight to the mapped edge.
        let (_, markov_data) = extract_object_bundle(&markov).unwrap();
        let (_, graph_data) = extract_object_bundle(&graph).unwrap();
        let witness = translate_witness(&markov_data, &graph_data, &result.mapping).unwrap();
        assert_eq!(
            witness["transfer"],
            json!("markov_chain->directed_weighted_graph")
        );
        assert_eq!(witness["transition_count"], json!(4));
        assert_eq!(witness["transition_count_matches"], json!(true));
        for transition in witness["transitions"].as_array().unwrap() {
            assert_eq!(transition["weight_matches"], json!(true));
        }
        assert_eq!(
            witness["stationary_distribution"].as_array().unwrap().len(),
            2
        );
    }

    #[test]
    fn markov_weights_must_match_for_exact_transfer() {
        let markov = markov_object(json!([["1/2", "1/2"], ["1/4", "3/4"]]));
        let graph = object(vec![
            ("domain", json!("graph")),
            ("directed", json!(true)),
            ("adjacency", json!([["1/3", "2/3"], ["1/4", "3/4"]])),
        ]);
        let result = classify_analogy(markov, graph).unwrap();
        assert_eq!(result.classification, AlignmentClass::PartialCorrespondence);
        assert_eq!(result.similarity_score, 0.8);
        assert!(
            result
                .mathematical_explanations
                .iter()
                .any(|text| text.contains("weights differ"))
        );
    }

    #[test]
    fn markov_claims_are_decided_exactly() {
        let chain = markov_object(json!([["1/2", "1/2"], ["1/4", "3/4"]]));
        for (claim, expected) in [
            ("the chain is irreducible", VerificationStatus::Candidate),
            ("the chain is aperiodic", VerificationStatus::Candidate),
            ("the chain is ergodic", VerificationStatus::Candidate),
            ("the chain is periodic", VerificationStatus::Refuted),
        ] {
            let result = transfer_analogy(&TransferAnalogyInput {
                source: chain.clone(),
                target: chain.clone(),
                source_claim: Some(claim.to_owned()),
            })
            .unwrap();
            assert_eq!(result.claim_transfer_status, Some(expected), "{claim}");
        }
        let two_cycle = markov_object(json!([[0, 1], [1, 0]]));
        let result = transfer_analogy(&TransferAnalogyInput {
            source: two_cycle.clone(),
            target: two_cycle,
            source_claim: Some("the chain is periodic".to_owned()),
        })
        .unwrap();
        assert_eq!(
            result.claim_transfer_status,
            Some(VerificationStatus::Candidate)
        );
    }

    #[test]
    fn generating_function_transfers_to_linear_recurrence() {
        let generating = object(vec![
            ("domain", json!("generating_function")),
            ("numerator", json!([1])),
            ("denominator", json!([1, -1, -1])),
        ]);
        let recurrence = object(vec![
            ("domain", json!("linear_recurrence")),
            ("coefficients", json!([1, 1])),
        ]);
        let result = classify_analogy(generating.clone(), recurrence).unwrap();
        assert_eq!(result.source_signature.domain, "generating_function");
        assert_eq!(result.source_signature.recurrence_order, Some(2));
        assert_eq!(result.classification, AlignmentClass::ExactIsomorphism);
        assert_eq!(result.mapping.get("a_1"), Some(&"state_1".to_owned()));
        assert!(
            result
                .evidence
                .iter()
                .any(|item| item.kind == "witness_translation")
        );

        let (_, gf_data) = extract_object_bundle(&generating).unwrap();
        match &gf_data {
            AnalogyData::GeneratingFunction {
                recurrence,
                initial_terms,
                ..
            } => {
                assert_eq!(recurrence, &vec![q(1, 1), q(1, 1)]);
                assert_eq!(initial_terms, &vec![q(1, 1), q(1, 1)]);
            }
            other => panic!("expected generating function, got {other:?}"),
        }
    }

    #[test]
    fn generating_functions_are_compared_by_cross_multiplication() {
        let simple = object(vec![
            ("numerator", json!([1])),
            ("denominator", json!([1, -1])),
        ]);
        let equivalent = object(vec![
            ("numerator", json!([1, 1])),
            ("denominator", json!([1, 0, -1])),
        ]);
        let result = classify_analogy(simple, equivalent).unwrap();
        assert_eq!(result.classification, AlignmentClass::ExactIsomorphism);
        assert!(result.mapping.contains_key("a_0"));
    }

    #[test]
    fn markov_and_generating_function_inputs_are_validated() {
        // A row that does not sum to one is rejected.
        let not_stochastic = markov_object(json!([[1, 0], [1, 1]]));
        assert!(classify_analogy(not_stochastic.clone(), not_stochastic).is_err());
        // A denominator with Q(0) = 0 has no Taylor expansion at zero.
        let bad_generating = object(vec![
            ("numerator", json!([1])),
            ("denominator", json!([0, 1])),
        ]);
        assert!(classify_analogy(bad_generating.clone(), bad_generating).is_err());
        // Oversized generating functions are capped before extraction.
        let wide: Vec<Value> = (0..=MAX_GENERATING_FUNCTION_DEGREE + 1)
            .map(|index| json!(index))
            .collect();
        let oversized = object(vec![
            ("numerator", Value::Array(vec![json!(1)])),
            ("denominator", Value::Array(wide)),
        ]);
        assert!(classify_analogy(oversized.clone(), oversized).is_err());
    }
}
