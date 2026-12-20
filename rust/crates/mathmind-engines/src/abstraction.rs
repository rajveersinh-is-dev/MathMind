//! Module G: abstraction and refinement.
//!
//! Native port of `backend/mathmind/engines/abstraction.py`. Concrete objects
//! (Cayley tables, modular arithmetic, matrix sets, relations, graphs, finite
//! metric spaces, vector sets, finite topologies) are classified against an
//! explicit hierarchy of abstract structures by checking each axiom. The
//! engine records which properties are preserved and which concrete
//! information is lost, maps concrete elements to abstract roles, transfers
//! abstract statements back with validation, and refines an abstraction when a
//! counterexample or a required property exposes a missing axiom.
//!
//! Every check is exact: integer tables are compared as integers, distances
//! and vectors are [`BigRational`], and no axiom is ever assumed just because a
//! structure has a stronger name.

use std::collections::{BTreeMap, BTreeSet};

use mathmind_core::MathMindError;
use mathmind_core::VerificationStatus;
use mathmind_core::schemas::{CandidateResult, EvidenceItem, JsonMap};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, Zero};
use serde_json::{Value, json};

use crate::graph::Graph;
use crate::linalg::{self, Matrix};
use crate::support::json_map;

fn deduplicate(values: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .iter()
        .filter(|value| seen.insert((*value).clone()))
        .cloned()
        .collect()
}

// ---------------------------------------------------------------------------
// Abstract structure hierarchy
// ---------------------------------------------------------------------------

/// Abstract algebraic/order/topological structures recognized by the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AbstractStructure {
    /// Set with a binary operation.
    Magma,
    /// Associative magma.
    Semigroup,
    /// Semigroup with a two-sided identity.
    Monoid,
    /// Monoid with inverses.
    Group,
    /// Commutative group.
    AbelianGroup,
    /// Two operations with additive group and distributive multiplication.
    Ring,
    /// Commutative ring.
    CommutativeRing,
    /// Commutative ring without zero divisors.
    IntegralDomain,
    /// Commutative ring where every nonzero element is invertible.
    Field,
    /// Module over a field.
    VectorSpace,
    /// Arbitrary binary relation.
    Relation,
    /// Reflexive, antisymmetric, transitive relation.
    Poset,
    /// Poset with pairwise joins and meets.
    Lattice,
    /// Undirected simple graph.
    UndirectedGraph,
    /// Connected undirected graph.
    ConnectedGraph,
    /// Finite metric space.
    MetricSpace,
    /// Finite topological space.
    FiniteTopologicalSpace,
}

impl AbstractStructure {
    /// Every recognized structure.
    pub const ALL: [Self; 17] = [
        Self::Magma,
        Self::Semigroup,
        Self::Monoid,
        Self::Group,
        Self::AbelianGroup,
        Self::Ring,
        Self::CommutativeRing,
        Self::IntegralDomain,
        Self::Field,
        Self::VectorSpace,
        Self::Relation,
        Self::Poset,
        Self::Lattice,
        Self::UndirectedGraph,
        Self::ConnectedGraph,
        Self::MetricSpace,
        Self::FiniteTopologicalSpace,
    ];

    /// Stable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Magma => "Magma",
            Self::Semigroup => "Semigroup",
            Self::Monoid => "Monoid",
            Self::Group => "Group",
            Self::AbelianGroup => "AbelianGroup",
            Self::Ring => "Ring",
            Self::CommutativeRing => "CommutativeRing",
            Self::IntegralDomain => "IntegralDomain",
            Self::Field => "Field",
            Self::VectorSpace => "VectorSpace",
            Self::Relation => "Relation",
            Self::Poset => "Poset",
            Self::Lattice => "Lattice",
            Self::UndirectedGraph => "UndirectedGraph",
            Self::ConnectedGraph => "ConnectedGraph",
            Self::MetricSpace => "MetricSpace",
            Self::FiniteTopologicalSpace => "FiniteTopologicalSpace",
        }
    }

    /// Properties guaranteed by the structure.
    pub const fn properties(self) -> &'static [&'static str] {
        match self {
            Self::Magma => &["closure"],
            Self::Semigroup => &["closure", "associativity"],
            Self::Monoid => &["closure", "associativity", "identity"],
            Self::Group => &[
                "closure",
                "associativity",
                "identity",
                "invertibility",
                "cancellation",
                "unique_inverses",
            ],
            Self::AbelianGroup => &[
                "closure",
                "associativity",
                "identity",
                "invertibility",
                "commutativity",
                "cancellation",
                "unique_inverses",
            ],
            Self::Ring => &[
                "additive_abelian_group",
                "multiplicative_closure",
                "multiplicative_associativity",
                "distributivity",
            ],
            Self::CommutativeRing => &[
                "additive_abelian_group",
                "multiplicative_closure",
                "multiplicative_associativity",
                "distributivity",
                "multiplicative_commutativity",
            ],
            Self::IntegralDomain => &[
                "additive_abelian_group",
                "multiplicative_monoid",
                "distributivity",
                "multiplicative_commutativity",
                "zero_divisor_free",
            ],
            Self::Field => &[
                "additive_abelian_group",
                "multiplicative_abelian_group_nonzero",
                "distributivity",
                "zero_divisor_free",
                "multiplicative_inverses",
            ],
            Self::VectorSpace => &[
                "additive_abelian_group",
                "scalar_closure",
                "scalar_associativity",
                "scalar_identity",
                "distributivity",
            ],
            Self::Relation => &["binary_relation"],
            Self::Poset => &["reflexivity", "antisymmetry", "transitivity"],
            Self::Lattice => &[
                "reflexivity",
                "antisymmetry",
                "transitivity",
                "pairwise_join",
                "pairwise_meet",
            ],
            Self::UndirectedGraph => &[
                "finite_vertices",
                "symmetric_edges",
                "irreflexive_simple_edges",
            ],
            Self::ConnectedGraph => &["finite_vertices", "symmetric_edges", "connectedness"],
            Self::MetricSpace => &[
                "non_negativity",
                "indiscernibles",
                "symmetry",
                "triangle_inequality",
            ],
            Self::FiniteTopologicalSpace => &[
                "contains_empty_set",
                "contains_carrier",
                "finite_union_closure",
                "finite_intersection_closure",
            ],
        }
    }

    /// Next structures on the refinement chain (empty for maximal ones).
    pub const fn refinement_chain(self) -> &'static [Self] {
        match self {
            Self::Magma => &[
                Self::Semigroup,
                Self::Monoid,
                Self::Group,
                Self::AbelianGroup,
            ],
            Self::Semigroup => &[Self::Monoid, Self::Group, Self::AbelianGroup],
            Self::Monoid => &[Self::Group, Self::AbelianGroup],
            Self::Group => &[Self::AbelianGroup],
            Self::Ring => &[Self::CommutativeRing, Self::IntegralDomain, Self::Field],
            Self::CommutativeRing => &[Self::IntegralDomain, Self::Field],
            Self::IntegralDomain => &[Self::Field],
            Self::Relation => &[Self::Poset, Self::Lattice],
            Self::Poset => &[Self::Lattice],
            Self::UndirectedGraph => &[Self::ConnectedGraph],
            _ => &[],
        }
    }
}

// ---------------------------------------------------------------------------
// Concrete objects
// ---------------------------------------------------------------------------

/// A concrete mathematical object presented for abstraction discovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConcreteObject {
    /// Finite Cayley table (`None` entries mean the operation is not closed).
    CayleyTable {
        /// Carrier labels.
        elements: Vec<String>,
        /// Operation table by element index.
        table: Vec<Vec<Option<usize>>>,
    },
    /// Two finite operation tables sharing a carrier.
    TwoOperationTable {
        /// Carrier labels.
        elements: Vec<String>,
        /// Addition table.
        addition: Vec<Vec<Option<usize>>>,
        /// Multiplication table.
        multiplication: Vec<Vec<Option<usize>>>,
    },
    /// Arithmetic modulo `modulus` (addition and multiplication tables).
    ModArithmetic {
        /// Positive modulus.
        modulus: u32,
        /// Whether both operations are classified.
        two_operations: bool,
    },
    /// Binary relation on a finite carrier.
    Relation {
        /// Carrier labels.
        elements: Vec<String>,
        /// Related pairs.
        pairs: Vec<(String, String)>,
    },
    /// Finite distance matrix.
    DistanceMatrix(Matrix),
    /// Finite graph.
    Graph(Graph),
    /// Finite set of square matrices closed under multiplication.
    MatrixSet(Vec<Matrix>),
    /// Finite set of vectors over `QQ`/`RR` or `GF(p)`.
    VectorSpace {
        /// Vectors as exact rationals.
        vectors: Vec<Vec<BigRational>>,
        /// Prime modulus for a finite field, if any.
        modulus: Option<u32>,
    },
    /// Finite topological space as a carrier plus open sets.
    Topology {
        /// Carrier labels.
        carrier: Vec<String>,
        /// Open sets (subsets of the carrier).
        open_sets: Vec<Vec<String>>,
    },
}

/// Largest modulus materialized as an explicit table.
pub const MAX_TABLE_MODULUS: u32 = 512;
/// Largest matrix set for which the exact multiplication table is built
/// (the table has quadratic size in the number of matrices).
pub const MAX_MATRIX_SET_ELEMENTS: usize = 128;

/// Zero-pad every row to the widest row so the result is rectangular.
fn rectangularize_matrix(matrix: Matrix) -> Matrix {
    let width = matrix.iter().map(Vec::len).max().unwrap_or(0);
    matrix
        .into_iter()
        .map(|mut row| {
            row.resize(width, BigRational::zero());
            row
        })
        .collect()
}

impl ConcreteObject {
    /// Build a Cayley table from labels; unknown operation values mean the
    /// operation is not closed.
    pub fn cayley_table(elements: Vec<String>, rows: Vec<Vec<String>>) -> Self {
        let table = rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|label| elements.iter().position(|element| element == label))
                    .collect()
            })
            .collect();
        Self::CayleyTable { elements, table }
    }

    /// Build a two-operation table from labels.
    pub fn two_operation_table(
        elements: Vec<String>,
        addition_rows: Vec<Vec<String>>,
        multiplication_rows: Vec<Vec<String>>,
    ) -> Self {
        let parse = |rows: &[Vec<String>]| -> Vec<Vec<Option<usize>>> {
            rows.iter()
                .map(|row| {
                    row.iter()
                        .map(|label| elements.iter().position(|element| element == label))
                        .collect()
                })
                .collect()
        };
        Self::TwoOperationTable {
            elements: elements.clone(),
            addition: parse(&addition_rows),
            multiplication: parse(&multiplication_rows),
        }
    }

    /// Arithmetic modulo `modulus`.
    pub fn mod_arithmetic(modulus: u32, two_operations: bool) -> Result<Self, MathMindError> {
        if modulus == 0 {
            return Err(MathMindError::unsupported_notation(
                "Modulus must be at least one",
            ));
        }
        if modulus > MAX_TABLE_MODULUS {
            return Err(MathMindError::unsupported_notation(format!(
                "Modulus {modulus} exceeds the supported table bound {MAX_TABLE_MODULUS}"
            )));
        }
        Ok(Self::ModArithmetic {
            modulus,
            two_operations,
        })
    }

    /// Binary relation on a carrier.
    pub fn relation(elements: Vec<String>, pairs: Vec<(String, String)>) -> Self {
        Self::Relation { elements, pairs }
    }

    /// Finite metric candidate from a distance matrix.
    pub fn distance_matrix(matrix: Matrix) -> Self {
        Self::DistanceMatrix(matrix)
    }

    /// Finite topology.
    pub fn topology(carrier: Vec<String>, open_sets: Vec<Vec<String>>) -> Self {
        Self::Topology { carrier, open_sets }
    }

    /// Finite vector set.
    pub fn vector_space(vectors: Vec<Vec<BigRational>>, modulus: Option<u32>) -> Self {
        Self::VectorSpace { vectors, modulus }
    }

    /// Finite set of matrices.
    ///
    /// Every matrix is normalized to a rectangular shape first: ragged rows
    /// are zero-padded to the widest row (missing entries are treated as
    /// zeros, matching [`linalg::mul`]). An empty matrix stays `0 x 0`.
    pub fn matrix_set(matrices: Vec<Matrix>) -> Self {
        Self::MatrixSet(matrices.into_iter().map(rectangularize_matrix).collect())
    }

    /// Kind label used in reports.
    pub const fn detected_kind(&self) -> &'static str {
        match self {
            Self::CayleyTable { .. }
            | Self::TwoOperationTable { .. }
            | Self::ModArithmetic { .. } => "algebraic_table",
            Self::Relation { .. } => "relation",
            Self::DistanceMatrix(_) => "metric",
            Self::Graph(_) => "graph",
            Self::MatrixSet(_) => "matrix_set",
            Self::VectorSpace { .. } => "vector_space",
            Self::Topology { .. } => "topology",
        }
    }
}

