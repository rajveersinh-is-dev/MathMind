//! Deterministic structural problem classifier for adaptive orchestration.
//!
//! This is the Rust port of `backend/mathmind/orchestrator/classifier.py`. It
//! maps an open-ended problem dictionary onto one of the seven canonical
//! [`ProblemClass`] families and exposes the domain-compatibility table the
//! learning layer and path ranker score against.
//!
//! Classification is purely structural: it inspects keys, domain hints, goal
//! wording and lightweight syntax markers. It never evaluates the mathematics
//! and never claims a result, so it cannot promote an unverified problem to a
//! verified one.

use mathmind_core::ProblemClass;
use mathmind_core::schemas::JsonMap;
use serde_json::Value;

/// Number of canonical problem classes.
pub const PROBLEM_CLASS_COUNT: usize = 7;

/// Every canonical problem class, in declaration order.
pub const PROBLEM_CLASSES: [ProblemClass; PROBLEM_CLASS_COUNT] = [
    ProblemClass::PolynomialAlgebra,
    ProblemClass::RecurrenceSequence,
    ProblemClass::DynamicalInvariant,
    ProblemClass::GraphMatrix,
    ProblemClass::ConjectureVerification,
    ProblemClass::CrossDomain,
    ProblemClass::General,
];

/// Deterministic structural classification of a mathematical problem.
#[derive(Debug, Clone, PartialEq)]
pub struct ProblemClassification {
    /// Canonical problem family.
    pub problem_class: ProblemClass,
    /// Confidence in `[0, 1]`.
    pub confidence: f64,
    /// Human-readable reason for the choice.
    pub rationale: String,
    /// Structural features observed while classifying.
    pub detected_features: JsonMap,
}

impl ProblemClassification {
    /// Wire name of the selected class (`polynomial_algebra`, ...).
    pub fn class_name(&self) -> &'static str {
        self.problem_class.as_str()
    }
}

/// Domain compatibility in `[0, 1]` for every `(problem_class, operator)` pair.
///
/// The values are the frozen table from the Python implementation. The order is
/// the operator registry order.
pub fn domain_compatibility(problem_class: ProblemClass) -> &'static [(&'static str, f64)] {
    match problem_class {
        ProblemClass::PolynomialAlgebra => &[
            ("analyze_structure", 0.92),
            ("search_representations", 0.94),
            ("discover_invariants", 0.72),
            ("transfer_analogy", 0.55),
            ("find_recursive_structure", 0.35),
            ("attack_conjecture", 0.85),
            ("abstract_problem", 0.78),
            ("refine_abstraction", 0.60),
            ("experiment", 0.74),
            ("generate_intermediate_lemmas", 0.90),
            ("rank_reasoning_paths", 0.30),
        ],
        ProblemClass::RecurrenceSequence => &[
            ("analyze_structure", 0.88),
            ("search_representations", 0.90),
            ("discover_invariants", 0.80),
            ("transfer_analogy", 0.62),
            ("find_recursive_structure", 0.98),
            ("attack_conjecture", 0.72),
            ("abstract_problem", 0.45),
            ("refine_abstraction", 0.35),
            ("experiment", 0.76),
            ("generate_intermediate_lemmas", 0.84),
            ("rank_reasoning_paths", 0.30),
        ],
        ProblemClass::DynamicalInvariant => &[
            ("analyze_structure", 0.80),
            ("search_representations", 0.72),
            ("discover_invariants", 0.98),
            ("transfer_analogy", 0.58),
            ("find_recursive_structure", 0.70),
            ("attack_conjecture", 0.86),
            ("abstract_problem", 0.60),
            ("refine_abstraction", 0.52),
            ("experiment", 0.78),
            ("generate_intermediate_lemmas", 0.86),
            ("rank_reasoning_paths", 0.30),
        ],
        ProblemClass::GraphMatrix => &[
            ("analyze_structure", 0.90),
            ("search_representations", 0.88),
            ("discover_invariants", 0.94),
            ("transfer_analogy", 0.82),
            ("find_recursive_structure", 0.76),
            ("attack_conjecture", 0.82),
            ("abstract_problem", 0.80),
            ("refine_abstraction", 0.68),
            ("experiment", 0.65),
            ("generate_intermediate_lemmas", 0.72),
            ("rank_reasoning_paths", 0.30),
        ],
        ProblemClass::ConjectureVerification => &[
            ("analyze_structure", 0.86),
            ("search_representations", 0.78),
            ("discover_invariants", 0.70),
            ("transfer_analogy", 0.55),
            ("find_recursive_structure", 0.52),
            ("attack_conjecture", 0.98),
            ("abstract_problem", 0.68),
            ("refine_abstraction", 0.75),
            ("experiment", 0.84),
            ("generate_intermediate_lemmas", 0.90),
            ("rank_reasoning_paths", 0.30),
        ],
        ProblemClass::CrossDomain => &[
            ("analyze_structure", 0.78),
            ("search_representations", 0.74),
            ("discover_invariants", 0.82),
            ("transfer_analogy", 0.98),
            ("find_recursive_structure", 0.60),
            ("attack_conjecture", 0.76),
            ("abstract_problem", 0.84),
            ("refine_abstraction", 0.72),
            ("experiment", 0.58),
            ("generate_intermediate_lemmas", 0.70),
            ("rank_reasoning_paths", 0.30),
        ],
        ProblemClass::General => &[
            ("analyze_structure", 0.90),
            ("search_representations", 0.80),
            ("discover_invariants", 0.74),
            ("transfer_analogy", 0.62),
            ("find_recursive_structure", 0.65),
            ("attack_conjecture", 0.82),
            ("abstract_problem", 0.70),
            ("refine_abstraction", 0.60),
            ("experiment", 0.78),
            ("generate_intermediate_lemmas", 0.76),
            ("rank_reasoning_paths", 0.30),
        ],
    }
}

