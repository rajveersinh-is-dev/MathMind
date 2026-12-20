//! End-to-end verification tests against the real Lean 4 workspace.
//!
//! The Lean-dependent tests skip themselves (with a printed note) when no Lean
//! executable is on `PATH`, mirroring the Python suite's `pytest.skip`.

use std::path::{Path, PathBuf};

use mathmind_core::schemas::LeanVerifyRequest;
use mathmind_lean::{
    CancellationToken, LeanConfig, LeanError, LeanErrorCategory, LeanToolchain, VerifiedArtifact,
    diagnose_lean_error, verify_lean_code, verify_lean_code_with_cancellation,
};

fn diagnosed_categories(stderr: &str, stdout: &str) -> Vec<LeanErrorCategory> {
    diagnose_lean_error(stderr, stdout)
        .into_iter()
        .map(|diagnostic| diagnostic.category)
        .collect()
}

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
        // Each audit runs several Lean processes; the maximum allowed
        // timeout keeps them robust under a loaded shared workspace.
        timeout_s: 120.0,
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
    // The kernel probe ran and the kernel trust flags were used.
    assert_eq!(
        artifact
            .environment
            .get("kernel_probe")
            .map(ToString::to_string),
        Some("true".to_owned())
    );
    let trust_flags = artifact
        .environment
        .get("lean_kernel_trust_flags")
        .map(ToString::to_string)
        .unwrap_or_default();
    assert!(trust_flags.contains("-t 0"), "{trust_flags}");
    // The memory cap is recorded in the environment snapshot.
    assert_eq!(
        artifact
            .environment
            .get("lean_max_memory_mb")
            .map(ToString::to_string),
        Some("2048".to_owned())
    );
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
fn real_lean_rejects_formatter_and_parenthesizer_attribute_spoofs() {
    require_lean!();
    // A formatter/parenthesizer attribute would let the source repaint its own
    // elaborated signature, spoofing the statement audit. The strict
    // attribute allowlist rejects every one of them.
    let src = "@[combinator_formatter Foo.bar] def fmt : Nat := 0\n\
               @[category_parenthesizer Foo.bar] def par : Nat := 0\n\
               @[app_unexpander Foo.bar] def unexp : Nat := 0\n\
               theorem attr_spoof : True := trivial\n";
    let artifact = verify_lean_code(&request(src, "attr_spoof", "True"), &config()).unwrap();
    assert!(!artifact.verified);
    for expected in [
        "attribute:combinator_formatter",
        "attribute:category_parenthesizer",
        "attribute:app_unexpander",
    ] {
        assert!(
            artifact.forbidden_constructs.iter().any(|f| f == expected),
            "missing {expected}: {:?}",
            artifact.forbidden_constructs
        );
    }
}

#[test]
fn real_lean_rejects_native_evaluation_escapes() {
    require_lean!();
    for (expected_tag, source, name, statement) in [
        (
            "decide +native",
            "theorem native_escape : 1 + 1 = 2 := by decide +native\n",
            "native_escape",
            "1 + 1 = 2",
        ),
        (
            "bv_decide",
            "theorem bv_escape : 1 + 1 = 2 := by bv_decide\n",
            "bv_escape",
            "1 + 1 = 2",
        ),
        (
            "native := true",
            "def opts := (native := true)\ntheorem native_option : 1 = 1 := rfl\n",
            "native_option",
            "1 = 1",
        ),
    ] {
        let artifact = verify_lean_code(&request(source, name, statement), &config()).unwrap();
        assert!(!artifact.verified, "{name} must not verify");
        assert!(
            artifact
                .forbidden_constructs
                .iter()
                .any(|f| f == expected_tag),
            "{name}: missing {expected_tag} in {:?}",
            artifact.forbidden_constructs
        );
    }
}

#[test]
fn real_lean_string_literal_whitespace_is_not_collapsed() {
    require_lean!();
    // `"a  b"` and `"a b"` are distinct string literals; normalization must
    // never make them compare equal.
    let mismatch = verify_lean_code(
        &request(
            "theorem string_diff : \"a b\" = \"a b\" := rfl\n",
            "string_diff",
            "\"a  b\" = \"a b\"",
        ),
        &config(),
    )
    .unwrap();
    assert_eq!(mismatch.exit_code, 0, "stderr={}", mismatch.stderr);
    assert!(!mismatch.statement_matched);
    assert!(!mismatch.verified);

    // The honest claim with the exact literal still verifies.
    let honest = verify_lean_code(
        &request(
            "theorem string_same : \"a b\" = \"a b\" := rfl\n",
            "string_same",
            "\"a b\" = \"a b\"",
        ),
        &config(),
    )
    .unwrap();
    assert!(
        honest.verified,
        "stdout={}\nstderr={}",
        honest.stdout, honest.stderr
    );
}

