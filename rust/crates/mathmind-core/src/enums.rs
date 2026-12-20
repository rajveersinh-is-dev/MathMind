//! Core enumerations shared across the MathMind Rust workspace.
//!
//! String representations are part of the wire contract and mirror the Python
//! implementation (`backend/mathmind/core/enums.py`, the analogy classifier,
//! and the orchestrator problem classifier).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::errors::MathMindError;

/// Formal and empirical verification states for mathematical outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum VerificationStatus {
    /// Backed by a complete formal proof (or an equivalent machine check).
    Verified,
    /// Plausible and supported by evidence, but not formally verified.
    Candidate,
    /// Produced by an experiment without a proof claim.
    Experimental,
    /// A counterexample or disproof was found.
    Refuted,
    /// Evidence is insufficient to decide.
    Inconclusive,
    /// The producing computation failed.
    Error,
}

/// Epistemic storage tiers enforcing strict anti-conflation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum KnowledgeTier {
    /// Only formally verified results may live here.
    VerifiedKnowledge,
    /// Unverified but plausible results.
    CandidateKnowledge,
    /// Raw experimental evidence, including inconclusive runs.
    ExperimentalEvidence,
    /// Refuted results and failed computations, kept for learning.
    RejectedOrInvalidResults,
}

/// Typed relations between knowledge items in the dependency graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RelationType {
    /// The source item depends on the target.
    DependsOn,
    /// The source item was derived from the target.
    DerivedFrom,
    /// The source item is structurally analogous to the target.
    AnalogousTo,
    /// The source item refutes the target.
    Refutes,
    /// The source item refines the target.
    Refines,
}

/// Classification of a cross-domain structural alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AlignmentClass {
    /// A structure-preserving bijection in both directions.
    ExactIsomorphism,
    /// A structure-preserving map that is not bijective.
    Homomorphism,
    /// Some structure is preserved but the correspondence is incomplete.
    PartialCorrespondence,
    /// A plausible analogy supported by heuristics, not a proof.
    HeuristicAnalogy,
    /// Surface-level resemblance with little structural content.
    SuperficialResemblance,
}

/// Deterministic structural classification of a mathematical problem.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ProblemClass {
    /// Polynomial identities, factorization, and algebraic manipulation.
    PolynomialAlgebra,
    /// Recurrences and integer sequences.
    RecurrenceSequence,
    /// Dynamical systems and conserved quantities.
    DynamicalInvariant,
    /// Graphs, adjacency matrices, and spectral questions.
    GraphMatrix,
    /// Conjecture verification and counterexample search.
    ConjectureVerification,
    /// Problems whose structure spans several domains.
    CrossDomain,
    /// Fallback when no structure is detected.
    #[default]
    General,
}

impl KnowledgeTier {
    /// Verification statuses permitted in this tier.
    pub const fn allowed_statuses(self) -> &'static [VerificationStatus] {
        match self {
            Self::VerifiedKnowledge => &[VerificationStatus::Verified],
            Self::CandidateKnowledge => &[VerificationStatus::Candidate],
            Self::ExperimentalEvidence => &[
                VerificationStatus::Experimental,
                VerificationStatus::Inconclusive,
            ],
            Self::RejectedOrInvalidResults => {
                &[VerificationStatus::Refuted, VerificationStatus::Error]
            }
        }
    }

    /// Whether `status` may be stored in this tier.
    pub const fn is_compatible_with(self, status: VerificationStatus) -> bool {
        matches!(
            (self, status),
            (Self::VerifiedKnowledge, VerificationStatus::Verified)
                | (Self::CandidateKnowledge, VerificationStatus::Candidate)
                | (
                    Self::ExperimentalEvidence,
                    VerificationStatus::Experimental | VerificationStatus::Inconclusive
                )
                | (
                    Self::RejectedOrInvalidResults,
                    VerificationStatus::Refuted | VerificationStatus::Error
                )
        )
    }
}

/// Return true if `status` is permitted in `tier`.
///
/// Free-function form kept for parity with the Python API.
pub const fn is_tier_compatible_with_status(
    tier: KnowledgeTier,
    status: VerificationStatus,
) -> bool {
    tier.is_compatible_with(status)
}

macro_rules! impl_string_conversions {
    ($ty:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        impl $ty {
            /// Every variant, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Canonical wire representation.
            pub const fn as_str(&self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl FromStr for $ty {
            type Err = MathMindError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(MathMindError::validation(format!(
                        "unknown {} value: {value:?}",
                        stringify!($ty)
                    ))),
                }
            }
        }
    };
}

impl_string_conversions!(VerificationStatus {
    Verified => "VERIFIED",
    Candidate => "CANDIDATE",
    Experimental => "EXPERIMENTAL",
    Refuted => "REFUTED",
    Inconclusive => "INCONCLUSIVE",
    Error => "ERROR",
});

impl_string_conversions!(KnowledgeTier {
    VerifiedKnowledge => "VERIFIED_KNOWLEDGE",
    CandidateKnowledge => "CANDIDATE_KNOWLEDGE",
    ExperimentalEvidence => "EXPERIMENTAL_EVIDENCE",
    RejectedOrInvalidResults => "REJECTED_OR_INVALID_RESULTS",
});

