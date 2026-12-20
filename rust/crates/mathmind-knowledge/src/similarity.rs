//! Structural fingerprinting, AST tokenization, and hybrid similarity scoring.
//!
//! Direct port of `backend/mathmind/knowledge/similarity.py`. Scores are
//! rounded to six decimals exactly like the Python implementation.

use std::collections::{BTreeMap, HashSet};
use std::hash::Hash;

use crate::canonical::sha256_hex;

/// Operator tokens that receive dedicated feature-vector entries.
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

/// Compute a deterministic SHA-256 structural fingerprint from canonical form and domain.
pub fn compute_structural_fingerprint(canonical_form: &str, domain: &str) -> String {
    let normalized_canon = canonical_form
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let normalized_domain = domain.trim().to_lowercase();
    sha256_hex(format!("{normalized_domain}::{normalized_canon}").as_bytes())
}

/// Extract normalized mathematical/AST tokens from an expression or statement.
///
/// Token grammar (mirroring the Python regex):
/// `[A-Za-z_][A-Za-z0-9_]* | \d+(\.\d+)? | ** | == | != | <= | >= | [+\-*/^=<>()\[\],]`.
/// Numeric literals become `NUM_INT`/`NUM_FLOAT` and `**` is normalized to `^`.
pub fn extract_ast_tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let current = chars[index];
        if current.is_ascii_alphabetic() || current == '_' {
            let start = index;
            index += 1;
            while index < chars.len()
                && (chars[index].is_ascii_alphanumeric() || chars[index] == '_')
            {
                index += 1;
            }
            tokens.push(chars[start..index].iter().collect());
            continue;
        }
        if current.is_ascii_digit() {
            index += 1;
            while index < chars.len() && chars[index].is_ascii_digit() {
                index += 1;
            }
            let is_float =
                index + 1 < chars.len() && chars[index] == '.' && chars[index + 1].is_ascii_digit();
            if is_float {
                index += 1;
                while index < chars.len() && chars[index].is_ascii_digit() {
                    index += 1;
                }
                tokens.push("NUM_FLOAT".to_owned());
            } else {
                tokens.push("NUM_INT".to_owned());
            }
            continue;
        }
        let pair = chars.get(index + 1).copied();
        let two_char = match (current, pair) {
            ('*', Some('*')) => Some("^"),
            ('=', Some('=')) => Some("=="),
            ('!', Some('=')) => Some("!="),
            ('<', Some('=')) => Some("<="),
            ('>', Some('=')) => Some(">="),
            _ => None,
        };
        if let Some(token) = two_char {
            tokens.push(token.to_owned());
            index += 2;
            continue;
        }
        if matches!(
            current,
            '+' | '-' | '*' | '/' | '^' | '=' | '<' | '>' | '(' | ')' | '[' | ']' | ','
        ) {
            tokens.push(current.to_string());
        }
        index += 1;
    }
    tokens
}