/// Compatibility of a single operator with a problem class (neutral `0.5` when
/// the operator is unknown).
pub fn compatibility(problem_class: ProblemClass, operator_name: &str) -> f64 {
    domain_compatibility(problem_class)
        .iter()
        .find(|(name, _)| *name == operator_name)
        .map_or(0.5, |(_, value)| *value)
}

// ---------------------------------------------------------------------------
// Lightweight syntax probes (no regex dependency)
// ---------------------------------------------------------------------------

fn is_identifier_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_identifier_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

/// Match the Python `_REC_PATTERN`: an identifier call whose argument is a
/// variable, optionally shifted by an integer, e.g. `f(n)`, `a(n - 1)`, `T(k+2)`.
pub fn has_indexed_call(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if !is_identifier_start(chars[index]) {
            index += 1;
            continue;
        }
        // Skip the callee identifier.
        let mut cursor = index + 1;
        while cursor < chars.len() && is_identifier_continue(chars[cursor]) {
            cursor += 1;
        }
        while cursor < chars.len() && chars[cursor].is_whitespace() {
            cursor += 1;
        }
        if cursor >= chars.len() || chars[cursor] != '(' {
            index += 1;
            continue;
        }
        cursor += 1;
        while cursor < chars.len() && chars[cursor].is_whitespace() {
            cursor += 1;
        }
        if cursor >= chars.len() || !is_identifier_start(chars[cursor]) {
            index += 1;
            continue;
        }
        while cursor < chars.len() && is_identifier_continue(chars[cursor]) {
            cursor += 1;
        }
        while cursor < chars.len() && chars[cursor].is_whitespace() {
            cursor += 1;
        }
        if cursor < chars.len() && (chars[cursor] == '+' || chars[cursor] == '-') {
            cursor += 1;
            while cursor < chars.len() && chars[cursor].is_whitespace() {
                cursor += 1;
            }
            let digits_start = cursor;
            while cursor < chars.len() && chars[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor == digits_start {
                index += 1;
                continue;
            }
            while cursor < chars.len() && chars[cursor].is_whitespace() {
                cursor += 1;
            }
        }
        if cursor < chars.len() && chars[cursor] == ')' {
            return true;
        }
        index += 1;
    }
    false
}

/// Match the Python `_INEQ_OR_IMP_PATTERN`: an implication or comparison.
pub fn has_relation_or_implication(text: &str) -> bool {
    ["=>", "->", "<=", ">=", "!=", "<", ">"]
        .iter()
        .any(|token| text.contains(token))
}

// ---------------------------------------------------------------------------
// Feature extraction & classification
// ---------------------------------------------------------------------------

fn string_field(problem: &JsonMap, key: &str) -> Option<String> {
    problem
        .get(key)
        .and_then(Value::as_str)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn has_key(problem: &JsonMap, key: &str) -> bool {
    problem.contains_key(key)
}

/// First non-empty string among `expression`, `target_statement`, `conjecture`.
pub fn primary_expression(problem: &JsonMap) -> Option<String> {
    ["expression", "target_statement", "conjecture"]
        .iter()
        .find_map(|key| string_field(problem, key))
}

fn goal_contains(goal_lower: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| goal_lower.contains(needle))
}