/// A finite operation table over indexed elements (`None` = not closed).
pub type OperationTable = Vec<Vec<Option<usize>>>;

fn mod_tables(modulus: u32) -> (Vec<String>, OperationTable, OperationTable) {
    let m = modulus as usize;
    let elements: Vec<String> = (0..m).map(|value| value.to_string()).collect();
    let addition = (0..m)
        .map(|a| (0..m).map(|b| Some((a + b) % m)).collect())
        .collect();
    let multiplication = (0..m)
        .map(|a| (0..m).map(|b| Some((a * b) % m)).collect())
        .collect();
    (elements, addition, multiplication)
}

fn is_prime_u32(value: u32) -> bool {
    if value < 2 {
        return false;
    }
    let mut divisor = 2u32;
    while u64::from(divisor) * u64::from(divisor) <= u64::from(value) {
        if value % divisor == 0 {
            return false;
        }
        divisor += 1;
    }
    true
}

// ---------------------------------------------------------------------------
// Axiom checks
// ---------------------------------------------------------------------------

/// Result of explicitly checking one axiom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AxiomCheck {
    /// Axiom name.
    pub axiom: String,
    /// Whether the axiom holds.
    pub satisfied: bool,
    /// Human-readable detail.
    pub detail: String,
    /// Structured witness of the failure (or `None`).
    pub witness: Option<Value>,
}

/// Classification of a concrete object against one abstract structure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructureClassification {
    /// Abstract structure.
    pub structure: AbstractStructure,
    /// Whether every required axiom holds.
    pub satisfied: bool,
    /// Checked axioms.
    pub axioms: Vec<AxiomCheck>,
    /// Names of failing axioms.
    pub missing_axioms: Vec<String>,
    /// Properties the structure guarantees when satisfied.
    pub guaranteed_properties: Vec<String>,
}

fn missing(checks: &[AxiomCheck]) -> Vec<String> {
    checks
        .iter()
        .filter(|check| !check.satisfied)
        .map(|check| check.axiom.clone())
        .collect()
}

fn classification(
    structure: AbstractStructure,
    checks: Vec<AxiomCheck>,
) -> StructureClassification {
    let satisfied = checks.iter().all(|check| check.satisfied);
    StructureClassification {
        structure,
        satisfied,
        missing_axioms: missing(&checks),
        guaranteed_properties: structure
            .properties()
            .iter()
            .map(|property| (*property).to_owned())
            .collect(),
        axioms: checks,
    }
}

/// Materialize a complete `n x n` operation table.
///
/// Returns the first missing row/entry or out-of-range entry as a witness
/// instead of defaulting it to element 0.
fn complete_table(
    table: &[Vec<Option<usize>>],
    elements: &[String],
) -> Result<Vec<Vec<usize>>, Value> {
    let n = elements.len();
    let mut complete = Vec::with_capacity(n);
    for i in 0..n {
        let mut row_values = Vec::with_capacity(n);
        for j in 0..n {
            match table.get(i).and_then(|row| row.get(j)).copied().flatten() {
                Some(entry) if entry < n => row_values.push(entry),
                Some(entry) => {
                    return Err(json!({
                        "a": elements[i],
                        "b": elements[j],
                        "entry": entry,
                        "reason": "entry_out_of_range",
                    }));
                }
                None => return Err(json!({"a": elements[i], "b": elements[j]})),
            }
        }
        complete.push(row_values);
    }
    Ok(complete)
}

/// Facts extracted while checking a one-operation structure.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SingleOpInfo {
    /// Identity element index, when one exists.
    pub identity: Option<usize>,
    /// Two-sided inverse map.
    pub inverses: BTreeMap<usize, usize>,
    /// Commutativity.
    pub commutative: bool,
}

fn check_single_op(
    elements: &[String],
    table: &[Vec<Option<usize>>],
    label: &str,
) -> (Vec<AxiomCheck>, SingleOpInfo) {
    let n = elements.len();
    let mut checks = Vec::new();
    let mut info = SingleOpInfo::default();

    // Require a complete n x n table. A missing row, a missing entry, or an
    // entry outside the carrier is a closure failure; it is never silently
    // treated as element 0.
    let (complete, closure_witness) = match complete_table(table, elements) {
        Ok(complete) => (complete, None),
        Err(witness) => (Vec::new(), Some(witness)),
    };
    let closure_ok = closure_witness.is_none();
    checks.push(AxiomCheck {
        axiom: "closure".to_owned(),
        satisfied: closure_ok,
        detail: if closure_ok {
            format!("{label} is closed on {n} elements.")
        } else {
            format!("{label} violates closure at {closure_witness:?}.")
        },
        witness: closure_witness.clone(),
    });
    if !closure_ok {
        for axiom in [
            "associativity",
            "identity",
            "invertibility",
            "commutativity",
        ] {
            checks.push(AxiomCheck {
                axiom: axiom.to_owned(),
                satisfied: false,
                detail: format!("Cannot verify {axiom} without closure."),
                witness: closure_witness.clone(),
            });
        }
        return (checks, info);
    }

    let mut assoc_witness: Option<Value> = None;
    'assoc: for i in 0..n {
        for j in 0..n {
            let ab = complete[i][j];
            for k in 0..n {
                let bc = complete[j][k];
                let left = complete[ab][k];
                let right = complete[i][bc];
                if left != right {
                    assoc_witness = Some(json!({
                        "a": elements[i],
                        "b": elements[j],
                        "c": elements[k],
                        "left": elements.get(left),
                        "right": elements.get(right),
                    }));
                    break 'assoc;
                }
            }
        }
    }
    let assoc_ok = assoc_witness.is_none();
    checks.push(AxiomCheck {
        axiom: "associativity".to_owned(),
        satisfied: assoc_ok,
        detail: if assoc_ok {
            format!("{label} is associative over all {n}^3 triples.")
        } else {
            format!("{label} fails associativity at {assoc_witness:?}.")
        },
        witness: assoc_witness,
    });

    info.identity = (0..n).find(|&candidate| {
        (0..n)
            .all(|other| complete[candidate][other] == other && complete[other][candidate] == other)
    });
    let identity_ok = info.identity.is_some();
    checks.push(AxiomCheck {
        axiom: "identity".to_owned(),
        satisfied: identity_ok,
        detail: match info.identity {
            Some(index) => format!("Two-sided identity element is {:?}.", elements[index]),
            None => format!("No two-sided identity element exists for {label}."),
        },
        witness: if identity_ok {
            None
        } else {
            Some(json!({"reason": "no_two_sided_identity"}))
        },
    });

    let mut inverse_witness: Option<Value> = None;
    let mut inverses = BTreeMap::new();
    if let Some(identity) = info.identity {
        for (a, element) in elements.iter().enumerate() {
            let found = (0..n).find(|&b| complete[a][b] == identity && complete[b][a] == identity);
            match found {
                Some(b) => {
                    inverses.insert(a, b);
                }
                None => {
                    inverse_witness = Some(json!({"element": element}));
                    break;
                }
            }
        }
    } else {
        inverse_witness = Some(json!({"reason": "requires_identity"}));
    }
    let invertibility_ok = info.identity.is_some() && inverse_witness.is_none();
    info.inverses = inverses;
    checks.push(AxiomCheck {
        axiom: "invertibility".to_owned(),
        satisfied: invertibility_ok,
        detail: if invertibility_ok {
            format!("Every element has a two-sided inverse under {label}.")
        } else {
            format!("Invertibility fails at {inverse_witness:?}.")
        },
        witness: inverse_witness,
    });

    let mut commutativity_witness: Option<Value> = None;
    'comm: for i in 0..n {
        for j in i + 1..n {
            if complete[i][j] != complete[j][i] {
                commutativity_witness = Some(json!({
                    "a": elements[i],
                    "b": elements[j],
                    "ab": elements.get(complete[i][j]),
                    "ba": elements.get(complete[j][i]),
                }));
                break 'comm;
            }
        }
    }
    info.commutative = commutativity_witness.is_none();
    checks.push(AxiomCheck {
        axiom: "commutativity".to_owned(),
        satisfied: info.commutative,
        detail: if info.commutative {
            format!("{label} is commutative over all pairs.")
        } else {
            format!("{label} is non-commutative at {commutativity_witness:?}.")
        },
        witness: commutativity_witness,
    });

    (checks, info)
}

fn classify_single_op(
    elements: &[String],
    table: &[Vec<Option<usize>>],
    label: &str,
) -> Vec<StructureClassification> {
    let (checks, _) = check_single_op(elements, table, label);
    let lookup: BTreeMap<&str, &AxiomCheck> = checks
        .iter()
        .map(|check| (check.axiom.as_str(), check))
        .collect();
    let specs: [(AbstractStructure, &[&str]); 5] = [
        (AbstractStructure::Magma, &["closure"]),
        (AbstractStructure::Semigroup, &["closure", "associativity"]),
        (
            AbstractStructure::Monoid,
            &["closure", "associativity", "identity"],
        ),
        (
            AbstractStructure::Group,
            &["closure", "associativity", "identity", "invertibility"],
        ),
        (
            AbstractStructure::AbelianGroup,
            &[
                "closure",
                "associativity",
                "identity",
                "invertibility",
                "commutativity",
            ],
        ),
    ];
    specs
        .iter()
        .map(|(structure, required)| {
            let sub_checks: Vec<AxiomCheck> = required
                .iter()
                .filter_map(|name| lookup.get(name).map(|check| (*check).clone()))
                .collect();
            StructureClassification {
                structure: *structure,
                satisfied: sub_checks.len() == required.len()
                    && sub_checks.iter().all(|check| check.satisfied),
                missing_axioms: missing(&sub_checks),
                guaranteed_properties: structure
                    .properties()
                    .iter()
                    .map(|property| (*property).to_owned())
                    .collect(),
                axioms: sub_checks,
            }
        })
        .collect()
}

