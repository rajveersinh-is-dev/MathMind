//! Structured diagnosis of Lean failures.
//!
//! [`diagnose_lean_error`] turns raw `stderr`/`stdout` from a Lean run (or from
//! the verification audit around it) into repair hints. It is deliberately
//! heuristic: it groups the well-known Lean 4 message shapes into stable
//! categories so callers and agents can react without re-parsing free text.

use std::fmt;

/// Longest evidence snippet kept per matching line, in characters.
const MAX_EVIDENCE_CHARS: usize = 300;
/// Maximum evidence lines kept per category.
const MAX_EVIDENCE_LINES: usize = 3;

/// Category of a diagnosed Lean failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LeanErrorCategory {
    /// An `import` cannot be resolved.
    MissingImport,
    /// A term has the wrong type.
    TypeMismatch,
    /// A proof left open goals.
    UnsolvedGoals,
    /// A name is not in scope.
    UnknownIdentifier,
    /// A tactic could not make progress.
    TacticFailed,
    /// The run hit its wall-clock or heartbeat limit.
    Timeout,
    /// The Stage-1 lexical audit rejected the source.
    SecurityRejected,
    /// The process hit its memory cap.
    MemoryLimit,
}

impl LeanErrorCategory {
    /// Stable snake-case identifier used by callers and serialized reports.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingImport => "missing_import",
            Self::TypeMismatch => "type_mismatch",
            Self::UnsolvedGoals => "unsolved_goals",
            Self::UnknownIdentifier => "unknown_identifier",
            Self::TacticFailed => "tactic_failed",
            Self::Timeout => "timeout",
            Self::SecurityRejected => "security_rejected",
            Self::MemoryLimit => "memory_limit",
        }
    }

    /// Short explanation of what the category means.
    #[must_use]
    pub const fn summary(self) -> &'static str {
        match self {
            Self::MissingImport => "an imported module could not be resolved",
            Self::TypeMismatch => "a term does not have the expected type",
            Self::UnsolvedGoals => "the proof left goals open",
            Self::UnknownIdentifier => "a name is unknown in this context",
            Self::TacticFailed => "a tactic failed to make progress",
            Self::Timeout => "the run exceeded its time budget",
            Self::SecurityRejected => "the source was rejected by the security audit",
            Self::MemoryLimit => "the run exceeded its memory budget",
        }
    }

    /// Actionable repair hint for the category.
    #[must_use]
    pub const fn hint(self) -> &'static str {
        match self {
            Self::MissingImport => {
                "Add the missing `import` (only Init, Std, MathMindLean and allowlisted \
                 Mathlib modules are accepted)."
            }
            Self::TypeMismatch => {
                "Check the statement and the proof term: the elaborated type does not \
                 match the expected one."
            }
            Self::UnsolvedGoals => {
                "Close every remaining goal; `sorry`/`admit` are rejected by the audit."
            }
            Self::UnknownIdentifier => {
                "Check the spelling and namespace, or import the module that declares the name."
            }
            Self::TacticFailed => {
                "The tactic could not make progress; try another tactic or pass explicit \
                 arguments."
            }
            Self::Timeout => {
                "Reduce the proof or import cost, or raise the request timeout within its \
                 schema bound."
            }
            Self::SecurityRejected => {
                "Remove the forbidden construct, attribute or import; the Stage-1 lexical \
                 audit rejects it before Lean runs."
            }
            Self::MemoryLimit => {
                "Reduce imports/proof cost or raise `LeanConfig::max_memory_mb` (Lean `-M`)."
            }
        }
    }
}

impl fmt::Display for LeanErrorCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One structured repair hint, with the output lines that triggered it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeanDiagnostic {
    /// Diagnosed category.
    pub category: LeanErrorCategory,
    /// Short explanation of the category.
    pub summary: &'static str,
    /// Suggested repair.
    pub hint: &'static str,
    /// Matching output lines (trimmed, truncated, at most three).
    pub evidence: Vec<String>,
}

struct Pattern {
    category: LeanErrorCategory,
    needles: &'static [&'static str],
}