/// Build a structural feature vector for cosine similarity retrieval.
pub fn extract_feature_vector(text: &str, domain: &str) -> BTreeMap<String, f64> {
    let tokens = extract_ast_tokens(text);
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for token in &tokens {
        *counts.entry(token.as_str()).or_insert(0) += 1;
    }
    let mut vector = BTreeMap::new();
    vector.insert("token_count".to_owned(), tokens.len() as f64);
    vector.insert("unique_token_count".to_owned(), counts.len() as f64);
    vector.insert("paren_depth".to_owned(), estimate_max_depth(text) as f64);
    vector.insert(
        "num_literals".to_owned(),
        (counts.get("NUM_INT").copied().unwrap_or(0)
            + counts.get("NUM_FLOAT").copied().unwrap_or(0)) as f64,
    );
    for operator in OPERATOR_KEYS {
        if let Some(count) = counts.get(operator) {
            vector.insert(format!("op:{operator}"), *count as f64);
        }
    }
    let identifier_count = tokens
        .iter()
        .filter(|token| {
            token.starts_with(|c: char| c.is_ascii_alphabetic())
                && !OPERATOR_KEYS.contains(&token.as_str())
                && token.as_str() != "NUM_INT"
                && token.as_str() != "NUM_FLOAT"
        })
        .count();
    let unique_identifiers: HashSet<&str> = tokens
        .iter()
        .filter(|token| {
            token.starts_with(|c: char| c.is_ascii_alphabetic())
                && !OPERATOR_KEYS.contains(&token.as_str())
                && token.as_str() != "NUM_INT"
                && token.as_str() != "NUM_FLOAT"
        })
        .map(String::as_str)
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

/// Maximum bracket nesting depth of `text`.
fn estimate_max_depth(text: &str) -> usize {
    let mut depth = 0_usize;
    let mut max_depth = 0_usize;
    for ch in text.chars() {
        match ch {
            '(' | '[' => {
                depth += 1;
                max_depth = max_depth.max(depth);
            }
            ')' | ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max_depth
}

/// Cosine similarity in `[0.0, 1.0]` between two sparse feature maps.
pub fn cosine_similarity(
    vector_a: &BTreeMap<String, f64>,
    vector_b: &BTreeMap<String, f64>,
) -> f64 {
    if vector_a.is_empty() || vector_b.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0;
    for (key, value_a) in vector_a {
        if let Some(value_b) = vector_b.get(key) {
            dot += value_a * value_b;
        }
    }
    if dot <= 0.0 {
        return 0.0;
    }
    let norm_a = vector_a.values().map(|v| v * v).sum::<f64>().sqrt();
    let norm_b = vector_b.values().map(|v| v * v).sum::<f64>().sqrt();
    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    (dot / (norm_a * norm_b)).clamp(0.0, 1.0)
}

/// Jaccard similarity in `[0.0, 1.0]` between two token collections.
pub fn jaccard_similarity<A, B, T>(tokens_a: A, tokens_b: B) -> f64
where
    A: IntoIterator<Item = T>,
    B: IntoIterator<Item = T>,
    T: Eq + Hash,
{
    let set_a: HashSet<T> = tokens_a.into_iter().collect();
    let set_b: HashSet<T> = tokens_b.into_iter().collect();
    if set_a.is_empty() || set_b.is_empty() {
        return 0.0;
    }
    let intersection = set_a.intersection(&set_b).count();
    let union = set_a.union(&set_b).count();
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

/// Normalized token-overlap score between query text and target text.
pub fn text_similarity(query: &str, target_text: &str) -> f64 {
    let query_words = word_tokens(query);
    let target_words = word_tokens(target_text);
    if query_words.is_empty() || target_words.is_empty() {
        return 0.0;
    }
    let intersection = query_words.intersection(&target_words).count();
    let mut base = intersection as f64 / query_words.len() as f64;
    let query_lower = query.trim().to_lowercase();
    if !query_lower.is_empty() && target_text.to_lowercase().contains(&query_lower) {
        base = (base + 0.25).min(1.0);
    }
    round6(base.min(1.0))
}

/// Lowercased `[A-Za-z0-9_]+` words of `text`.
fn word_tokens(text: &str) -> HashSet<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut words = HashSet::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index].is_ascii_alphanumeric() || chars[index] == '_' {
            let start = index;
            while index < chars.len()
                && (chars[index].is_ascii_alphanumeric() || chars[index] == '_')
            {
                index += 1;
            }
            words.insert(
                chars[start..index]
                    .iter()
                    .collect::<String>()
                    .to_lowercase(),
            );
        } else {
            index += 1;
        }
    }
    words
}

/// Inputs to [`compute_hybrid_score`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HybridScoreInput {
    /// Query fingerprint equalled the item fingerprint.
    pub exact_fingerprint: bool,
    /// Cosine similarity of feature vectors.
    pub cosine_sim: f64,
    /// Jaccard similarity of AST tokens.
    pub jaccard_sim: f64,
    /// Text similarity.
    pub text_sim: f64,
    /// A query string was supplied.
    pub has_query_text: bool,
    /// Feature vectors are available on both sides.
    pub has_features: bool,
    /// Token lists are available on both sides.
    pub has_tokens: bool,
}

/// Combine exact fingerprint, cosine features, Jaccard AST tokens, and text score.
pub fn compute_hybrid_score(input: HybridScoreInput) -> f64 {
    if input.exact_fingerprint {
        return 1.0;
    }
    let mut weighted_sum = 0.0;
    let mut weight_total = 0.0;
    if input.has_features {
        weighted_sum += 0.45 * input.cosine_sim;
        weight_total += 0.45;
    }
    if input.has_tokens {
        weighted_sum += 0.35 * input.jaccard_sim;
        weight_total += 0.35;
    }
    if input.has_query_text {
        weighted_sum += 0.20 * input.text_sim;
        weight_total += 0.20;
    }
    if weight_total == 0.0 {
        return round6(0.5 * input.cosine_sim + 0.5 * input.jaccard_sim);
    }
    round6((weighted_sum / weight_total).min(0.999_999))
}

