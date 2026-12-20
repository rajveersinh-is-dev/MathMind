//! End-to-end verification tests against the real Lean 4 workspace.
//!
//! The Lean-dependent tests skip themselves (with a printed note) when no Lean
//! executable is on `PATH`, mirroring the Python suite's `pytest.skip`.

use std::path::{Path, PathBuf};

use mathmind_core::schemas::LeanVerifyRequest;
use mathmind_lean::{
    CancellationToken, LeanConfig, LeanError, LeanToolchain, verify_lean_code,
    verify_lean_code_with_cancellation,
};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../lean_workspace")
}

fn lean_available() -> bool {
    LeanToolchain::resolve(None, None).is_available()
}

fn config() -> LeanConfig {
    LeanConfig::new(workspace())
}

fn request(source: &str, name: &str, expected: &str) -> LeanVerifyRequest {
    LeanVerifyRequest {
        lean_source: source.to_owned(),
        theorem_name: name.to_owned(),
        expected_statement: expected.to_owned(),
        knowledge_item_id: None,
        timeout_s: 60.0,
    }
}

macro_rules! require_lean {
    () => {
        if !lean_available() {
            eprintln!("skipping: Lean 4 executable not installed on host");
            return;
        }
    };
}

#[test]
fn real_lean_valid_nat_theorem_passes_all_four_stages() {
    require_lean!();
    let src =
        "theorem test_nat_add_comm (a b : Nat) : a + b = b + a := by\n  exact Nat.add_comm a b\n";
    let artifact = verify_lean_code(
        &request(
            src,
            "test_nat_add_comm",
            "forall (a b : Nat), a + b = b + a",
        ),
        &config(),
    )
    .unwrap();
    assert_eq!(
        artifact.exit_code, 0,
        "stdout={}\nstderr={}",
        artifact.stdout, artifact.stderr
    );
    assert!(!artifact.has_sorry);
    assert!(artifact.forbidden_constructs.is_empty());
    assert!(
        artifact.unintended_axioms.is_empty(),
        "{:?}",
        artifact.axioms_used
    );
    assert!(artifact.statement_matched, "stdout={}", artifact.stdout);
    assert!(artifact.verified);
    assert!(artifact.id.starts_with("va_"));
    assert_eq!(artifact.backend, "lean4");
}

#[test]
fn real_lean_rejects_sorry_and_custom_axiom() {
    require_lean!();
    let sorry = verify_lean_code(
        &request(
            "theorem bad_sorry (n : Nat) : n + 1 = n := by\n  sorry\n",
            "bad_sorry",
            "forall (n : Nat), n + 1 = n",
        ),
        &config(),
    )
    .unwrap();
    assert!(!sorry.verified);
    assert!(sorry.has_sorry);
    assert!(sorry.forbidden_constructs.iter().any(|f| f == "sorry"));

    let axiom = verify_lean_code(
        &request(
            "axiom custom_false : 1 = 2\ntheorem bad_ax : 1 = 2 := custom_false\n",
            "bad_ax",
            "1 = 2",
        ),
        &config(),
    )
    .unwrap();
    assert!(!axiom.verified);
    assert!(axiom.forbidden_constructs.iter().any(|f| f == "axiom"));
}

#[test]
fn real_lean_statement_mismatch_and_trivial_true() {
    require_lean!();
    let mismatch = verify_lean_code(
        &request(
            "theorem actual_rfl (n : Nat) : n = n := rfl\n",
            "actual_rfl",
            "forall (n : Nat), n + 1 = n",
        ),
        &config(),
    )
    .unwrap();
    assert_eq!(mismatch.exit_code, 0);
    assert!(!mismatch.statement_matched);
    assert!(!mismatch.verified);

    // C4T-02: a genuine `True` theorem is accepted only against the literal
    // claim `True`; the same proof can never certify a substantive statement.
    let true_artifact = verify_lean_code(
        &request(
            "theorem trivial_claim : True := trivial\n",
            "trivial_claim",
            "True",
        ),
        &config(),
    )
    .unwrap();
    assert_eq!(true_artifact.exit_code, 0);
    assert!(
        true_artifact.statement_matched,
        "stdout={}",
        true_artifact.stdout
    );
    assert!(true_artifact.verified);

    let spoofed = verify_lean_code(
        &request(
            "theorem trivial_claim : True := trivial\n",
            "trivial_claim",
            "1 = 1",
        ),
        &config(),
    )
    .unwrap();
    assert_eq!(spoofed.exit_code, 0);
    assert!(!spoofed.statement_matched);
    assert!(!spoofed.verified);
}