/// Needle table, ordered by diagnostic priority.
///
/// Matching is case-insensitive substring matching on each output line; the
/// first category to match a line owns it for evidence purposes, but every
/// category can still be reported once.
const PATTERNS: &[Pattern] = &[
    Pattern {
        category: LeanErrorCategory::MemoryLimit,
        needles: &[
            "memory_exception",
            "excessive memory consumption",
            "memory consumption threshold",
            "out of memory",
            "cannot allocate memory",
            "bad_alloc",
            "memory limit",
        ],
    },
    Pattern {
        category: LeanErrorCategory::Timeout,
        needles: &["timed out", "timeout", "maximum heartbeats", "heartbeats"],
    },
    Pattern {
        category: LeanErrorCategory::SecurityRejected,
        needles: &[
            "audit rejected",
            "forbidden construct",
            "unauthorized_import",
            "unauthorized import",
            "kernel binding probe failed",
            "kernel trust",
            "attribute:",
        ],
    },
    Pattern {
        category: LeanErrorCategory::MissingImport,
        needles: &[
            "unknown module",
            "unknown package",
            "module prefix",
            "search path entries",
            "could not resolve import",
            "failed to open file",
            "object file",
        ],
    },
    Pattern {
        category: LeanErrorCategory::UnsolvedGoals,
        needles: &[
            "unsolved goals",
            "unsolved goal",
            "declaration uses 'sorry'",
            "declaration uses \"sorry\"",
        ],
    },
    Pattern {
        category: LeanErrorCategory::UnknownIdentifier,
        needles: &[
            "unknown identifier",
            "unknown constant",
            "unknown namespace",
            "unknown declaration",
            "unknown name",
        ],
    },
    Pattern {
        category: LeanErrorCategory::TypeMismatch,
        needles: &[
            "type mismatch",
            "application type mismatch",
            "failed to unify",
            "but is expected to have type",
            "does not have the expected type",
        ],
    },
    Pattern {
        category: LeanErrorCategory::TacticFailed,
        needles: &[
            "tactic '",
            "tactic failed",
            "failed to synthesize instance",
            "made no progress",
            "no goals to be solved",
            "unknown tactic",
        ],
    },
];

fn matches_pattern(line: &str, pattern: &Pattern) -> bool {
    let lower = line.to_lowercase();
    pattern.needles.iter().any(|needle| lower.contains(needle))
}

fn truncate_line(line: &str) -> String {
    let trimmed = line.trim();
    let mut truncated: String = trimmed.chars().take(MAX_EVIDENCE_CHARS).collect();
    if truncated.chars().count() < trimmed.chars().count() {
        truncated.push('…');
    }
    truncated
}