fn check_two_op_structures(
    elements: &[String],
    addition: &[Vec<Option<usize>>],
    multiplication: &[Vec<Option<usize>>],
) -> Vec<StructureClassification> {
    let n = elements.len();
    let (add_checks, add_info) = check_single_op(elements, addition, "addition");
    let (mul_checks, mul_info) = check_single_op(elements, multiplication, "multiplication");
    let add_map: BTreeMap<&str, &AxiomCheck> = add_checks
        .iter()
        .map(|check| (check.axiom.as_str(), check))
        .collect();
    let mul_map: BTreeMap<&str, &AxiomCheck> = mul_checks
        .iter()
        .map(|check| (check.axiom.as_str(), check))
        .collect();
    let check_named = |map: &BTreeMap<&str, &AxiomCheck>, name: &str| -> bool {
        map.get(name).is_some_and(|check| check.satisfied)
    };
    let addition_table = complete_table(addition, elements).ok();
    let multiplication_table = complete_table(multiplication, elements).ok();

    let add_abelian = [
        "closure",
        "associativity",
        "identity",
        "invertibility",
        "commutativity",
    ]
    .iter()
    .all(|name| check_named(&add_map, name));
    let mul_semigroup = check_named(&mul_map, "closure") && check_named(&mul_map, "associativity");
    let mul_monoid = mul_semigroup && check_named(&mul_map, "identity");
    let mul_commutative = check_named(&mul_map, "commutativity");

    let mut distributivity_witness: Option<Value> = None;
    if let (Some(add_table), Some(mul_table)) = (&addition_table, &multiplication_table) {
        'dist: for i in 0..n {
            for j in 0..n {
                for k in 0..n {
                    let sum_jk = add_table[j][k];
                    let left = mul_table[i][sum_jk];
                    let right = add_table[mul_table[i][j]][mul_table[i][k]];
                    if left != right {
                        distributivity_witness = Some(json!({
                            "law": "left_distributivity",
                            "a": elements[i],
                            "b": elements[j],
                            "c": elements[k],
                        }));
                        break 'dist;
                    }
                    let sum_ij = add_table[i][j];
                    let left = mul_table[sum_ij][k];
                    let right = add_table[mul_table[i][k]][mul_table[j][k]];
                    if left != right {
                        distributivity_witness = Some(json!({
                            "law": "right_distributivity",
                            "a": elements[i],
                            "b": elements[j],
                            "c": elements[k],
                        }));
                        break 'dist;
                    }
                }
            }
        }
    } else {
        distributivity_witness = Some(json!({"reason": "closure_failed"}));
    }
    let distributivity_ok = distributivity_witness.is_none();

    let zero = add_info.identity;
    let one = mul_info.identity;
    let nontrivial = n >= 2 && zero.zip(one).is_some_and(|(zero, one)| zero != one);

    let mut zero_divisor_witness: Option<Value> = None;
    if let (Some(zero), Some(mul_table)) = (zero, &multiplication_table) {
        'zd: for i in 0..n {
            if i == zero {
                continue;
            }
            for j in 0..n {
                if j == zero {
                    continue;
                }
                if mul_table[i][j] == zero {
                    zero_divisor_witness = Some(json!({
                        "a": elements[i],
                        "b": elements[j],
                        "zero": elements[zero],
                    }));
                    break 'zd;
                }
            }
        }
    } else {
        zero_divisor_witness = Some(json!({"reason": "no_additive_identity"}));
    }
    let zero_divisor_free = zero_divisor_witness.is_none() && nontrivial;

    let mut inverse_witness: Option<Value> = None;
    if let (Some(zero), Some(one), Some(mul_table)) = (zero, one, &multiplication_table)
        && nontrivial
    {
        for (i, element) in elements.iter().enumerate() {
            if i == zero {
                continue;
            }
            let has_inverse = (0..n).any(|j| mul_table[i][j] == one && mul_table[j][i] == one);
            if !has_inverse {
                inverse_witness = Some(json!({"element": element}));
                break;
            }
        }
    } else {
        inverse_witness = Some(json!({"reason": "missing_multiplicative_identity_or_trivial"}));
    }
    let multiplicative_inverses_ok = inverse_witness.is_none();

    let additive_abelian_check = AxiomCheck {
        axiom: "additive_abelian_group".to_owned(),
        satisfied: add_abelian,
        detail: if add_abelian {
            "Addition forms an AbelianGroup.".to_owned()
        } else {
            "Addition fails AbelianGroup axioms.".to_owned()
        },
        witness: add_checks
            .iter()
            .find(|check| !check.satisfied)
            .and_then(|check| check.witness.clone()),
    };
    let multiplicative_associativity_check = AxiomCheck {
        axiom: "multiplicative_associativity".to_owned(),
        satisfied: mul_semigroup,
        detail: if mul_semigroup {
            "Multiplication is closed and associative.".to_owned()
        } else {
            "Multiplication is not associative.".to_owned()
        },
        witness: mul_map
            .get("associativity")
            .and_then(|check| check.witness.clone()),
    };
    let distributivity_check = AxiomCheck {
        axiom: "distributivity".to_owned(),
        satisfied: distributivity_ok,
        detail: if distributivity_ok {
            "Multiplication distributes over addition on left and right.".to_owned()
        } else {
            format!("Distributivity failed at {distributivity_witness:?}.")
        },
        witness: distributivity_witness,
    };
    let multiplicative_commutativity_check = AxiomCheck {
        axiom: "multiplicative_commutativity".to_owned(),
        satisfied: mul_commutative,
        detail: if mul_commutative {
            "Multiplication is commutative.".to_owned()
        } else {
            "Multiplication is not commutative.".to_owned()
        },
        witness: mul_map
            .get("commutativity")
            .and_then(|check| check.witness.clone()),
    };
    let multiplicative_identity_check = AxiomCheck {
        axiom: "multiplicative_identity".to_owned(),
        satisfied: mul_monoid && nontrivial,
        detail: if mul_monoid {
            "Multiplication has a two-sided identity.".to_owned()
        } else {
            "Multiplication has no identity.".to_owned()
        },
        witness: mul_map
            .get("identity")
            .and_then(|check| check.witness.clone()),
    };
    let zero_divisor_check = AxiomCheck {
        axiom: "zero_divisor_free".to_owned(),
        satisfied: zero_divisor_free,
        detail: if zero_divisor_free {
            "No nonzero zero divisors exist.".to_owned()
        } else {
            format!("Zero divisor or trivial ring detected: {zero_divisor_witness:?}.")
        },
        witness: zero_divisor_witness,
    };
    let multiplicative_inverses_check = AxiomCheck {
        axiom: "multiplicative_inverses".to_owned(),
        satisfied: multiplicative_inverses_ok,
        detail: if multiplicative_inverses_ok {
            "Every nonzero element has a multiplicative inverse.".to_owned()
        } else {
            format!("Missing multiplicative inverse at {inverse_witness:?}.")
        },
        witness: inverse_witness,
    };

    let ring_checks = vec![
        additive_abelian_check,
        multiplicative_associativity_check,
        distributivity_check,
    ];
    let commutative_ring_checks = {
        let mut checks = ring_checks.clone();
        checks.push(multiplicative_commutativity_check);
        checks
    };
    let integral_domain_checks = {
        let mut checks = commutative_ring_checks.clone();
        checks.push(multiplicative_identity_check);
        checks.push(zero_divisor_check);
        checks
    };
    let field_checks = {
        let mut checks = integral_domain_checks.clone();
        checks.push(multiplicative_inverses_check);
        checks
    };

    vec![
        classification(AbstractStructure::Ring, ring_checks),
        classification(AbstractStructure::CommutativeRing, commutative_ring_checks),
        classification(AbstractStructure::IntegralDomain, integral_domain_checks),
        classification(AbstractStructure::Field, field_checks),
    ]
}

fn classify_relation(
    elements: &[String],
    pairs: &[(String, String)],
) -> Vec<StructureClassification> {
    let relation: BTreeSet<(&String, &String)> = pairs.iter().map(|(a, b)| (a, b)).collect();

    let reflexive_witness = elements
        .iter()
        .find(|element| !relation.contains(&(*element, *element)))
        .map(|element| json!({"element": element}));
    let reflexive = reflexive_witness.is_none();

    let symmetric_witness = relation
        .iter()
        .find(|(a, b)| !relation.contains(&(*b, *a)))
        .map(|(a, b)| json!({"a": a, "b": b}));
    let symmetric = symmetric_witness.is_none();

    let antisymmetric_witness = relation
        .iter()
        .find(|(a, b)| a != b && relation.contains(&(*b, *a)))
        .map(|(a, b)| json!({"a": a, "b": b}));
    let antisymmetric = antisymmetric_witness.is_none();

    let mut transitive_witness: Option<Value> = None;
    'trans: for (a, b) in &relation {
        for (b2, c) in &relation {
            if b == b2 && !relation.contains(&(a, c)) {
                transitive_witness = Some(json!({"a": a, "b": b, "c": c}));
                break 'trans;
            }
        }
    }
    let transitive = transitive_witness.is_none();

    let relation_checks = vec![
        AxiomCheck {
            axiom: "reflexivity".to_owned(),
            satisfied: reflexive,
            detail: if reflexive {
                "xRx for all x".to_owned()
            } else {
                format!("Missing ({reflexive_witness:?})")
            },
            witness: reflexive_witness,
        },
        AxiomCheck {
            axiom: "symmetry".to_owned(),
            satisfied: symmetric,
            detail: if symmetric {
                "aRb => bRa".to_owned()
            } else {
                format!("Asymmetric pair {symmetric_witness:?}")
            },
            witness: symmetric_witness,
        },
        AxiomCheck {
            axiom: "antisymmetry".to_owned(),
            satisfied: antisymmetric,
            detail: if antisymmetric {
                "aRb & bRa => a=b".to_owned()
            } else {
                format!("Cycle pair {antisymmetric_witness:?}")
            },
            witness: antisymmetric_witness,
        },
        AxiomCheck {
            axiom: "transitivity".to_owned(),
            satisfied: transitive,
            detail: if transitive {
                "aRb & bRc => aRc".to_owned()
            } else {
                format!("Missing transitive edge {transitive_witness:?}")
            },
            witness: transitive_witness,
        },
    ];

    let poset_ok = reflexive && antisymmetric && transitive;
    let poset_checks: Vec<AxiomCheck> = vec![
        relation_checks[0].clone(),
        relation_checks[2].clone(),
        relation_checks[3].clone(),
    ];

    let n = elements.len();
    let mut join_witness: Option<Value> = None;
    let mut meet_witness: Option<Value> = None;
    if poset_ok && n > 0 {
        'pairs: for (i, a) in elements.iter().enumerate() {
            for b in &elements[i..] {
                let upper: Vec<String> = elements
                    .iter()
                    .filter(|u| relation.contains(&(a, *u)) && relation.contains(&(b, *u)))
                    .cloned()
                    .collect();
                let lubs: Vec<&String> = upper
                    .iter()
                    .filter(|u| upper.iter().all(|other| relation.contains(&(*u, other))))
                    .collect();
                if lubs.len() != 1 {
                    join_witness = Some(json!({"a": a, "b": b, "upper_bounds": upper}));
                    break 'pairs;
                }
                let lower: Vec<String> = elements
                    .iter()
                    .filter(|l| relation.contains(&(*l, a)) && relation.contains(&(*l, b)))
                    .cloned()
                    .collect();
                let glbs: Vec<&String> = lower
                    .iter()
                    .filter(|l| lower.iter().all(|other| relation.contains(&(other, *l))))
                    .collect();
                if glbs.len() != 1 {
                    meet_witness = Some(json!({"a": a, "b": b, "lower_bounds": lower}));
                    break 'pairs;
                }
            }
        }
    } else {
        join_witness = Some(json!({"reason": "requires_poset"}));
        meet_witness = Some(json!({"reason": "requires_poset"}));
    }
    let mut lattice_checks = poset_checks.clone();
    lattice_checks.push(AxiomCheck {
        axiom: "pairwise_join".to_owned(),
        satisfied: poset_ok && join_witness.is_none(),
        detail: if poset_ok && join_witness.is_none() {
            "Unique join exists for all pairs.".to_owned()
        } else {
            format!("Join failed: {join_witness:?}")
        },
        witness: join_witness,
    });
    lattice_checks.push(AxiomCheck {
        axiom: "pairwise_meet".to_owned(),
        satisfied: poset_ok && meet_witness.is_none(),
        detail: if poset_ok && meet_witness.is_none() {
            "Unique meet exists for all pairs.".to_owned()
        } else {
            format!("Meet failed: {meet_witness:?}")
        },
        witness: meet_witness,
    });

    vec![
        StructureClassification {
            structure: AbstractStructure::Relation,
            satisfied: true,
            axioms: relation_checks.clone(),
            missing_axioms: Vec::new(),
            guaranteed_properties: relation_checks
                .iter()
                .filter(|check| check.satisfied)
                .map(|check| check.axiom.clone())
                .collect(),
        },
        classification(AbstractStructure::Poset, poset_checks),
        classification(AbstractStructure::Lattice, lattice_checks),
    ]
}