impl_string_conversions!(RelationType {
    DependsOn => "DEPENDS_ON",
    DerivedFrom => "DERIVED_FROM",
    AnalogousTo => "ANALOGOUS_TO",
    Refutes => "REFUTES",
    Refines => "REFINES",
});

impl_string_conversions!(AlignmentClass {
    ExactIsomorphism => "EXACT_ISOMORPHISM",
    Homomorphism => "HOMOMORPHISM",
    PartialCorrespondence => "PARTIAL_CORRESPONDENCE",
    HeuristicAnalogy => "HEURISTIC_ANALOGY",
    SuperficialResemblance => "SUPERFICIAL_RESEMBLANCE",
});

impl_string_conversions!(ProblemClass {
    PolynomialAlgebra => "polynomial_algebra",
    RecurrenceSequence => "recurrence_sequence",
    DynamicalInvariant => "dynamical_invariant",
    GraphMatrix => "graph_matrix",
    ConjectureVerification => "conjecture_verification",
    CrossDomain => "cross_domain",
    General => "general",
});

#[cfg(test)]
mod tests {
    use serde::Serialize;
    use serde::de::DeserializeOwned;

    use super::*;

    fn assert_wire_roundtrip<T>(values: &[T])
    where
        T: Copy
            + fmt::Debug
            + fmt::Display
            + PartialEq
            + FromStr<Err = MathMindError>
            + Serialize
            + DeserializeOwned,
    {
        for &value in values {
            let text = value.to_string();
            assert_eq!(text.parse::<T>().unwrap(), value);
            let json = serde_json::to_value(value).unwrap();
            assert_eq!(json, serde_json::Value::String(text));
            let decoded: T = serde_json::from_value(json).unwrap();
            assert_eq!(decoded, value);
        }
    }

    #[test]
    fn all_enums_roundtrip_through_strings_and_json() {
        assert_wire_roundtrip(VerificationStatus::ALL);
        assert_wire_roundtrip(KnowledgeTier::ALL);
        assert_wire_roundtrip(RelationType::ALL);
        assert_wire_roundtrip(AlignmentClass::ALL);
        assert_wire_roundtrip(ProblemClass::ALL);
    }

    #[test]
    fn wire_strings_match_the_python_contract() {
        assert_eq!(VerificationStatus::Verified.as_str(), "VERIFIED");
        assert_eq!(VerificationStatus::Error.as_str(), "ERROR");
        assert_eq!(
            KnowledgeTier::RejectedOrInvalidResults.as_str(),
            "REJECTED_OR_INVALID_RESULTS"
        );
        assert_eq!(RelationType::DependsOn.as_str(), "DEPENDS_ON");
        assert_eq!(
            AlignmentClass::PartialCorrespondence.as_str(),
            "PARTIAL_CORRESPONDENCE"
        );
        assert_eq!(ProblemClass::GraphMatrix.as_str(), "graph_matrix");
        assert_eq!(ProblemClass::default(), ProblemClass::General);
    }

    #[test]
    fn tier_compatibility_matches_the_python_matrix() {
        for &tier in KnowledgeTier::ALL {
            for &status in VerificationStatus::ALL {
                let expected = matches!(
                    (tier, status),
                    (
                        KnowledgeTier::VerifiedKnowledge,
                        VerificationStatus::Verified
                    ) | (
                        KnowledgeTier::CandidateKnowledge,
                        VerificationStatus::Candidate
                    ) | (
                        KnowledgeTier::ExperimentalEvidence,
                        VerificationStatus::Experimental | VerificationStatus::Inconclusive
                    ) | (
                        KnowledgeTier::RejectedOrInvalidResults,
                        VerificationStatus::Refuted | VerificationStatus::Error
                    )
                );
                assert_eq!(
                    tier.is_compatible_with(status),
                    expected,
                    "tier {tier:?} / status {status:?}"
                );
                assert_eq!(
                    is_tier_compatible_with_status(tier, status),
                    expected,
                    "free function disagrees for {tier:?} / {status:?}"
                );
                assert_eq!(
                    tier.allowed_statuses().contains(&status),
                    expected,
                    "allowed_statuses disagrees for {tier:?} / {status:?}"
                );
            }
        }
    }

    #[test]
    fn verified_knowledge_rejects_unverified_statuses() {
        assert!(KnowledgeTier::VerifiedKnowledge.is_compatible_with(VerificationStatus::Verified));
        for &status in VerificationStatus::ALL {
            if status != VerificationStatus::Verified {
                assert!(!KnowledgeTier::VerifiedKnowledge.is_compatible_with(status));
            }
        }
    }

    #[test]
    fn invalid_wire_strings_are_validation_errors() {
        let err = "verified".parse::<VerificationStatus>().unwrap_err();
        assert_eq!(err.error_code(), "VALIDATION_ERROR");
        assert_eq!(err.http_status(), 422);

        assert!("bogus".parse::<VerificationStatus>().is_err());
        assert!("bogus".parse::<KnowledgeTier>().is_err());
        assert!("bogus".parse::<RelationType>().is_err());
        assert!("bogus".parse::<AlignmentClass>().is_err());
        assert!("bogus".parse::<ProblemClass>().is_err());
    }
}