#[test]
fn real_lean_implicit_argument_spoof_does_not_verify() {
    require_lean!();
    // C3T-01: `(0 : Fin 1) = 1` is true (1 = 0 in Fin 1) but must never
    // certify the false Nat claim `0 = 1`.
    let spoof = verify_lean_code(
        &request(
            "theorem fin_spoof : (0 : Fin 1) = 1 := rfl\n",
            "fin_spoof",
            "0 = 1",
        ),
        &config(),
    )
    .unwrap();
    assert_eq!(spoof.exit_code, 0);
    assert!(!spoof.statement_matched, "stdout={}", spoof.stdout);
    assert!(!spoof.verified);

    let honest = verify_lean_code(
        &request(
            "theorem fin_honest : (0 : Fin 1) = 1 := rfl\n",
            "fin_honest",
            "(0 : Fin 1) = 1",
        ),
        &config(),
    )
    .unwrap();
    assert_eq!(honest.exit_code, 0);
    assert!(honest.statement_matched, "stdout={}", honest.stdout);
    assert!(honest.verified);
}

#[test]
fn real_lean_rejects_imported_declaration_via_provenance_probe() {
    require_lean!();
    // `Nat.add_comm` already exists in the imported environment, so even
    // though the source redeclares it, the Lean-authoritative probe rejects it.
    let src = "import Init.Data.Nat.Basic\nnamespace Nat\ntheorem add_comm (n m : Nat) : n + m = m + n := Nat.add_comm n m\nend Nat\n";
    let artifact = verify_lean_code(
        &request(src, "Nat.add_comm", "forall (n m : Nat), n + m = m + n"),
        &config(),
    )
    .unwrap();
    assert!(!artifact.verified);
    assert!(
        artifact
            .stderr
            .contains("not declared in the submitted lean_source"),
        "{}",
        artifact.stderr
    );
}

#[test]
fn real_lean_accepts_mathmindlean_import() {
    require_lean!();
    let src = "import MathMindLean\ntheorem uses_lib (n : Nat) : n + 0 = n := MathMindLean.add_zero_right n\n";
    let artifact = verify_lean_code(
        &request(src, "uses_lib", "forall (n : Nat), n + 0 = n"),
        &config(),
    )
    .unwrap();
    assert_eq!(artifact.exit_code, 0, "stderr={}", artifact.stderr);
    assert!(
        artifact.verified,
        "stdout={}\nstderr={}",
        artifact.stdout, artifact.stderr
    );
}

#[test]
fn real_lean_source_defined_alias_cannot_certify_ambiguous_claim() {
    require_lean!();
    // C4T-01: `RH` only resolves inside the source; the expected statement
    // cannot elaborate in the clean imports-only context, so the notation
    // fallback must not accept it.
    let src = "def RH : Prop := True\ntheorem alias_thm : RH := trivial\n";
    let artifact = verify_lean_code(&request(src, "alias_thm", "RH"), &config()).unwrap();
    assert_eq!(artifact.exit_code, 0, "stderr={}", artifact.stderr);
    assert!(!artifact.statement_matched, "stdout={}", artifact.stdout);
    assert!(!artifact.verified);
}

#[test]
fn cancellation_before_start_returns_error() {
    let token = CancellationToken::new();
    token.cancel_with_reason("stop now");
    let result = verify_lean_code_with_cancellation(
        &request("theorem t : True := trivial\n", "t", "True"),
        &config(),
        Some(&token),
    );
    match result {
        Err(LeanError::Cancelled(reason)) => assert_eq!(reason, "stop now"),
        other => panic!("expected cancellation, got {other:?}"),
    }
}