#[test]
fn real_lean_accepts_safe_mathlib_data_theorem() {
    require_lean!();
    if !config().mathlib_available() {
        eprintln!("skipping: Mathlib is not available in the Lean workspace");
        return;
    }
    let src = "import Mathlib.Data.Nat.Basic\n\
               theorem mathlib_nat_zero (n : Nat) : n + 0 = n := Nat.add_zero n\n";
    // Mathlib imports are heavier; the shared helper already allows the full
    // request timeout budget.
    let artifact = verify_lean_code(
        &request(src, "mathlib_nat_zero", "forall (n : Nat), n + 0 = n"),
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
fn real_lean_coercion_cannot_bridge_a_statement_mismatch() {
    require_lean!();
    // The source declares a coercion from its theorem's type to the claimed
    // one. The statement prints differ, and the kernel binding probe checks
    // the bare theorem constant - a coercion wrapper is rejected.
    let src = "instance : Coe True (1 = 1) := ⟨fun _ => rfl⟩\n\
               theorem coe_thm : True := trivial\n";
    let artifact = verify_lean_code(&request(src, "coe_thm", "1 = 1"), &config()).unwrap();
    assert_eq!(artifact.exit_code, 0, "stderr={}", artifact.stderr);
    assert!(!artifact.statement_matched);
    assert!(!artifact.verified);
}

/// W22-L-01: `#eval` immediately after a token is a real Lean command
/// (`1#eval ...` and `x#eval ...` both execute). The verifier must reject the
/// source in Stage 1 and must never let the payload write its marker file.
#[test]
fn real_lean_rejects_adjacent_hash_eval_without_writing_marker() {
    require_lean!();
    for prefix in ["def x := 1", "def x := 1\ndef y := x"] {
        let marker = std::env::temp_dir().join(format!(
            "mathmind_w22_l01_marker_{}_{}.txt",
            std::process::id(),
            mathmind_lean::token::random_token()
        ));
        let _ = std::fs::remove_file(&marker);
        let marker_lean = marker.display().to_string().replace('\\', "/");
        let source = format!(
            "{prefix}#eval IO.FS.writeFile \"{marker_lean}\" \"ARBITRARY_WRITE\"\n\
             theorem w22_write : True := trivial\n"
        );
        let artifact = verify_lean_code(&request(&source, "w22_write", "True"), &config()).unwrap();
        assert!(!artifact.verified, "adjacent #eval must not verify");
        assert!(
            artifact
                .forbidden_constructs
                .iter()
                .any(|f| f == "#" || f == "#eval"),
            "missing hash rejection in {:?}",
            artifact.forbidden_constructs
        );
        assert!(
            !marker.exists(),
            "the #eval payload wrote {marker:?}; arbitrary code executed"
        );
    }
}

/// W22-L-02: the shipped default workspace is relative; it must work without
/// an absolute-path environment override.
#[test]
fn real_lean_relative_workspace_path_verifies() {
    require_lean!();
    // cargo runs test binaries with the crate directory as cwd:
    // rust/crates/mathmind-lean/../../../lean_workspace is the repo workspace.
    let relative = PathBuf::from("../../../lean_workspace");
    assert!(
        relative.is_dir(),
        "expected the Lean workspace at {relative:?} relative to {:?}",
        std::env::current_dir().unwrap_or_default()
    );
    let artifact = verify_lean_code(
        &request(
            "theorem relative_ws : True := trivial\n",
            "relative_ws",
            "True",
        ),
        &LeanConfig::new(relative),
    )
    .unwrap();
    assert_eq!(artifact.exit_code, 0, "stderr={}", artifact.stderr);
    assert!(
        artifact.verified,
        "stdout={}\nstderr={}",
        artifact.stdout, artifact.stderr
    );
}

/// The expanded allowlist prefixes must really exist in the vendored Mathlib
/// checkout, so allowing them cannot point at non-existent modules.
#[test]
fn expanded_mathlib_allowlist_modules_exist() {
    if !config().mathlib_available() {
        eprintln!("skipping: Mathlib is not available in the Lean workspace");
        return;
    }
    let mathlib = workspace().join(".lake").join("packages").join("mathlib");
    for prefix in [
        "Mathlib.Combinatorics",
        "Mathlib.LinearAlgebra",
        "Mathlib.Topology",
        "Mathlib.Order",
    ] {
        let module_dir = mathlib.join(prefix.replace('.', "/"));
        assert!(
            module_dir.is_dir(),
            "allowlisted {prefix} is missing from {:?}",
            mathlib
        );
        assert!(mathmind_lean::scanner::is_allowed_import(prefix, true));
        // The allowlist still requires Mathlib to be available.
        assert!(!mathmind_lean::scanner::is_allowed_import(prefix, false));
    }
}

/// W22-L-03: `LeanConfig::max_memory_mb` reaches Lean as `-M`, so a cap far
/// below Mathlib's import footprint makes the run fail instead of exhausting
/// the host, and the failure is diagnosed as `memory_limit`.
#[test]
fn real_lean_memory_cap_is_enforced_and_diagnosed() {
    require_lean!();
    if !config().mathlib_available() {
        eprintln!("skipping: Mathlib is not available in the Lean workspace");
        return;
    }
    let mut config = config();
    // Mathlib's baseline import footprint is hundreds of MiB.
    config.max_memory_mb = 256;
    let artifact = verify_lean_code(
        &request(
            "import Mathlib.Data.Nat.Basic\ntheorem memory_capped : True := trivial\n",
            "memory_capped",
            "True",
        ),
        &config,
    )
    .unwrap();
    assert!(!artifact.verified);
    let categories = diagnosed_categories(&artifact.stderr, &artifact.stdout);
    assert!(
        categories.contains(&LeanErrorCategory::MemoryLimit),
        "categories={categories:?}\nstderr={}\nstdout={}",
        artifact.stderr,
        artifact.stdout
    );
}

#[test]
fn real_lean_diagnoses_type_mismatch() {
    require_lean!();
    let artifact = verify_lean_code(
        &request("theorem bad_type : 1 = 2 := rfl\n", "bad_type", "1 = 2"),
        &config(),
    )
    .unwrap();
    assert_ne!(artifact.exit_code, 0);
    assert!(!artifact.verified);
    let categories = diagnosed_categories(&artifact.stderr, &artifact.stdout);
    assert!(
        categories.contains(&LeanErrorCategory::TypeMismatch),
        "categories={categories:?}\nstderr={}\nstdout={}",
        artifact.stderr,
        artifact.stdout
    );
}

#[test]
fn real_lean_diagnoses_unsolved_goals() {
    require_lean!();
    let artifact = verify_lean_code(
        &request(
            "theorem unfinished : 1 = 2 := by\n  skip\n",
            "unfinished",
            "1 = 2",
        ),
        &config(),
    )
    .unwrap();
    assert_ne!(artifact.exit_code, 0);
    assert!(!artifact.verified);
    let categories = diagnosed_categories(&artifact.stderr, &artifact.stdout);
    assert!(
        categories.contains(&LeanErrorCategory::UnsolvedGoals),
        "categories={categories:?}\nstderr={}\nstdout={}",
        artifact.stderr,
        artifact.stdout
    );
}

/// A Stage-1 rejection is a security failure and must be diagnosed as such.
#[test]
fn security_rejection_is_diagnosed() {
    let artifact = verify_lean_code(
        &request(
            "theorem rejected : True := by\n  sorry\n",
            "rejected",
            "True",
        ),
        &config(),
    )
    .unwrap();
    assert!(!artifact.verified);
    assert!(artifact.has_sorry);
    let categories = diagnosed_categories(&artifact.stderr, &artifact.stdout);
    assert!(
        categories.contains(&LeanErrorCategory::SecurityRejected),
        "categories={categories:?}\nstderr={}",
        artifact.stderr
    );
}

/// The sealed wrapper is only produced by a passing audit; the DTO views
/// round-trip and a rejected audit yields `None`.
#[test]
fn real_lean_seals_only_verified_artifacts() {
    require_lean!();
    let sealed = VerifiedArtifact::verify(
        &request(
            "theorem sealed_true : True := trivial\n",
            "sealed_true",
            "True",
        ),
        &config(),
    )
    .unwrap()
    .expect("a passing audit must seal");
    assert!(sealed.as_dto().verified);
    let dto = sealed.as_dto().clone();
    assert_eq!(sealed.into_dto(), dto);

    let rejected = VerifiedArtifact::verify(
        &request(
            "theorem sealed_true : True := trivial\n",
            "sealed_true",
            "1 = 1",
        ),
        &config(),
    )
    .unwrap();
    assert!(rejected.is_none(), "a mismatched statement must not seal");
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