/// Round to six decimal places (the precision used on the wire).
pub fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_is_deterministic_and_domain_sensitive() {
        let first = compute_structural_fingerprint("a + b = b + a", "algebra");
        let second = compute_structural_fingerprint("  a +  b = b + a ", " ALGEBRA ");
        assert_eq!(first, second);
        assert_eq!(first.len(), 64);
        assert_ne!(
            first,
            compute_structural_fingerprint("a + b = b + a", "geometry")
        );
        assert_ne!(
            first,
            compute_structural_fingerprint("a + b = b + b", "algebra")
        );
    }

    #[test]
    fn tokenizer_normalizes_numbers_and_powers() {
        assert_eq!(
            extract_ast_tokens("x**2 + 3.5*y"),
            vec!["x", "^", "NUM_INT", "+", "NUM_FLOAT", "*", "y"]
        );
        assert_eq!(extract_ast_tokens(""), Vec::<String>::new());
        assert_eq!(
            extract_ast_tokens("(a <= b) == c"),
            vec!["(", "a", "<=", "b", ")", "==", "c"]
        );
        // Unsupported characters are skipped, not errors.
        assert_eq!(extract_ast_tokens("x @ y"), vec!["x", "y"]);
    }

    #[test]
    fn feature_vector_contains_structural_entries() {
        let features = extract_feature_vector("sin(x)^2 + cos(x)^2", "trigonometry");
        assert_eq!(features.get("token_count"), Some(&(13.0)));
        assert_eq!(features.get("paren_depth"), Some(&1.0));
        assert_eq!(features.get("num_literals"), Some(&2.0));
        assert_eq!(features.get("op:sin"), Some(&1.0));
        assert_eq!(features.get("op:cos"), Some(&1.0));
        assert_eq!(features.get("domain:trigonometry"), Some(&1.0));
        assert_eq!(features.get("identifier_count"), Some(&2.0));
        assert_eq!(features.get("unique_identifier_count"), Some(&1.0));

        let no_domain = extract_feature_vector("x", "");
        assert!(!no_domain.keys().any(|key| key.starts_with("domain:")));
    }

    #[test]
    fn depth_estimation_tracks_nesting_and_ignores_unbalanced_closers() {
        assert_eq!(estimate_max_depth("((a))"), 2);
        assert_eq!(estimate_max_depth("([a])"), 2);
        assert_eq!(estimate_max_depth(")("), 1);
        assert_eq!(estimate_max_depth("no brackets"), 0);
    }

    #[test]
    fn cosine_similarity_covers_extremes() {
        let a = extract_feature_vector("x + y", "algebra");
        let b = extract_feature_vector("x + y", "algebra");
        assert!((cosine_similarity(&a, &b) - 1.0).abs() < 1e-12);
        assert_eq!(cosine_similarity(&a, &BTreeMap::new()), 0.0);

        let mut zero = BTreeMap::new();
        zero.insert("k".to_owned(), 0.0);
        assert_eq!(cosine_similarity(&zero, &a), 0.0);

        let mut disjoint_a = BTreeMap::new();
        disjoint_a.insert("a".to_owned(), 1.0);
        let mut disjoint_b = BTreeMap::new();
        disjoint_b.insert("b".to_owned(), 1.0);
        assert_eq!(cosine_similarity(&disjoint_a, &disjoint_b), 0.0);
    }

    #[test]
    fn jaccard_similarity_covers_extremes() {
        let a = vec!["x", "y", "z"];
        assert_eq!(jaccard_similarity(a.clone(), a.clone()), 1.0);
        assert_eq!(jaccard_similarity(a.clone(), vec!["q"]), 0.0);
        assert_eq!(jaccard_similarity(a.clone(), vec!["x", "y"]), 2.0 / 3.0);
        assert_eq!(jaccard_similarity(Vec::<&str>::new(), a), 0.0);
    }

    #[test]
    fn text_similarity_rewards_substrings() {
        assert_eq!(text_similarity("", "anything"), 0.0);
        assert_eq!(text_similarity("abc", ""), 0.0);
        assert_eq!(text_similarity("x + y", "x + y"), 1.0);
        // All query words present -> 1.0 before the substring bonus caps at 1.0.
        assert_eq!(text_similarity("x", "x + y"), 1.0);
        // Substring bonus applies but is capped.
        assert_eq!(text_similarity("a", "A"), 1.0);
        let partial = text_similarity("alpha beta", "alpha gamma");
        assert!((partial - 0.5).abs() < 1e-12, "{partial}");
    }

    #[test]
    fn hybrid_score_matches_python_weights() {
        let exact = compute_hybrid_score(HybridScoreInput {
            exact_fingerprint: true,
            ..Default::default()
        });
        assert_eq!(exact, 1.0);

        let all = compute_hybrid_score(HybridScoreInput {
            exact_fingerprint: false,
            cosine_sim: 0.5,
            jaccard_sim: 0.5,
            text_sim: 0.5,
            has_query_text: true,
            has_features: true,
            has_tokens: true,
        });
        assert_eq!(all, 0.5);

        let only_features = compute_hybrid_score(HybridScoreInput {
            cosine_sim: 0.8,
            has_features: true,
            ..Default::default()
        });
        assert_eq!(only_features, 0.8);

        let nothing = compute_hybrid_score(HybridScoreInput {
            cosine_sim: 0.5,
            jaccard_sim: 0.5,
            ..Default::default()
        });
        assert_eq!(nothing, 0.5);

        let capped = compute_hybrid_score(HybridScoreInput {
            cosine_sim: 1.0,
            jaccard_sim: 1.0,
            text_sim: 1.0,
            has_query_text: true,
            has_features: true,
            has_tokens: true,
            ..Default::default()
        });
        assert_eq!(capped, 0.999_999);
    }

    #[test]
    fn round6_truncates_to_six_decimals() {
        assert_eq!(round6(1.234_567_89), 1.234_568);
        assert_eq!(round6(0.1 + 0.2), 0.3);
    }
}
