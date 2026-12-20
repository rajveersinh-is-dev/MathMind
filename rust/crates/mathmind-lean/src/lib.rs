//! MathMind Lean verification backend.
//!
//! A Rust port of `backend/mathmind/verification/lean_backend.py`:
//!
//! - [`scanner`]: Stage-1 comment/raw-string/guillemet-aware lexical audit with a
//!   forbidden-construct deny-list, a strict attribute allowlist and a safe
//!   import allowlist.
//! - [`statement`]: statement normalization plus parsing of Lean's `#check` and
//!   `#print axioms` output.
//! - [`process`]: bounded-concurrency Lean process execution with a timeout, an
//!   output cap, process-tree termination and Windows-safe temp-file cleanup.
//! - [`verify`]: the 4-stage audit that produces a
//!   [`mathmind_core::schemas::VerificationArtifactDTO`], plus the sealed
//!   [`verify::VerifiedArtifact`] wrapper for artifacts that passed it.
//! - [`diagnostics`]: structured repair hints derived from Lean output.
//!
//! Submitted Lean source is untrusted code, not data. Nothing in this crate
//! treats it as safe to interpolate before [`scanner::scan_forbidden_constructs`]
//! has accepted it and before the theorem name has been validated by
//! [`scanner::validate_theorem_name`].

pub mod diagnostics;
pub mod process;
pub mod scanner;
pub mod statement;
pub mod token;
pub mod verify;

pub use diagnostics::{LeanDiagnostic, LeanErrorCategory, diagnose_lean_error};
pub use process::{
    CancellationToken, DEFAULT_MAX_CONCURRENT_LEAN, DEFAULT_MAX_MEMORY_MB,
    DEFAULT_MAX_OUTPUT_BYTES, LEAN_KERNEL_TRUST_FLAGS, LeanError, LeanRunOutput, LeanSlot,
    LeanToolchain, MAX_CONCURRENT_LEAN_ENV, Semaphore, acquire_lean_slot, default_max_output_bytes,
    max_concurrent_lean_runs, remove_temporary_files, resolve_executable, run_lean_process,
    run_lean_process_with_memory_limit, unix_memory_limited_command,
};
pub use scanner::{
    ALLOWED_ATTRIBUTES, ALLOWED_IMPORT_ROOTS, ALLOWED_MATHLIB_MODULE_PREFIXES,
    ALLOWED_STANDARD_AXIOMS, FORBIDDEN_DOTTED_IDENTIFIERS, FORBIDDEN_KEYWORDS, ScanResult,
    declared_names, extract_import_modules, is_allowed_import, mask_lean_literals,
    scan_forbidden_constructs, scan_forbidden_constructs_with_mathlib, strip_lean_comments,
    validate_theorem_name,
};
pub use statement::{
    audit_output_tail, axioms_output_segment, normalize_lean_statement, parse_axioms_output,
    parse_check_signature, parse_check_signatures, parse_expected_signature, parse_printed_term,
};
pub use verify::{
    LEAN_WORKSPACE_ENV, LeanConfig, VerifiedArtifact, env_workspace_has_mathlib, verify_lean_code,
    verify_lean_code_with_cancellation,
};