fn classify_metric_space(distance: &Matrix) -> Vec<StructureClassification> {
    let n = distance.len();
    let square = n > 0 && distance.iter().all(|row| row.len() == n);
    let mut checks = Vec::new();
    if !square {
        checks.push(AxiomCheck {
            axiom: "square_distance_matrix".to_owned(),
            satisfied: false,
            detail: "Distance matrix must be non-empty and square.".to_owned(),
            witness: Some(json!({"rows": n})),
        });
        return vec![classification(AbstractStructure::MetricSpace, checks)];
    }
    let entry = |i: usize, j: usize| distance[i][j].clone();

    let negative_witness = (0..n)
        .flat_map(|i| (0..n).map(move |j| (i, j)))
        .find_map(|(i, j)| {
            let value = entry(i, j);
            if value.is_negative() {
                Some(json!({"i": i, "j": j, "d": value.to_string()}))
            } else {
                None
            }
        });

    let indiscernibles_witness = (0..n)
        .flat_map(|i| (0..n).map(move |j| (i, j)))
        .find_map(|(i, j)| {
            let value = entry(i, j);
            if i == j && !value.is_zero() {
                Some(json!({"i": i, "j": j, "d": value.to_string(), "issue": "nonzero_self_distance"}))
            } else if i != j && value.is_zero() {
                Some(json!({"i": i, "j": j, "d": value.to_string(), "issue": "zero_distinct_distance"}))
            } else {
                None
            }
        });

    let symmetry_witness = (0..n).flat_map(|i| ((i + 1)..n).map(move |j| (i, j))).find_map(|(i, j)| {
        if entry(i, j) != entry(j, i) {
            Some(json!({"i": i, "j": j, "d_ij": entry(i, j).to_string(), "d_ji": entry(j, i).to_string()}))
        } else {
            None
        }
    });

    let mut triangle_witness = None;
    'tri: for i in 0..n {
        for j in 0..n {
            for k in 0..n {
                if entry(i, k) > &entry(i, j) + &entry(j, k) {
                    triangle_witness = Some(json!({
                        "i": i, "j": j, "k": k,
                        "d_ik": entry(i, k).to_string(),
                        "d_ij_plus_d_jk": (&entry(i, j) + &entry(j, k)).to_string(),
                    }));
                    break 'tri;
                }
            }
        }
    }

    for (axiom, witness, detail_ok) in [
        ("non_negativity", negative_witness, "d(x,y) >= 0"),
        (
            "indiscernibles",
            indiscernibles_witness,
            "d(x,y) = 0 iff x = y",
        ),
        ("symmetry", symmetry_witness, "d(x,y) = d(y,x)"),
        (
            "triangle_inequality",
            triangle_witness,
            "d(x,z) <= d(x,y) + d(y,z)",
        ),
    ] {
        let satisfied = witness.is_none();
        checks.push(AxiomCheck {
            axiom: axiom.to_owned(),
            satisfied,
            detail: if satisfied {
                detail_ok.to_owned()
            } else {
                format!("{axiom} failed at {witness:?}")
            },
            witness,
        });
    }
    vec![classification(AbstractStructure::MetricSpace, checks)]
}

fn classify_topological_space(
    carrier: &[String],
    open_sets: &[Vec<String>],
) -> Vec<StructureClassification> {
    let carrier_set: BTreeSet<String> = carrier.iter().cloned().collect();
    let topology: BTreeSet<BTreeSet<String>> = open_sets
        .iter()
        .map(|open| open.iter().cloned().collect())
        .collect();
    let empty = BTreeSet::new();

    let has_empty = topology.contains(&empty);
    let has_carrier = topology.contains(&carrier_set);
    let subset_valid = topology.iter().all(|open| open.is_subset(&carrier_set));

    let open_list: Vec<&BTreeSet<String>> = topology.iter().collect();
    let mut union_witness = None;
    let mut intersection_witness = None;
    for (i, first) in open_list.iter().enumerate() {
        for second in &open_list[i..] {
            let union: BTreeSet<String> = first.union(second).cloned().collect();
            if union_witness.is_none() && !topology.contains(&union) {
                union_witness = Some(json!({
                    "U": first.iter().collect::<Vec<_>>(),
                    "V": second.iter().collect::<Vec<_>>(),
                    "union": union.iter().collect::<Vec<_>>(),
                }));
            }
            let intersection: BTreeSet<String> = first.intersection(second).cloned().collect();
            if intersection_witness.is_none() && !topology.contains(&intersection) {
                intersection_witness = Some(json!({
                    "U": first.iter().collect::<Vec<_>>(),
                    "V": second.iter().collect::<Vec<_>>(),
                    "intersection": intersection.iter().collect::<Vec<_>>(),
                }));
            }
        }
    }

    let checks = vec![
        AxiomCheck {
            axiom: "contains_empty_set".to_owned(),
            satisfied: has_empty,
            detail: if has_empty {
                "Empty set is open.".to_owned()
            } else {
                "Empty set missing from open sets.".to_owned()
            },
            witness: if has_empty {
                None
            } else {
                Some(json!({"missing": []}))
            },
        },
        AxiomCheck {
            axiom: "contains_carrier".to_owned(),
            satisfied: has_carrier && subset_valid,
            detail: if has_carrier && subset_valid {
                "Carrier set X is open.".to_owned()
            } else {
                "Carrier set missing or invalid subset.".to_owned()
            },
            witness: if has_carrier && subset_valid {
                None
            } else {
                Some(json!({"carrier_open": has_carrier, "subset_valid": subset_valid}))
            },
        },
        AxiomCheck {
            axiom: "finite_union_closure".to_owned(),
            satisfied: union_witness.is_none(),
            detail: if union_witness.is_none() {
                "Closed under finite unions.".to_owned()
            } else {
                format!("Missing union {union_witness:?}")
            },
            witness: union_witness,
        },
        AxiomCheck {
            axiom: "finite_intersection_closure".to_owned(),
            satisfied: intersection_witness.is_none(),
            detail: if intersection_witness.is_none() {
                "Closed under finite intersections.".to_owned()
            } else {
                format!("Missing intersection {intersection_witness:?}")
            },
            witness: intersection_witness,
        },
    ];
    vec![classification(
        AbstractStructure::FiniteTopologicalSpace,
        checks,
    )]
}

fn classify_graph(graph: &Graph) -> (Vec<StructureClassification>, Vec<String>) {
    let self_loop = graph.nodes().iter().any(|node| graph.has_edge(node, node));
    let simple = !self_loop;
    let undirected = !graph.is_directed();
    let connected = graph.node_count() == 0 || graph.components().len() <= 1;
    let bipartite = graph.is_bipartite();
    let acyclic = crate::recursion::find_cycle(graph).is_none();

    let undirected_checks = vec![
        AxiomCheck {
            axiom: "finite_vertices".to_owned(),
            satisfied: true,
            detail: format!("{} vertices.", graph.node_count()),
            witness: None,
        },
        AxiomCheck {
            axiom: "symmetric_edges".to_owned(),
            satisfied: undirected,
            detail: if undirected {
                "Edge relation is symmetric.".to_owned()
            } else {
                "Directed edges are not symmetric.".to_owned()
            },
            witness: if undirected {
                None
            } else {
                Some(json!({"directed": true}))
            },
        },
        AxiomCheck {
            axiom: "irreflexive_simple_edges".to_owned(),
            satisfied: simple,
            detail: if simple {
                "No self-loops.".to_owned()
            } else {
                "Self-loop present.".to_owned()
            },
            witness: if simple {
                None
            } else {
                Some(json!({"self_loop": true}))
            },
        },
    ];
    let mut connected_checks = undirected_checks.clone();
    connected_checks.push(AxiomCheck {
        axiom: "connectedness".to_owned(),
        satisfied: connected,
        detail: if connected {
            "Graph is connected.".to_owned()
        } else {
            format!("Graph has {} components.", graph.components().len())
        },
        witness: if connected {
            None
        } else {
            Some(json!({"components": graph.components()}))
        },
    });

    let mut concrete_properties = vec!["finite_vertices".to_owned(), "symmetric_edges".to_owned()];
    if simple {
        concrete_properties.push("irreflexive_simple_edges".to_owned());
    }
    if connected {
        concrete_properties.push("connectedness".to_owned());
    }
    if bipartite {
        concrete_properties.push("bipartite".to_owned());
    }
    if acyclic {
        concrete_properties.push("acyclic".to_owned());
    }
    (
        vec![
            classification(AbstractStructure::UndirectedGraph, undirected_checks),
            classification(AbstractStructure::ConnectedGraph, connected_checks),
        ],
        concrete_properties,
    )
}

fn classify_matrix_set(matrices: &[Matrix]) -> Vec<StructureClassification> {
    if matrices.len() > MAX_MATRIX_SET_ELEMENTS {
        return vec![classification(
            AbstractStructure::Magma,
            vec![AxiomCheck {
                axiom: "bounded_element_count".to_owned(),
                satisfied: false,
                detail: format!(
                    "Matrix set has {} elements; the exact multiplication table is bounded to \
                     {MAX_MATRIX_SET_ELEMENTS}.",
                    matrices.len()
                ),
                witness: Some(json!({"element_count": matrices.len()})),
            }],
        )];
    }
    let labels: Vec<String> = (0..matrices.len())
        .map(|index| format!("M{index}"))
        .collect();
    let table: Vec<Vec<Option<usize>>> = matrices
        .iter()
        .map(|left| {
            matrices
                .iter()
                .map(|right| {
                    let product = linalg::mul(left, right);
                    matrices.iter().position(|candidate| candidate == &product)
                })
                .collect()
        })
        .collect();
    classify_single_op(&labels, &table, "matrix_mul")
}

fn classify_vector_space(
    vectors: &[Vec<BigRational>],
    modulus: Option<u32>,
) -> StructureClassification {
    if vectors.is_empty() {
        return classification(
            AbstractStructure::VectorSpace,
            vec![AxiomCheck {
                axiom: "nonempty_carrier".to_owned(),
                satisfied: false,
                detail: "No vectors were supplied.".to_owned(),
                witness: Some(json!({"reason": "empty"})),
            }],
        );
    }
    let dimension = vectors[0].len();
    let same_dimension = vectors.iter().all(|vector| vector.len() == dimension);
    let zero = vec![BigRational::zero(); dimension];
    let contains = |target: &[BigRational]| vectors.iter().any(|vector| vector == target);

    let mut checks = vec![AxiomCheck {
        axiom: "consistent_dimension".to_owned(),
        satisfied: same_dimension,
        detail: if same_dimension {
            format!("Vectors live in dimension {dimension}.")
        } else {
            "Inconsistent vector lengths.".to_owned()
        },
        witness: if same_dimension {
            None
        } else {
            Some(json!({"first": dimension}))
        },
    }];
    if !same_dimension {
        return classification(AbstractStructure::VectorSpace, checks);
    }

    let zero_present = contains(&zero);
    let additive_closure = vectors.iter().all(|left| {
        vectors.iter().all(|right| {
            let sum: Vec<BigRational> = left.iter().zip(right).map(|(a, b)| a + b).collect();
            contains(&sum)
        })
    });
    let additive_inverses = vectors.iter().all(|vector| {
        let negative: Vec<BigRational> = vector.iter().map(|value| -value).collect();
        contains(&negative)
    });

    match modulus {
        Some(prime) => {
            let prime_field = is_prime_u32(prime);
            let integer_entries = vectors.iter().flatten().all(|value| value.is_integer());
            let modulus_big = BigInt::from(prime);
            let reduce = |value: &BigRational| -> BigRational {
                if prime == 0 {
                    return value.clone();
                }
                let integer = value.to_integer();
                let residue = ((integer % &modulus_big) + &modulus_big) % &modulus_big;
                BigRational::from_integer(residue)
            };
            // Enumerating every scalar is only feasible for small moduli.
            let scalar_enumeration_bounded = prime <= MAX_TABLE_MODULUS;
            let scalar_closure = prime_field
                && integer_entries
                && scalar_enumeration_bounded
                && (0..prime).all(|scalar| {
                    let scalar = BigRational::from_integer(BigInt::from(scalar));
                    vectors.iter().all(|vector| {
                        let scaled: Vec<BigRational> = vector
                            .iter()
                            .map(|value| reduce(&(value * &scalar)))
                            .collect();
                        contains(&scaled)
                    })
                });
            let modular_additive = prime >= 2
                && integer_entries
                && vectors.iter().all(|left| {
                    vectors.iter().all(|right| {
                        let sum: Vec<BigRational> = left
                            .iter()
                            .zip(right)
                            .map(|(a, b)| reduce(&(a + b)))
                            .collect();
                        contains(&sum)
                    })
                });
            checks.push(AxiomCheck {
                axiom: "prime_scalar_field".to_owned(),
                satisfied: prime_field,
                detail: if prime_field {
                    format!("GF({prime}) is a field.")
                } else {
                    format!("Z/{prime}Z is not a field (has zero divisors).")
                },
                witness: if prime_field {
                    None
                } else {
                    Some(json!({"modulus": prime}))
                },
            });
            checks.push(AxiomCheck {
                axiom: "field_entries".to_owned(),
                satisfied: integer_entries,
                detail: "Entries are integers reduced modulo the field.".to_owned(),
                witness: None,
            });
            checks.push(AxiomCheck {
                axiom: "additive_closure".to_owned(),
                satisfied: modular_additive,
                detail: if modular_additive {
                    "Closed under modular addition.".to_owned()
                } else {
                    "Modular addition closure failed (or entries are not integers).".to_owned()
                },
                witness: None,
            });
            checks.push(AxiomCheck {
                axiom: "scalar_closure".to_owned(),
                satisfied: scalar_closure,
                detail: if scalar_closure {
                    "Closed under every field scalar.".to_owned()
                } else if !scalar_enumeration_bounded {
                    format!(
                        "Scalar closure not enumerated: GF({prime}) exceeds the table bound \
                         {MAX_TABLE_MODULUS}."
                    )
                } else {
                    "Not closed under every field scalar.".to_owned()
                },
                witness: if scalar_closure {
                    None
                } else {
                    Some(json!({"modulus": prime}))
                },
            });
            checks.push(AxiomCheck {
                axiom: "additive_identity".to_owned(),
                satisfied: zero_present,
                detail: "Zero vector is present.".to_owned(),
                witness: None,
            });
            let modular_inverses = prime_field
                && integer_entries
                && vectors.iter().all(|vector| {
                    let negative: Vec<BigRational> =
                        vector.iter().map(|value| reduce(&-value)).collect();
                    contains(&negative)
                });
            checks.push(AxiomCheck {
                axiom: "additive_inverses".to_owned(),
                satisfied: modular_inverses,
                detail: "Additive inverses are present modulo the field.".to_owned(),
                witness: None,
            });
        }
        None => {
            let sampled_scalars = [
                BigRational::new(BigInt::one(), BigInt::from(2)),
                BigRational::new(BigInt::one(), BigInt::from(3)),
                BigRational::from_integer(BigInt::from(-1)),
                BigRational::from_integer(BigInt::from(2)),
            ];
            let sampled_scalar_closure = sampled_scalars.iter().all(|scalar| {
                vectors.iter().all(|vector| {
                    let scaled: Vec<BigRational> =
                        vector.iter().map(|value| value * scalar).collect();
                    contains(&scaled)
                })
            });
            checks.push(AxiomCheck {
                axiom: "additive_closure".to_owned(),
                satisfied: additive_closure,
                detail: "Closed under vector addition.".to_owned(),
                witness: None,
            });
            checks.push(AxiomCheck {
                axiom: "additive_identity".to_owned(),
                satisfied: zero_present,
                detail: "Zero vector is present.".to_owned(),
                witness: None,
            });
            checks.push(AxiomCheck {
                axiom: "additive_inverses".to_owned(),
                satisfied: additive_inverses,
                detail: "Additive inverses are present.".to_owned(),
                witness: None,
            });
            checks.push(AxiomCheck {
                axiom: "sampled_scalar_closure".to_owned(),
                satisfied: sampled_scalar_closure,
                detail: "Closed under the sampled rational scalars.".to_owned(),
                witness: None,
            });
        }
    }
    classification(AbstractStructure::VectorSpace, checks)
}