/// Structural features extracted from a problem dictionary.
pub fn extract_features(problem: &JsonMap, goal: Option<&str>) -> JsonMap {
    let mut features = JsonMap::new();
    let keys: Vec<String> = problem.keys().cloned().collect();
    features.insert("keys".to_owned(), serde_json::json!(keys));
    features.insert(
        "domain_hint".to_owned(),
        match string_field(problem, "domain") {
            Some(domain) => Value::String(domain.to_lowercase()),
            None => Value::Null,
        },
    );
    features.insert(
        "has_expression".to_owned(),
        Value::Bool(primary_expression(problem).is_some()),
    );
    features.insert(
        "goal".to_owned(),
        goal.map_or(Value::Null, |goal| Value::String(goal.to_owned())),
    );
    features
}

/// Classify a problem dictionary into one of the canonical [`ProblemClass`]
/// families using deterministic structural signatures.
pub fn classify_problem(problem: &JsonMap, goal: Option<&str>) -> ProblemClassification {
    let goal_lower = goal.unwrap_or_default().trim().to_lowercase();
    let domain_hint = string_field(problem, "domain")
        .map(|domain| domain.to_lowercase())
        .unwrap_or_default();
    let expression = primary_expression(problem);
    let mut features = extract_features(problem, goal);

    let classify = |problem_class: ProblemClass,
                    confidence: f64,
                    rationale: &str,
                    extra: &[(&str, Value)]|
     -> ProblemClassification {
        let mut detected = features.clone();
        for (key, value) in extra {
            detected.insert((*key).to_owned(), value.clone());
        }
        ProblemClassification {
            problem_class,
            confidence,
            rationale: rationale.to_owned(),
            detected_features: detected,
        }
    };

    // 1. Cross-domain analogy: a paired source/target payload.
    if has_key(problem, "source") && has_key(problem, "target") {
        return classify(
            ProblemClass::CrossDomain,
            0.98,
            "Problem contains paired 'source' and 'target' structures for cross-domain analogy.",
            &[("analogy_pair", Value::Bool(true))],
        );
    }
    if goal_contains(
        &goal_lower,
        &[
            "analogy",
            "isomorph",
            "homomorph",
            "cross-domain",
            "transfer",
        ],
    ) && (has_key(problem, "source")
        || has_key(problem, "target")
        || has_key(problem, "source_claim"))
    {
        return classify(
            ProblemClass::CrossDomain,
            0.9,
            "Goal and payload indicate cross-domain structural analogy/transfer.",
            &[],
        );
    }

    // 2. Dynamical / transition invariants.
    let system_type = string_field(problem, "system_type")
        .map(|value| value.to_lowercase())
        .unwrap_or_default();
    if has_key(problem, "transitions")
        || system_type == "transition"
        || system_type == "dynamical"
        || (has_key(problem, "initial_state")
            && (has_key(problem, "transitions") || has_key(problem, "expression")))
        || (goal_contains(&goal_lower, &["invariant", "conserved"])
            && (has_key(problem, "transitions")
                || has_key(problem, "matrix")
                || has_key(problem, "edges")))
    {
        let resolved = if system_type.is_empty() {
            "transition".to_owned()
        } else {
            system_type
        };
        return classify(
            ProblemClass::DynamicalInvariant,
            0.95,
            "Problem specifies state transitions or requests invariant discovery on a dynamical system.",
            &[("system_type", Value::String(resolved))],
        );
    }

    // 3. Recurrence & sequence structure.
    if has_key(problem, "sequence")
        || has_key(problem, "coefficients")
        || has_key(problem, "recurrence")
        || domain_hint == "sequence"
        || domain_hint == "recurrence"
        || expression.as_deref().is_some_and(has_indexed_call)
    {
        return classify(
            ProblemClass::RecurrenceSequence,
            0.95,
            "Problem provides a numeric sequence, recurrence coefficients, or indexed recurrence relation.",
            &[("has_sequence", Value::Bool(has_key(problem, "sequence")))],
        );
    }

    // 4. Explicit conjecture verification / refutation.
    if has_key(problem, "conjecture")
        || expression
            .as_deref()
            .is_some_and(has_relation_or_implication)
        || matches!(domain_hint.as_str(), "integers" | "naturals" | "reals")
        || goal_contains(
            &goal_lower,
            &[
                "refute",
                "counterexample",
                "disprove",
                "conjecture",
                "verify conjecture",
                "test conjecture",
            ],
        )
    {
        return classify(
            ProblemClass::ConjectureVerification,
            0.93,
            "Problem poses a conjecture, implication, inequality, or falsifiability goal.",
            &[("has_conjecture", Value::Bool(true))],
        );
    }

    // 5. Graph / matrix structures.
    if has_key(problem, "matrix")
        || has_key(problem, "matrices")
        || has_key(problem, "edges")
        || has_key(problem, "adjacency")
        || has_key(problem, "adjacency_matrix")
        || has_key(problem, "distance_matrix")
        || domain_hint == "graph"
        || domain_hint == "matrix"
    {
        return classify(
            ProblemClass::GraphMatrix,
            0.94,
            "Problem specifies graph topology, adjacency, distance matrix, or matrix operator.",
            &[
                (
                    "has_matrix",
                    Value::Bool(has_key(problem, "matrix") || has_key(problem, "matrices")),
                ),
                (
                    "has_graph",
                    Value::Bool(
                        has_key(problem, "edges")
                            || has_key(problem, "adjacency")
                            || has_key(problem, "adjacency_matrix"),
                    ),
                ),
            ],
        );
    }

    // 6. Polynomial / algebraic structures (including finite algebraic tables).
    if expression.is_some()
        || has_key(problem, "modulus")
        || has_key(problem, "table")
        || has_key(problem, "operation_table")
        || has_key(problem, "elements")
        || has_key(problem, "target_statement")
        || matches!(
            domain_hint.as_str(),
            "expression" | "equation" | "algebra" | "algebraic" | "combinatorics" | "polynomial"
        )
    {
        return classify(
            ProblemClass::PolynomialAlgebra,
            0.88,
            "Problem specifies algebraic expression, equation, polynomial, or finite algebraic structure.",
            &[],
        );
    }

    features.insert("fallback".to_owned(), Value::Bool(true));
    ProblemClassification {
        problem_class: ProblemClass::General,
        confidence: 0.5,
        rationale:
            "No domain-specific structural signature matched; using general reasoning profile."
                .to_owned(),
        detected_features: features,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn problem(value: Value) -> JsonMap {
        match value {
            Value::Object(map) => map.into_iter().collect(),
            other => panic!("expected object, got {other}"),
        }
    }

    #[test]
    fn every_problem_class_has_the_full_compatibility_row() {
        assert_eq!(PROBLEM_CLASSES.len(), PROBLEM_CLASS_COUNT);
        for problem_class in PROBLEM_CLASSES {
            let row = domain_compatibility(problem_class);
            assert_eq!(row.len(), 11, "{problem_class:?}");
            for (name, value) in row {
                assert!(!name.is_empty());
                assert!((0.0..=1.0).contains(value), "{name} = {value}");
                assert_eq!(compatibility(problem_class, name), *value);
            }
            assert_eq!(compatibility(problem_class, "unknown_operator"), 0.5);
        }
    }

    #[test]
    fn class_order_and_wire_names_match_the_contract() {
        let names: Vec<&str> = PROBLEM_CLASSES.iter().map(|class| class.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "polynomial_algebra",
                "recurrence_sequence",
                "dynamical_invariant",
                "graph_matrix",
                "conjecture_verification",
                "cross_domain",
                "general",
            ]
        );
    }

    #[test]
    fn analogy_pairs_are_cross_domain() {
        let result = classify_problem(
            &problem(json!({"source": {"elements": 3}, "target": {"elements": 3}})),
            None,
        );
        assert_eq!(result.problem_class, ProblemClass::CrossDomain);
        assert_eq!(result.confidence, 0.98);
        assert_eq!(result.detected_features["analogy_pair"], json!(true));

        let goal_only = classify_problem(
            &problem(json!({"source_claim": "x"})),
            Some("transfer the isomorphism"),
        );
        assert_eq!(goal_only.problem_class, ProblemClass::CrossDomain);
        assert_eq!(goal_only.confidence, 0.9);
    }

    #[test]
    fn transitions_are_dynamical() {
        let result = classify_problem(
            &problem(json!({"transitions": {"a": "b"}, "initial_state": {"a": 1}})),
            None,
        );
        assert_eq!(result.problem_class, ProblemClass::DynamicalInvariant);
        assert_eq!(result.detected_features["system_type"], json!("transition"));

        let hinted = classify_problem(
            &problem(json!({"system_type": "dynamical", "matrix": [[1, 0], [0, 1]]})),
            Some("find a conserved quantity"),
        );
        assert_eq!(hinted.problem_class, ProblemClass::DynamicalInvariant);
    }

    #[test]
    fn sequences_and_recurrences_are_detected() {
        let sequence = classify_problem(&problem(json!({"sequence": [1, 1, 2, 3, 5]})), None);
        assert_eq!(sequence.problem_class, ProblemClass::RecurrenceSequence);
        assert_eq!(sequence.detected_features["has_sequence"], json!(true));

        let indexed =
            classify_problem(&problem(json!({"expression": "a(n) = a(n - 1) + 2"})), None);
        assert_eq!(indexed.problem_class, ProblemClass::RecurrenceSequence);

        let domain = classify_problem(&problem(json!({"domain": "recurrence"})), None);
        assert_eq!(domain.problem_class, ProblemClass::RecurrenceSequence);
    }

    #[test]
    fn indexed_call_probe_respects_boundaries() {
        assert!(has_indexed_call("a(n)"));
        assert!(has_indexed_call("T(k + 2)"));
        assert!(has_indexed_call("fib ( n-1 )"));
        // The probe is deliberately the same broad syntactic hint as the
        // Python regex: any `name(arg)` shape matches, including ordinary
        // function calls. Classification combines it with other features.
        assert!(has_indexed_call("sin(x) + cos(y)"));
        assert!(!has_indexed_call("f(n, m)"));
        assert!(!has_indexed_call("plain text"));
    }

    #[test]
    fn conjectures_and_relations_are_detected() {
        for text in ["n^2 >= 0", "if n > 0 then n > 0", "x != y", "a => b"] {
            let result = classify_problem(&problem(json!({"expression": text})), None);
            assert_eq!(
                result.problem_class,
                ProblemClass::ConjectureVerification,
                "{text}"
            );
            assert_eq!(result.detected_features["has_conjecture"], json!(true));
        }
        let explicit = classify_problem(
            &problem(json!({"conjecture": "every even n is a sum"})),
            None,
        );
        assert_eq!(explicit.problem_class, ProblemClass::ConjectureVerification);
        let goal = classify_problem(
            &problem(json!({"title": "t"})),
            Some("find a counterexample"),
        );
        assert_eq!(goal.problem_class, ProblemClass::ConjectureVerification);
    }

    #[test]
    fn graphs_and_matrices_are_detected() {
        let graph = classify_problem(&problem(json!({"edges": [[0, 1], [1, 2]]})), None);
        assert_eq!(graph.problem_class, ProblemClass::GraphMatrix);
        assert_eq!(graph.detected_features["has_graph"], json!(true));
        assert_eq!(graph.detected_features["has_matrix"], json!(false));

        let matrix = classify_problem(&problem(json!({"matrix": [[1, 2], [3, 4]]})), None);
        assert_eq!(matrix.problem_class, ProblemClass::GraphMatrix);
        assert_eq!(matrix.detected_features["has_matrix"], json!(true));

        let metric = classify_problem(&problem(json!({"distance_matrix": [[0, 1], [1, 0]]})), None);
        assert_eq!(metric.problem_class, ProblemClass::GraphMatrix);
    }

    #[test]
    fn algebraic_payloads_are_polynomial_algebra() {
        let expression = classify_problem(&problem(json!({"expression": "x^2 + 2*x + 1"})), None);
        assert_eq!(expression.problem_class, ProblemClass::PolynomialAlgebra);

        let table = classify_problem(
            &problem(json!({"elements": ["e", "a"], "table": [["e", "a"], ["a", "e"]]})),
            None,
        );
        assert_eq!(table.problem_class, ProblemClass::PolynomialAlgebra);

        let target = classify_problem(&problem(json!({"target_statement": "x + 0 = x"})), None);
        assert_eq!(target.problem_class, ProblemClass::PolynomialAlgebra);
    }

    #[test]
    fn unstructured_problems_fall_back_to_general() {
        let result = classify_problem(&problem(json!({"title": "mystery"})), None);
        assert_eq!(result.problem_class, ProblemClass::General);
        assert_eq!(result.confidence, 0.5);
        assert_eq!(result.detected_features["fallback"], json!(true));
        assert_eq!(result.class_name(), "general");
    }

    #[test]
    fn classification_is_deterministic_and_populates_features() {
        let input = problem(json!({"expression": "x^2 - 1", "domain": "algebra"}));
        let first = classify_problem(&input, Some("factor"));
        let second = classify_problem(&input, Some("factor"));
        assert_eq!(first, second);
        assert_eq!(first.detected_features["domain_hint"], json!("algebra"));
        assert_eq!(first.detected_features["has_expression"], json!(true));
        assert_eq!(first.detected_features["goal"], json!("factor"));
        assert_eq!(
            first.detected_features["keys"],
            json!(["domain", "expression"])
        );
    }
}