/// Diagnose raw Lean output and return structured repair hints.
///
/// Both streams are inspected because Lean writes most messages to `stderr`
/// but `#check`-style output and some wrappers print to `stdout`. The result
/// contains at most one diagnostic per category, ordered by priority
/// (memory, timeout, security, import, goals, name, type, tactic). An empty
/// vector means no known failure shape was recognized.
#[must_use]
pub fn diagnose_lean_error(stderr: &str, stdout: &str) -> Vec<LeanDiagnostic> {
    let lines: Vec<&str> = stderr.lines().chain(stdout.lines()).collect();
    let mut diagnostics = Vec::new();
    for pattern in PATTERNS {
        let evidence: Vec<String> = lines
            .iter()
            .filter(|line| matches_pattern(line, pattern))
            .take(MAX_EVIDENCE_LINES)
            .map(|line| truncate_line(line))
            .filter(|line| !line.is_empty())
            .collect();
        if !evidence.is_empty() {
            diagnostics.push(LeanDiagnostic {
                category: pattern.category,
                summary: pattern.category.summary(),
                hint: pattern.category.hint(),
                evidence,
            });
        }
    }
    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;

    fn categories(stderr: &str, stdout: &str) -> Vec<LeanErrorCategory> {
        diagnose_lean_error(stderr, stdout)
            .into_iter()
            .map(|diagnostic| diagnostic.category)
            .collect()
    }

    #[test]
    fn recognizes_every_category() {
        let cases: &[(&str, LeanErrorCategory)] = &[
            (
                "error: unknown module prefix 'Mathlib'",
                LeanErrorCategory::MissingImport,
            ),
            (
                "error: type mismatch\n  has type Nat but is expected to have type Bool",
                LeanErrorCategory::TypeMismatch,
            ),
            (
                "error: unsolved goals\ncase h\n⊢ 1 = 2",
                LeanErrorCategory::UnsolvedGoals,
            ),
            (
                "error: unknown identifier 'foo'",
                LeanErrorCategory::UnknownIdentifier,
            ),
            (
                "error: tactic 'omega' failed",
                LeanErrorCategory::TacticFailed,
            ),
            (
                "Lean 4 verification timed out after 30s.",
                LeanErrorCategory::Timeout,
            ),
            (
                "Stage 1 audit rejected forbidden constructs: sorry",
                LeanErrorCategory::SecurityRejected,
            ),
            (
                "lean::memory_exception: excessive memory consumption detected at 'interpreter'",
                LeanErrorCategory::MemoryLimit,
            ),
        ];
        for (message, expected) in cases {
            let found = categories(message, "");
            assert!(
                found.contains(expected),
                "{expected:?} not diagnosed in {message:?}: {found:?}"
            );
        }
    }

    #[test]
    fn returns_one_diagnostic_per_category_in_priority_order() {
        let stderr = "\
error: unknown identifier 'x'\n\
error: type mismatch\n\
error: unsolved goals\n\
lean::memory_exception: excessive memory consumption\n\
Lean 4 verification timed out after 30s.\n\
error: type mismatch\n";
        let diagnostics = diagnose_lean_error(stderr, "");
        let found: Vec<LeanErrorCategory> = diagnostics.iter().map(|d| d.category).collect();
        assert_eq!(
            found,
            vec![
                LeanErrorCategory::MemoryLimit,
                LeanErrorCategory::Timeout,
                LeanErrorCategory::UnsolvedGoals,
                LeanErrorCategory::UnknownIdentifier,
                LeanErrorCategory::TypeMismatch,
            ]
        );
        // At most three evidence lines per category, deduplicated by category.
        let mismatch = diagnostics
            .iter()
            .find(|d| d.category == LeanErrorCategory::TypeMismatch)
            .unwrap();
        assert_eq!(mismatch.evidence.len(), 2);
    }

    #[test]
    fn inspects_stdout_too_and_ignores_unrelated_output() {
        assert_eq!(
            categories("", "error: unknown identifier 'from_stdout'"),
            vec![LeanErrorCategory::UnknownIdentifier]
        );
        assert!(diagnose_lean_error("all good", "no errors here").is_empty());
        assert!(diagnose_lean_error("", "").is_empty());
    }

    #[test]
    fn evidence_is_trimmed_truncated_and_unicode_safe() {
        let long = format!("error: unknown identifier '{}'", "é".repeat(400));
        let diagnostics = diagnose_lean_error(&long, "");
        let evidence = &diagnostics[0].evidence[0];
        assert!(evidence.starts_with("error: unknown identifier"));
        assert!(evidence.ends_with('…'));
        assert!(evidence.chars().count() <= MAX_EVIDENCE_CHARS + 1);
        // Truncation never splits a multi-byte character.
        assert!(evidence.is_char_boundary(evidence.len()));
    }

    #[test]
    fn categories_have_stable_wire_names_and_hints() {
        for category in [
            LeanErrorCategory::MissingImport,
            LeanErrorCategory::TypeMismatch,
            LeanErrorCategory::UnsolvedGoals,
            LeanErrorCategory::UnknownIdentifier,
            LeanErrorCategory::TacticFailed,
            LeanErrorCategory::Timeout,
            LeanErrorCategory::SecurityRejected,
            LeanErrorCategory::MemoryLimit,
        ] {
            assert_eq!(category.to_string(), category.as_str());
            assert!(!category.summary().is_empty());
            assert!(!category.hint().is_empty());
        }
        assert_eq!(LeanErrorCategory::MissingImport.as_str(), "missing_import");
        assert_eq!(LeanErrorCategory::MemoryLimit.as_str(), "memory_limit");
    }
}