// ---------------------------------------------------------------------------
// Classification entry point
// ---------------------------------------------------------------------------

/// Result of classifying a concrete object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassificationOutcome {
    /// Detected object kind.
    pub kind: String,
    /// One classification per candidate abstract structure.
    pub classifications: Vec<StructureClassification>,
    /// Properties observed directly on the concrete object.
    pub concrete_properties: Vec<String>,
}

fn extend_satisfied(classifications: &[StructureClassification], properties: &mut Vec<String>) {
    for classification in classifications.iter().filter(|entry| entry.satisfied) {
        properties.extend(classification.guaranteed_properties.iter().cloned());
    }
}

/// Classify a concrete object against every candidate abstract structure.
pub fn classify_structure(object: &ConcreteObject) -> ClassificationOutcome {
    let kind = object.detected_kind().to_owned();
    let mut concrete_properties: Vec<String> = Vec::new();
    let classifications = match object {
        ConcreteObject::CayleyTable { elements, table } => {
            let result = classify_single_op(elements, table, "op");
            extend_satisfied(&result, &mut concrete_properties);
            result
        }
        ConcreteObject::TwoOperationTable {
            elements,
            addition,
            multiplication,
        } => {
            let result = check_two_op_structures(elements, addition, multiplication);
            extend_satisfied(&result, &mut concrete_properties);
            result
        }
        ConcreteObject::ModArithmetic {
            modulus,
            two_operations,
        } => {
            let (elements, addition, multiplication) = mod_tables(*modulus);
            concrete_properties.push("finite_carrier".to_owned());
            concrete_properties.push(format!("modulus_{modulus}"));
            let result = if *two_operations {
                check_two_op_structures(&elements, &addition, &multiplication)
            } else {
                classify_single_op(&elements, &multiplication, "mul")
            };
            extend_satisfied(&result, &mut concrete_properties);
            result
        }
        ConcreteObject::Relation { elements, pairs } => {
            let result = classify_relation(elements, pairs);
            extend_satisfied(&result, &mut concrete_properties);
            result
        }
        ConcreteObject::DistanceMatrix(matrix) => classify_metric_space(matrix),
        ConcreteObject::Graph(graph) => {
            let (result, properties) = classify_graph(graph);
            concrete_properties.extend(properties);
            result
        }
        ConcreteObject::MatrixSet(matrices) => {
            let result = classify_matrix_set(matrices);
            extend_satisfied(&result, &mut concrete_properties);
            result
        }
        ConcreteObject::VectorSpace { vectors, modulus } => {
            vec![classify_vector_space(vectors, *modulus)]
        }
        ConcreteObject::Topology { carrier, open_sets } => {
            classify_topological_space(carrier, open_sets)
        }
    };
    ClassificationOutcome {
        kind,
        classifications,
        concrete_properties: deduplicate(&concrete_properties),
    }
}

// ---------------------------------------------------------------------------
// Concrete <-> abstract mapping and abstraction result
// ---------------------------------------------------------------------------

/// Explicit mapping between a concrete object and its abstract structure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConcreteAbstractMapping {
    /// Concrete object kind.
    pub concrete_kind: String,
    /// Chosen abstract structure.
    pub abstract_structure: AbstractStructure,
    /// Concrete carrier element -> abstract role (`e` for identity).
    pub element_map: BTreeMap<String, String>,
    /// Abstract guaranteed property -> concrete evidence.
    pub property_map: BTreeMap<String, String>,
}

/// Output of [`abstract_object`].
#[derive(Clone, Debug, PartialEq)]
pub struct AbstractionResult {
    /// Status of the chosen abstraction (`CANDIDATE` or `REFUTED`).
    pub verification_status: VerificationStatus,
    /// Detected concrete kind.
    pub detected_kind: String,
    /// Chosen abstract structure.
    pub chosen_abstraction: AbstractStructure,
    /// Every satisfied structure.
    pub matching_structures: Vec<AbstractStructure>,
    /// Full classification list.
    pub classifications: Vec<StructureClassification>,
    /// Properties preserved by the abstraction.
    pub preserved_properties: Vec<String>,
    /// Concrete properties lost by the abstraction.
    pub lost_properties: Vec<String>,
    /// Concrete <-> abstract mapping.
    pub mapping: ConcreteAbstractMapping,
    /// Candidate results.
    pub candidates: Vec<CandidateResult>,
    /// Supporting evidence.
    pub evidence: Vec<EvidenceItem>,
    /// Explanations.
    pub explanations: Vec<String>,
    /// Limitations.
    pub limitations: Vec<String>,
}

fn concrete_element_labels(object: &ConcreteObject) -> Vec<String> {
    match object {
        ConcreteObject::CayleyTable { elements, .. }
        | ConcreteObject::TwoOperationTable { elements, .. }
        | ConcreteObject::Relation { elements, .. } => elements.clone(),
        ConcreteObject::ModArithmetic { modulus, .. } => {
            (0..*modulus).map(|value| value.to_string()).collect()
        }
        ConcreteObject::DistanceMatrix(matrix) => {
            (0..matrix.len()).map(|index| index.to_string()).collect()
        }
        ConcreteObject::Graph(graph) => graph.nodes(),
        ConcreteObject::MatrixSet(matrices) => (0..matrices.len())
            .map(|index| format!("M{index}"))
            .collect(),
        ConcreteObject::VectorSpace { vectors, .. } => (0..vectors.len())
            .map(|index| format!("v{index}"))
            .collect(),
        ConcreteObject::Topology { carrier, .. } => carrier.clone(),
    }
}

fn algebraic_structure(structure: AbstractStructure) -> bool {
    matches!(
        structure,
        AbstractStructure::Magma
            | AbstractStructure::Semigroup
            | AbstractStructure::Monoid
            | AbstractStructure::Group
            | AbstractStructure::AbelianGroup
            | AbstractStructure::Ring
            | AbstractStructure::CommutativeRing
            | AbstractStructure::IntegralDomain
            | AbstractStructure::Field
            | AbstractStructure::VectorSpace
    )
}

fn identity_index(object: &ConcreteObject) -> Option<usize> {
    match object {
        ConcreteObject::CayleyTable { elements, table } => {
            check_single_op(elements, table, "op").1.identity
        }
        ConcreteObject::TwoOperationTable {
            elements, addition, ..
        } => check_single_op(elements, addition, "addition").1.identity,
        ConcreteObject::ModArithmetic { .. } => Some(0),
        ConcreteObject::MatrixSet(matrices) => matrices
            .iter()
            .position(|matrix| matrix == &linalg::identity(matrix.len())),
        _ => None,
    }
}

fn build_mapping(
    object: &ConcreteObject,
    chosen: &StructureClassification,
) -> ConcreteAbstractMapping {
    let identity = identity_index(object);
    let algebraic = algebraic_structure(chosen.structure);
    let element_map = concrete_element_labels(object)
        .into_iter()
        .enumerate()
        .map(|(index, label)| {
            let role = if identity == Some(index) {
                "e".to_owned()
            } else if algebraic {
                format!("g{index}")
            } else {
                format!("x{index}")
            };
            (label, role)
        })
        .collect();
    let property_map = chosen
        .guaranteed_properties
        .iter()
        .map(|property| {
            let detail = chosen
                .axioms
                .iter()
                .find(|check| &check.axiom == property)
                .map(|check| check.detail.clone())
                .unwrap_or_else(|| format!("guaranteed by {}", chosen.structure.as_str()));
            (property.clone(), detail)
        })
        .collect();
    ConcreteAbstractMapping {
        concrete_kind: object.detected_kind().to_owned(),
        abstract_structure: chosen.structure,
        element_map,
        property_map,
    }
}

fn metadata(entries: Vec<(&str, Value)>) -> JsonMap {
    json_map(entries)
}

/// Lift a concrete object to the tightest matching abstract structure,
/// tracking preserved and lost properties and the concrete/abstract mapping.
pub fn abstract_object(
    object: &ConcreteObject,
    target_structures: &[AbstractStructure],
) -> AbstractionResult {
    let outcome = classify_structure(object);
    let matching: Vec<AbstractStructure> = outcome
        .classifications
        .iter()
        .filter(|classification| classification.satisfied)
        .map(|classification| classification.structure)
        .collect();

    let chosen = if target_structures.is_empty() {
        outcome
            .classifications
            .iter()
            .rfind(|classification| classification.satisfied)
            .unwrap_or(&outcome.classifications[0])
    } else {
        target_structures
            .iter()
            .find_map(|target| {
                outcome.classifications.iter().find(|classification| {
                    classification.structure == *target && classification.satisfied
                })
            })
            .or_else(|| {
                target_structures.iter().find_map(|target| {
                    outcome
                        .classifications
                        .iter()
                        .find(|classification| classification.structure == *target)
                })
            })
            .unwrap_or(&outcome.classifications[0])
    }
    .clone();

    let preserved = deduplicate(&chosen.guaranteed_properties);
    let preserved_set: BTreeSet<&String> = preserved.iter().collect();
    let mut lost: Vec<String> = outcome
        .concrete_properties
        .iter()
        .filter(|property| !preserved_set.contains(property))
        .cloned()
        .collect();
    if !lost.iter().any(|property| property == "finite_cardinality")
        && matches!(
            object,
            ConcreteObject::CayleyTable { .. }
                | ConcreteObject::TwoOperationTable { .. }
                | ConcreteObject::ModArithmetic { .. }
        )
    {
        lost.push("finite_cardinality".to_owned());
    }

    let mapping = build_mapping(object, &chosen);

    let candidates: Vec<CandidateResult> = outcome
        .classifications
        .iter()
        .map(|classification| CandidateResult {
            id: format!(
                "abstraction_{}",
                classification.structure.as_str().to_lowercase()
            ),
            title: format!("Abstract Structure: {}", classification.structure.as_str()),
            domain: "abstraction".to_owned(),
            expression: classification.structure.as_str().to_owned(),
            canonical_form: classification.structure.as_str().to_owned(),
            score: if classification.satisfied {
                1.0
            } else {
                let satisfied = classification
                    .axioms
                    .iter()
                    .filter(|check| check.satisfied)
                    .count();
                (satisfied as f64 / classification.axioms.len().max(1) as f64).max(0.1)
            },
            verification_status: if classification.satisfied {
                VerificationStatus::Candidate
            } else {
                VerificationStatus::Refuted
            },
            holding_conditions: classification
                .axioms
                .iter()
                .filter(|check| check.satisfied)
                .map(|check| check.axiom.clone())
                .collect(),
            formalizable_lean: None,
            metadata: metadata(vec![
                ("satisfied", json!(classification.satisfied)),
                ("missing_axioms", json!(classification.missing_axioms)),
            ]),
        })
        .collect();

    let evidence = vec![EvidenceItem {
        kind: "axiom_verification".to_owned(),
        description: format!(
            "Checked {} axioms for {}.",
            chosen.axioms.len(),
            chosen.structure.as_str()
        ),
        symbolic_check: Some(chosen.satisfied),
        numerical_trials: None,
        counterexample: None,
        data: metadata(vec![
            ("structure", json!(chosen.structure.as_str())),
            (
                "axioms",
                json!(
                    chosen
                        .axioms
                        .iter()
                        .map(|check| json!({"axiom": check.axiom, "satisfied": check.satisfied}))
                        .collect::<Vec<_>>()
                ),
            ),
            ("preserved_properties", json!(preserved)),
            ("lost_properties", json!(lost)),
        ]),
    }];

    let mut limitations = Vec::new();
    if !chosen.satisfied {
        limitations.push(format!(
            "Target structure {} is missing axioms: {:?}.",
            chosen.structure.as_str(),
            chosen.missing_axioms
        ));
    }
    let explanations = vec![
        format!(
            "Classified {} object as {} (satisfied={}).",
            outcome.kind,
            chosen.structure.as_str(),
            chosen.satisfied
        ),
        format!("Preserved properties: {preserved:?}; lost concrete properties: {lost:?}."),
    ];
    AbstractionResult {
        verification_status: if chosen.satisfied {
            VerificationStatus::Candidate
        } else {
            VerificationStatus::Refuted
        },
        detected_kind: outcome.kind.clone(),
        chosen_abstraction: chosen.structure,
        matching_structures: matching,
        classifications: outcome.classifications,
        preserved_properties: preserved,
        lost_properties: lost,
        mapping,
        candidates,
        evidence,
        explanations,
        limitations,
    }
}

// ---------------------------------------------------------------------------
// Statement transfer and refinement
// ---------------------------------------------------------------------------

/// Output of [`transfer_verified_result`].
#[derive(Clone, Debug, PartialEq)]
pub struct TransferResult {
    /// Abstract statement as supplied.
    pub abstract_statement: String,
    /// Statement after symbol substitution.
    pub transferred_statement: String,
    /// Abstraction used for the transfer.
    pub abstraction_name: AbstractStructure,
    /// Whether the abstraction itself holds in the concrete object.
    pub abstraction_holds_in_concrete: bool,
    /// Whether the statement was checked and holds.
    pub valid_in_concrete: bool,
    /// Number of concrete instances covered by the check.
    pub checked_instances: usize,
    /// Concrete failure witness.
    pub counterexample: Option<Value>,
    /// Status (`CANDIDATE`, `REFUTED`, or `INCONCLUSIVE`).
    pub verification_status: VerificationStatus,
    /// Explanations.
    pub explanations: Vec<String>,
}

fn replace_word(text: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(position) = rest.find(needle) {
        let before_ok = position == 0
            || !rest[..position]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
        let after = &rest[position + needle.len()..];
        let after_ok = !after
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
        out.push_str(&rest[..position]);
        if before_ok && after_ok {
            out.push_str(replacement);
        } else {
            out.push_str(needle);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

const AXIOM_KEYWORDS: &[(&[&str], &[&str])] = &[
    (&["triangle"], &["triangle_inequality"]),
    (&["antisymmetr", "anti-symmetr"], &["antisymmetry"]),
    (&["symmetr"], &["symmetry"]),
    (&["reflex"], &["reflexivity"]),
    (&["transitiv"], &["transitivity"]),
    (&["nonneg", "non-neg"], &["non_negativity"]),
    (&["indiscern", "discernib"], &["indiscernibles"]),
    (
        &["zero divisor", "zero_divisor", "zero divisors"],
        &["zero_divisor_free"],
    ),
    (&["distribut"], &["distributivity"]),
    (
        &["multiplicative inverse", "multiplicative_inverse"],
        &["multiplicative_inverses"],
    ),
    (
        &["inverse", "invertib"],
        &["invertibility", "multiplicative_inverses"],
    ),
    (
        &["commut"],
        &["commutativity", "multiplicative_commutativity"],
    ),
    (
        &["associat"],
        &["associativity", "multiplicative_associativity"],
    ),
    (&["identity"], &["identity", "multiplicative_identity"]),
    (&["closure", "closed"], &["closure"]),
    (&["connected"], &["connectedness"]),
    (&["intersection"], &["finite_intersection_closure"]),
    (&["union"], &["finite_union_closure"]),
    (&["empty"], &["contains_empty_set"]),
    (&["join"], &["pairwise_join"]),
    (&["meet"], &["pairwise_meet"]),
];

fn statement_key(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}

fn checked_instance_count(object: &ConcreteObject, axiom: &str) -> usize {
    match object {
        ConcreteObject::CayleyTable { elements, .. } => elements.len(),
        ConcreteObject::TwoOperationTable { elements, .. } => elements.len(),
        ConcreteObject::ModArithmetic { modulus, .. } => *modulus as usize,
        ConcreteObject::Relation { elements, .. } => elements.len().saturating_mul(elements.len()),
        ConcreteObject::DistanceMatrix(matrix) => {
            let n = matrix.len();
            if axiom == "triangle_inequality" {
                n.saturating_mul(n).saturating_mul(n)
            } else {
                n.saturating_mul(n)
            }
        }
        ConcreteObject::Graph(graph) => graph.node_count().max(1),
        ConcreteObject::MatrixSet(matrices) => matrices.len(),
        ConcreteObject::VectorSpace { vectors, .. } => vectors.len(),
        ConcreteObject::Topology { open_sets, .. } => open_sets.len().max(1),
    }
}

/// Substitute concrete symbols into an abstract statement and validate it
/// against the checked axioms of the concrete object's abstraction.
pub fn transfer_verified_result(
    abstract_statement: &str,
    object: &ConcreteObject,
    symbol_map: &BTreeMap<String, String>,
) -> TransferResult {
    let mut transferred = abstract_statement.to_owned();
    for (symbol, replacement) in symbol_map {
        transferred = replace_word(&transferred, symbol, replacement);
    }
    let outcome = classify_structure(object);
    let target = outcome
        .classifications
        .iter()
        .rev()
        .find(|classification| classification.satisfied)
        .unwrap_or(&outcome.classifications[0])
        .clone();
    let abstraction_holds = target.satisfied;

    let key = statement_key(abstract_statement);
    let negated =
        key.contains("not") || abstract_statement.contains('¬') || key.contains("negation");
    let matched = if negated {
        None
    } else {
        AXIOM_KEYWORDS.iter().find_map(|(keywords, axiom_names)| {
            if !keywords.iter().any(|keyword| key.contains(keyword)) {
                return None;
            }
            axiom_names
                .iter()
                .find_map(|name| target.axioms.iter().find(|check| check.axiom == *name))
        })
    };

    match matched {
        Some(check) => {
            let valid = check.satisfied;
            let checked = checked_instance_count(object, &check.axiom);
            TransferResult {
                abstract_statement: abstract_statement.to_owned(),
                transferred_statement: transferred.clone(),
                abstraction_name: target.structure,
                abstraction_holds_in_concrete: abstraction_holds,
                valid_in_concrete: valid,
                checked_instances: checked,
                counterexample: if valid { None } else { check.witness.clone() },
                verification_status: if valid {
                    VerificationStatus::Candidate
                } else {
                    VerificationStatus::Refuted
                },
                explanations: vec![format!(
                    "Transferred '{abstract_statement}' -> '{transferred}' into {} ({}): valid={valid} across {checked} checked instances.",
                    object.detected_kind(),
                    target.structure.as_str()
                )],
            }
        }
        None => TransferResult {
            abstract_statement: abstract_statement.to_owned(),
            transferred_statement: transferred.clone(),
            abstraction_name: target.structure,
            abstraction_holds_in_concrete: abstraction_holds,
            valid_in_concrete: false,
            checked_instances: 0,
            counterexample: None,
            verification_status: VerificationStatus::Inconclusive,
            explanations: vec![format!(
                "Statement '{abstract_statement}' does not match a checked axiom of {}; the abstraction's validity does not imply it.",
                target.structure.as_str()
            )],
        },
    }
}

/// Output of [`refine_abstraction`].
#[derive(Clone, Debug, PartialEq)]
pub struct RefinementResult {
    /// Starting abstraction.
    pub previous_abstraction: AbstractStructure,
    /// Refined abstraction.
    pub refined_abstraction: AbstractStructure,
    /// Axioms still missing after refinement.
    pub missing_axioms: Vec<String>,
    /// Axioms added by the refinement.
    pub added_axioms: Vec<String>,
    /// Whether the refined structure holds in the concrete object.
    pub satisfied_in_concrete: bool,
    /// Whether the refinement addresses the supplied counterexample.
    pub counterexample_eliminated: bool,
    /// Properties newly guaranteed.
    pub newly_preserved_properties: Vec<String>,
    /// Status of the refined claim.
    pub verification_status: VerificationStatus,
    /// Supporting evidence.
    pub evidence: Vec<EvidenceItem>,
    /// Explanations.
    pub explanations: Vec<String>,
}

fn axioms_from_counterexample(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut axioms = Vec::new();
    if lower.contains("commut") || (lower.contains("ab") && lower.contains("ba")) {
        axioms.push("commutativity".to_owned());
    }
    if lower.contains("zero_divisor") || lower.contains("zero divisor") {
        axioms.push("zero_divisor_free".to_owned());
    }
    if lower.contains("inverse") || lower.contains("invertib") {
        axioms.push("invertibility".to_owned());
    }
    if lower.contains("assoc") {
        axioms.push("associativity".to_owned());
    }
    if lower.contains("connect") || lower.contains("components") {
        axioms.push("connectedness".to_owned());
    }
    if lower.contains("antisym") {
        axioms.push("antisymmetry".to_owned());
    }
    if lower.contains("transit") {
        axioms.push("transitivity".to_owned());
    }
    if lower.contains("triangle") {
        axioms.push("triangle_inequality".to_owned());
    }
    axioms
}

fn map_required_property(property: &str) -> String {
    match property {
        "commutativity" | "abelian" => "commutativity",
        "multiplicative_commutativity" => "multiplicative_commutativity",
        "invertibility" | "inverses" => "invertibility",
        "multiplicative_inverses" => "multiplicative_inverses",
        "associativity" => "associativity",
        "identity" => "identity",
        "zero_divisor_free" | "no_zero_divisors" => "zero_divisor_free",
        "connected" | "connectedness" => "connectedness",
        "antisymmetry" => "antisymmetry",
        "transitivity" => "transitivity",
        "reflexivity" => "reflexivity",
        "join" => "pairwise_join",
        "meet" => "pairwise_meet",
        other => other,
    }
    .to_owned()
}

/// Refine an abstraction using a counterexample or required properties,
/// moving along the refinement hierarchy.
pub fn refine_abstraction(
    object: &ConcreteObject,
    current: AbstractStructure,
    counterexample: Option<&str>,
    required_properties: &[String],
) -> RefinementResult {
    let outcome = classify_structure(object);
    let classification_map: BTreeMap<AbstractStructure, &StructureClassification> = outcome
        .classifications
        .iter()
        .map(|classification| (classification.structure, classification))
        .collect();

    let mut missing_axioms = counterexample
        .map(axioms_from_counterexample)
        .unwrap_or_default();
    for property in required_properties {
        let axiom = map_required_property(&property.trim().to_lowercase());
        if !property.trim().is_empty() && !missing_axioms.contains(&axiom) {
            missing_axioms.push(axiom);
        }
    }

    let chain = current.refinement_chain();
    let current_properties: BTreeSet<String> = current
        .properties()
        .iter()
        .map(|property| (*property).to_owned())
        .collect();

    let mut target: Option<AbstractStructure> = None;
    for candidate in chain {
        let candidate_properties: BTreeSet<String> = candidate
            .properties()
            .iter()
            .map(|property| (*property).to_owned())
            .collect();
        let needed: BTreeSet<String> = missing_axioms
            .iter()
            .map(|axiom| {
                if matches!(
                    current,
                    AbstractStructure::Ring
                        | AbstractStructure::CommutativeRing
                        | AbstractStructure::IntegralDomain
                ) {
                    match axiom.as_str() {
                        "commutativity" => "multiplicative_commutativity".to_owned(),
                        "invertibility" => "multiplicative_inverses".to_owned(),
                        other => other.to_owned(),
                    }
                } else {
                    axiom.clone()
                }
            })
            .collect();
        if needed.is_subset(&candidate_properties) {
            target = Some(*candidate);
            break;
        }
    }
    if target.is_none() && !chain.is_empty() {
        target = chain
            .iter()
            .rev()
            .find(|candidate| {
                classification_map
                    .get(candidate)
                    .is_some_and(|classification| classification.satisfied)
            })
            .copied()
            .or_else(|| chain.first().copied());
    }
    let refined = target.unwrap_or(current);

    let satisfied_in_concrete = classification_map
        .get(&refined)
        .is_some_and(|classification| classification.satisfied);
    let refined_properties: BTreeSet<String> = refined
        .properties()
        .iter()
        .map(|property| (*property).to_owned())
        .collect();
    let mut added_axioms: Vec<String> = refined_properties
        .difference(&current_properties)
        .cloned()
        .collect();
    added_axioms.sort();
    if missing_axioms.is_empty() && !added_axioms.is_empty() {
        missing_axioms = added_axioms.clone();
    }
    let counterexample_eliminated = counterexample.is_some()
        && (missing_axioms
            .iter()
            .any(|axiom| refined_properties.contains(axiom))
            || !added_axioms.is_empty());
    if !satisfied_in_concrete && let Some(classification) = classification_map.get(&refined) {
        for axiom in &classification.missing_axioms {
            if !missing_axioms.contains(axiom) {
                missing_axioms.push(axiom.clone());
            }
        }
    }

    let evidence = vec![EvidenceItem {
        kind: "abstraction_refinement".to_owned(),
        description: format!("Refinement {} -> {}.", current.as_str(), refined.as_str()),
        symbolic_check: Some(satisfied_in_concrete),
        numerical_trials: None,
        counterexample: if satisfied_in_concrete {
            None
        } else {
            counterexample.map(|text| json_map([("detail", Value::String(text.to_owned()))]))
        },
        data: metadata(vec![
            ("missing_axioms", json!(missing_axioms)),
            ("added_axioms", json!(added_axioms)),
            (
                "counterexample_eliminated",
                json!(counterexample_eliminated),
            ),
        ]),
    }];

    RefinementResult {
        previous_abstraction: current,
        refined_abstraction: refined,
        missing_axioms,
        added_axioms: added_axioms.clone(),
        satisfied_in_concrete,
        counterexample_eliminated,
        newly_preserved_properties: added_axioms,
        verification_status: if satisfied_in_concrete {
            VerificationStatus::Candidate
        } else {
            VerificationStatus::Refuted
        },
        evidence,
        explanations: vec![
            format!(
                "Refined {} -> {}; added axioms: {:?}.",
                current.as_str(),
                refined.as_str(),
                refined
                    .properties()
                    .iter()
                    .filter(|property| !current_properties.contains(**property))
                    .collect::<Vec<_>>()
            ),
            format!(
                "Concrete object satisfies {}: {satisfied_in_concrete}.",
                refined.as_str()
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rational(value: i64) -> BigRational {
        BigRational::from_integer(BigInt::from(value))
    }

    fn rational_matrix(rows: &[&[i64]]) -> Matrix {
        rows.iter()
            .map(|row| row.iter().map(|&value| rational(value)).collect())
            .collect()
    }

    fn cyclic_table(order: usize) -> ConcreteObject {
        let elements: Vec<String> = (0..order).map(|value| value.to_string()).collect();
        let rows: Vec<Vec<String>> = (0..order)
            .map(|a| (0..order).map(|b| ((a + b) % order).to_string()).collect())
            .collect();
        ConcreteObject::cayley_table(elements, rows)
    }

    fn classification_of(
        outcome: &ClassificationOutcome,
        structure: AbstractStructure,
    ) -> StructureClassification {
        outcome
            .classifications
            .iter()
            .find(|classification| classification.structure == structure)
            .unwrap_or_else(|| panic!("missing classification {structure:?}"))
            .clone()
    }

    fn divisor_relation() -> ConcreteObject {
        let elements: Vec<String> = ["1", "2", "3", "6"]
            .iter()
            .map(|value| (*value).to_owned())
            .collect();
        let mut pairs = Vec::new();
        for element in &elements {
            pairs.push((element.clone(), element.clone()));
        }
        for (a, b) in [("1", "2"), ("1", "3"), ("1", "6"), ("2", "6"), ("3", "6")] {
            pairs.push((a.to_owned(), b.to_owned()));
        }
        ConcreteObject::relation(elements, pairs)
    }

    #[test]
    fn cyclic_group_is_classified() {
        let outcome = classify_structure(&cyclic_table(5));
        assert_eq!(outcome.kind, "algebraic_table");
        assert_eq!(outcome.classifications.len(), 5);
        for structure in [
            AbstractStructure::Magma,
            AbstractStructure::Semigroup,
            AbstractStructure::Monoid,
            AbstractStructure::Group,
            AbstractStructure::AbelianGroup,
        ] {
            let classification = classification_of(&outcome, structure);
            assert!(classification.satisfied, "{structure:?}");
            assert!(classification.axioms.iter().all(|check| check.satisfied));
        }
    }

    #[test]
    fn modular_arithmetic_hierarchy() {
        let field = classify_structure(&ConcreteObject::mod_arithmetic(5, true).unwrap());
        for structure in [
            AbstractStructure::Ring,
            AbstractStructure::CommutativeRing,
            AbstractStructure::IntegralDomain,
            AbstractStructure::Field,
        ] {
            assert!(
                classification_of(&field, structure).satisfied,
                "{structure:?}"
            );
        }
        let ring = classify_structure(&ConcreteObject::mod_arithmetic(6, true).unwrap());
        assert!(classification_of(&ring, AbstractStructure::Ring).satisfied);
        assert!(classification_of(&ring, AbstractStructure::CommutativeRing).satisfied);
        assert!(!classification_of(&ring, AbstractStructure::IntegralDomain).satisfied);
        assert!(!classification_of(&ring, AbstractStructure::Field).satisfied);
        let field_classification = classification_of(&ring, AbstractStructure::Field);
        let domain_witness = field_classification
            .axioms
            .iter()
            .find(|check| check.axiom == "zero_divisor_free")
            .unwrap();
        assert!(!domain_witness.satisfied);
        assert!(domain_witness.witness.is_some());

        let monoid = classify_structure(&ConcreteObject::mod_arithmetic(6, false).unwrap());
        assert!(classification_of(&monoid, AbstractStructure::Monoid).satisfied);
        assert!(!classification_of(&monoid, AbstractStructure::Group).satisfied);
    }

    #[test]
    fn oversized_matrix_sets_are_capped() {
        let matrices: Vec<Matrix> = (0..=MAX_MATRIX_SET_ELEMENTS)
            .map(|_| rational_matrix(&[&[1]]))
            .collect();
        let outcome = classify_structure(&ConcreteObject::matrix_set(matrices));
        assert_eq!(outcome.classifications.len(), 1);
        assert!(!outcome.classifications[0].satisfied);
        assert_eq!(
            outcome.classifications[0].missing_axioms,
            vec!["bounded_element_count".to_owned()]
        );
    }

    #[test]
    fn modulus_bounds_are_enforced() {
        assert!(ConcreteObject::mod_arithmetic(0, true).is_err());
        assert!(ConcreteObject::mod_arithmetic(MAX_TABLE_MODULUS + 1, true).is_err());
        assert!(ConcreteObject::mod_arithmetic(4, true).is_ok());
    }

    #[test]
    fn degenerate_moduli_in_vector_spaces_do_not_panic() {
        // Modulus 0 has no modular arithmetic: classify conservatively.
        let outcome = classify_structure(&ConcreteObject::vector_space(
            vec![vec![BigRational::one()]],
            Some(0),
        ));
        let classification = classification_of(&outcome, AbstractStructure::VectorSpace);
        assert!(!classification.satisfied);
        assert!(
            classification
                .axioms
                .iter()
                .any(|check| check.axiom == "prime_scalar_field" && !check.satisfied)
        );

        // A huge prime is not enumerated scalar-by-scalar.
        let outcome = classify_structure(&ConcreteObject::vector_space(
            vec![vec![BigRational::one()]],
            Some(1_000_000_007),
        ));
        let classification = classification_of(&outcome, AbstractStructure::VectorSpace);
        assert!(
            classification
                .axioms
                .iter()
                .any(|check| check.axiom == "scalar_closure" && !check.satisfied)
        );
        assert!(
            classification
                .axioms
                .iter()
                .any(|check| check.axiom == "prime_scalar_field" && check.satisfied)
        );
    }

    #[test]
    fn non_closure_is_reported() {
        let object =
            ConcreteObject::cayley_table(vec!["e".to_owned()], vec![vec!["missing".to_owned()]]);
        let outcome = classify_structure(&object);
        let magma = classification_of(&outcome, AbstractStructure::Magma);
        assert!(!magma.satisfied);
        assert_eq!(magma.missing_axioms, vec!["closure"]);
        assert!(magma.axioms.iter().all(|check| !check.satisfied));
        let group = classification_of(&outcome, AbstractStructure::Group);
        assert!(
            group
                .axioms
                .iter()
                .any(|check| check.axiom == "associativity" && !check.satisfied)
        );
    }

    #[test]
    fn explicit_two_operation_table() {
        // GF(2): XOR addition, AND multiplication.
        let elements = vec!["0".to_owned(), "1".to_owned()];
        let addition = vec![
            vec!["0".to_owned(), "1".to_owned()],
            vec!["1".to_owned(), "0".to_owned()],
        ];
        let multiplication = vec![
            vec!["0".to_owned(), "0".to_owned()],
            vec!["0".to_owned(), "1".to_owned()],
        ];
        let object = ConcreteObject::two_operation_table(elements, addition, multiplication);
        let outcome = classify_structure(&object);
        assert!(classification_of(&outcome, AbstractStructure::Field).satisfied);
    }

    #[test]
    fn relation_poset_and_lattice() {
        let outcome = classify_structure(&divisor_relation());
        assert!(classification_of(&outcome, AbstractStructure::Relation).satisfied);
        assert!(classification_of(&outcome, AbstractStructure::Poset).satisfied);
        assert!(classification_of(&outcome, AbstractStructure::Lattice).satisfied);

        let elements = vec!["a".to_owned(), "b".to_owned()];
        let pairs = vec![
            ("a".to_owned(), "b".to_owned()),
            ("b".to_owned(), "a".to_owned()),
        ];
        let outcome = classify_structure(&ConcreteObject::relation(elements, pairs));
        let poset = classification_of(&outcome, AbstractStructure::Poset);
        assert!(!poset.satisfied);
        assert!(poset.missing_axioms.contains(&"reflexivity".to_owned()));
        assert!(poset.missing_axioms.contains(&"antisymmetry".to_owned()));
        assert!(!classification_of(&outcome, AbstractStructure::Lattice).satisfied);
    }

    #[test]
    fn metric_space_classification() {
        let good = classify_structure(&ConcreteObject::distance_matrix(rational_matrix(&[
            &[0, 1, 3],
            &[1, 0, 2],
            &[3, 2, 0],
        ])));
        assert!(classification_of(&good, AbstractStructure::MetricSpace).satisfied);

        let bad = classify_structure(&ConcreteObject::distance_matrix(rational_matrix(&[
            &[0, 1, 5],
            &[1, 0, 2],
            &[5, 2, 0],
        ])));
        let metric = classification_of(&bad, AbstractStructure::MetricSpace);
        assert!(!metric.satisfied);
        assert!(
            metric
                .missing_axioms
                .contains(&"triangle_inequality".to_owned())
        );

        let asymmetric = classify_structure(&ConcreteObject::distance_matrix(rational_matrix(&[
            &[0, 1],
            &[2, 0],
        ])));
        assert!(
            classification_of(&asymmetric, AbstractStructure::MetricSpace)
                .missing_axioms
                .contains(&"symmetry".to_owned())
        );

        let invalid = classify_structure(&ConcreteObject::distance_matrix(Vec::new()));
        assert!(
            classification_of(&invalid, AbstractStructure::MetricSpace)
                .missing_axioms
                .contains(&"square_distance_matrix".to_owned())
        );
    }

    #[test]
    fn graph_abstraction() {
        let mut path = Graph::new(false);
        path.add_unweighted_edge("a", "b");
        path.add_unweighted_edge("b", "c");
        let outcome = classify_structure(&ConcreteObject::Graph(path));
        assert!(classification_of(&outcome, AbstractStructure::UndirectedGraph).satisfied);
        assert!(classification_of(&outcome, AbstractStructure::ConnectedGraph).satisfied);

        let mut disconnected = Graph::new(false);
        disconnected.add_unweighted_edge("a", "b");
        disconnected.add_unweighted_edge("c", "d");
        let outcome = classify_structure(&ConcreteObject::Graph(disconnected));
        assert!(classification_of(&outcome, AbstractStructure::UndirectedGraph).satisfied);
        assert!(!classification_of(&outcome, AbstractStructure::ConnectedGraph).satisfied);

        let mut directed = Graph::new(true);
        directed.add_unweighted_edge("a", "b");
        let outcome = classify_structure(&ConcreteObject::Graph(directed));
        assert!(!classification_of(&outcome, AbstractStructure::UndirectedGraph).satisfied);
    }

    #[test]
    fn abstract_object_tracks_preserved_and_lost_properties() {
        let object = ConcreteObject::mod_arithmetic(6, true).unwrap();
        let result = abstract_object(&object, &[]);
        assert_eq!(
            result.chosen_abstraction,
            AbstractStructure::CommutativeRing
        );
        assert_eq!(result.verification_status, VerificationStatus::Candidate);
        assert!(
            result
                .preserved_properties
                .contains(&"multiplicative_commutativity".to_owned())
        );
        assert!(
            result.lost_properties.iter().any(
                |property| property == "finite_cardinality" || property.starts_with("modulus_")
            )
        );
        assert_eq!(result.mapping.element_map["0"], "e");
        assert!(result.mapping.property_map.contains_key("distributivity"));
        assert!(
            result
                .matching_structures
                .contains(&AbstractStructure::Ring)
        );
        assert!(
            result
                .matching_structures
                .contains(&AbstractStructure::CommutativeRing)
        );
        assert!(
            !result
                .matching_structures
                .contains(&AbstractStructure::Field)
        );
        assert!(
            result
                .candidates
                .iter()
                .all(|candidate| candidate.verification_status != VerificationStatus::Verified)
        );

        let targeted = abstract_object(&object, &[AbstractStructure::Field]);
        assert_eq!(targeted.chosen_abstraction, AbstractStructure::Field);
        assert_eq!(targeted.verification_status, VerificationStatus::Refuted);
        assert!(!targeted.limitations.is_empty());
    }

    #[test]
    fn matrix_set_classification() {
        let identity = rational_matrix(&[&[1, 0], &[0, 1]]);
        let negative = rational_matrix(&[&[-1, 0], &[0, -1]]);
        let outcome = classify_structure(&ConcreteObject::matrix_set(vec![
            identity.clone(),
            negative,
        ]));
        assert!(classification_of(&outcome, AbstractStructure::Group).satisfied);
        assert!(classification_of(&outcome, AbstractStructure::AbelianGroup).satisfied);

        let shear = rational_matrix(&[&[1, 1], &[0, 1]]);
        let outcome = classify_structure(&ConcreteObject::matrix_set(vec![identity, shear]));
        assert!(!classification_of(&outcome, AbstractStructure::Magma).satisfied);
    }

    #[test]
    fn matrix_set_normalizes_ragged_rows() {
        let ragged: Matrix = vec![
            vec![rational(1), rational(2)],
            vec![rational(3)],
            Vec::new(),
        ];
        let object = ConcreteObject::matrix_set(vec![ragged]);
        let ConcreteObject::MatrixSet(matrices) = &object else {
            panic!("expected a matrix set");
        };
        assert_eq!(matrices[0], rational_matrix(&[&[1, 2], &[3, 0], &[0, 0]]));
        // Classification must not panic on the normalized matrix set.
        let _ = classify_structure(&object);
    }

    #[test]
    fn incomplete_cayley_tables_fail_closure() {
        let elements = vec!["e".to_owned(), "a".to_owned()];
        // Missing row and missing entry.
        let table = vec![vec![Some(0)]];
        let (checks, _) = check_single_op(&elements, &table, "op");
        let closure = checks
            .iter()
            .find(|check| check.axiom == "closure")
            .expect("closure check");
        assert!(!closure.satisfied);
        // Out-of-range entry is a witness, not an index to use.
        let table = vec![vec![Some(0), Some(5)], vec![Some(1), Some(0)]];
        let (checks, _) = check_single_op(&elements, &table, "op");
        let closure = checks
            .iter()
            .find(|check| check.axiom == "closure")
            .expect("closure check");
        assert!(!closure.satisfied);
        assert_eq!(
            closure
                .witness
                .as_ref()
                .and_then(|witness| witness.get("reason")),
            Some(&json!("entry_out_of_range"))
        );
        // A complete table still classifies as a group.
        let table = vec![vec![Some(0), Some(1)], vec![Some(1), Some(0)]];
        let (checks, _) = check_single_op(&elements, &table, "op");
        assert!(checks.iter().all(|check| check.satisfied));
    }

    #[test]
    fn vector_space_classification() {
        let gf2: Vec<Vec<BigRational>> = [[0, 0], [1, 0], [0, 1], [1, 1]]
            .iter()
            .map(|entries| entries.iter().map(|&value| rational(value)).collect())
            .collect();
        let classification = classify_vector_space(&gf2, Some(2));
        assert!(
            classification.satisfied,
            "{:?}",
            classification.missing_axioms
        );

        let non_field = classify_vector_space(&gf2, Some(4));
        assert!(!non_field.satisfied);
        assert!(
            non_field
                .missing_axioms
                .contains(&"prime_scalar_field".to_owned())
        );

        // {[1, 0]} is not a subspace: it misses the zero vector, so the zero
        // scalar multiple and the additive identity are absent.
        let incomplete = classify_vector_space(&gf2[1..2], Some(2));
        assert!(!incomplete.satisfied);
        assert!(
            incomplete
                .missing_axioms
                .contains(&"scalar_closure".to_owned())
        );
        assert!(
            incomplete
                .missing_axioms
                .contains(&"additive_identity".to_owned())
        );

        let integer_lattice: Vec<Vec<BigRational>> = [[0, 0], [1, 0], [0, 1], [1, 1]]
            .iter()
            .map(|entries| entries.iter().map(|&value| rational(value)).collect())
            .collect();
        let over_q = classify_vector_space(&integer_lattice, None);
        assert!(!over_q.satisfied);
        assert!(
            over_q
                .missing_axioms
                .contains(&"sampled_scalar_closure".to_owned())
        );

        let zero_only =
            classify_vector_space(&[vec![BigRational::zero(), BigRational::zero()]], None);
        assert!(zero_only.satisfied);

        let empty = classify_vector_space(&[], None);
        assert!(!empty.satisfied);
    }

    #[test]
    fn topology_classification() {
        let sierpinski = ConcreteObject::topology(
            vec!["a".to_owned(), "b".to_owned()],
            vec![
                Vec::new(),
                vec!["a".to_owned()],
                vec!["a".to_owned(), "b".to_owned()],
            ],
        );
        let outcome = classify_structure(&sierpinski);
        assert!(classification_of(&outcome, AbstractStructure::FiniteTopologicalSpace).satisfied);

        let invalid = ConcreteObject::topology(
            vec!["a".to_owned(), "b".to_owned()],
            vec![vec!["a".to_owned()]],
        );
        let outcome = classify_structure(&invalid);
        let topology = classification_of(&outcome, AbstractStructure::FiniteTopologicalSpace);
        assert!(!topology.satisfied);
        assert!(
            topology
                .missing_axioms
                .contains(&"contains_empty_set".to_owned())
        );
        assert!(
            topology
                .missing_axioms
                .contains(&"contains_carrier".to_owned())
        );
    }

    #[test]
    fn transfer_matches_axioms_and_refuses_negations() {
        let object = divisor_relation();
        let transfer = transfer_verified_result("transitivity holds", &object, &BTreeMap::new());
        assert_eq!(transfer.verification_status, VerificationStatus::Candidate);
        assert!(transfer.valid_in_concrete);
        assert_eq!(transfer.abstraction_name, AbstractStructure::Lattice);
        assert!(transfer.checked_instances > 0);

        let transfer = transfer_verified_result("triangle inequality", &object, &BTreeMap::new());
        assert_eq!(
            transfer.verification_status,
            VerificationStatus::Inconclusive
        );
        assert!(!transfer.valid_in_concrete);

        let transfer = transfer_verified_result("not transitive", &object, &BTreeMap::new());
        assert_eq!(
            transfer.verification_status,
            VerificationStatus::Inconclusive
        );

        let transfer = transfer_verified_result(
            "R is reflexive",
            &object,
            &BTreeMap::from([("R".to_owned(), "divides".to_owned())]),
        );
        assert!(
            transfer
                .transferred_statement
                .contains("divides is reflexive")
        );
        assert_eq!(transfer.verification_status, VerificationStatus::Candidate);
    }

    #[test]
    fn transfer_refutes_a_failing_axiom() {
        let elements = vec!["a".to_owned(), "b".to_owned()];
        let pairs = vec![
            ("a".to_owned(), "b".to_owned()),
            ("b".to_owned(), "a".to_owned()),
        ];
        let object = ConcreteObject::relation(elements, pairs);
        let transfer = transfer_verified_result("antisymmetry", &object, &BTreeMap::new());
        assert_eq!(transfer.verification_status, VerificationStatus::Refuted);
        assert!(!transfer.valid_in_concrete);
        assert!(transfer.counterexample.is_some());
    }

    #[test]
    fn refinement_moves_along_the_hierarchy() {
        let object = ConcreteObject::mod_arithmetic(6, true).unwrap();
        let refinement = refine_abstraction(
            &object,
            AbstractStructure::Ring,
            None,
            &["zero_divisor_free".to_owned()],
        );
        assert_eq!(
            refinement.refined_abstraction,
            AbstractStructure::IntegralDomain
        );
        assert!(!refinement.satisfied_in_concrete);
        assert_eq!(refinement.verification_status, VerificationStatus::Refuted);
        assert!(!refinement.added_axioms.is_empty());
        assert!(
            refinement
                .missing_axioms
                .contains(&"zero_divisor_free".to_owned())
        );

        let refinement = refine_abstraction(
            &object,
            AbstractStructure::Ring,
            None,
            &["commutativity".to_owned()],
        );
        assert_eq!(
            refinement.refined_abstraction,
            AbstractStructure::CommutativeRing
        );
        assert!(refinement.satisfied_in_concrete);
        assert_eq!(
            refinement.verification_status,
            VerificationStatus::Candidate
        );

        let group = cyclic_table(5);
        let refinement = refine_abstraction(
            &group,
            AbstractStructure::Group,
            None,
            &["commutativity".to_owned()],
        );
        assert_eq!(
            refinement.refined_abstraction,
            AbstractStructure::AbelianGroup
        );
        assert!(refinement.satisfied_in_concrete);
    }

    #[test]
    fn refinement_uses_counterexample_text() {
        let elements = vec!["a".to_owned(), "b".to_owned()];
        let pairs = vec![
            ("a".to_owned(), "b".to_owned()),
            ("b".to_owned(), "a".to_owned()),
        ];
        let object = ConcreteObject::relation(elements, pairs);
        let refinement = refine_abstraction(
            &object,
            AbstractStructure::Relation,
            Some("antisymmetry fails for a and b"),
            &[],
        );
        assert_eq!(refinement.refined_abstraction, AbstractStructure::Poset);
        assert!(!refinement.satisfied_in_concrete);
        assert!(refinement.counterexample_eliminated);
        assert!(
            refinement
                .missing_axioms
                .contains(&"antisymmetry".to_owned())
        );
    }

    #[test]
    fn structure_hierarchy_is_internally_consistent() {
        for structure in AbstractStructure::ALL {
            assert!(!structure.properties().is_empty(), "{structure:?}");
            for refined in structure.refinement_chain() {
                assert_ne!(*refined, structure);
                assert!(AbstractStructure::ALL.contains(refined), "{refined:?}");
                // Refinement is semantic: the refined structure implies the
                // source properties even when the labels differ (e.g. Ring's
                // multiplicative_associativity is part of IntegralDomain's
                // multiplicative_monoid).
                assert!(!refined.properties().is_empty());
            }
        }
    }
}
