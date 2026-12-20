//! The 4-stage Lean audit, producing a `VerificationArtifactDTO`.
//!
//! Stages (mirroring `verify_lean_code` in
//! `backend/mathmind/verification/lean_backend.py`):
//!
//! 1. lexical audit of the submitted source ([`crate::scanner`]);
//! 2. Lean-authoritative provenance probe plus an isolated audit file;
//! 3. sentinel-isolated `#print axioms` audit with the exact theorem name;
//! 4. statement comparison against a clean-context elaboration of the expected
//!    statement (`pp.explicit`/`pp.universes`/`pp.proofs` on, notation off),
//!    backed by a kernel-level binding probe: the expected statement is
//!    elaborated before the source and the theorem must inhabit it with the
//!    bare theorem constant as proof term (no coercion wrapper).

use std::path::{Path, PathBuf};
use std::time::Duration;

use mathmind_core::schemas::{JsonMap, LeanVerifyRequest, VerificationArtifactDTO};
use serde_json::Value;

use crate::process::{
    CancellationToken, DEFAULT_MAX_MEMORY_MB, LEAN_KERNEL_TRUST_FLAGS, LeanError, LeanToolchain,
    acquire_lean_slot, max_concurrent_lean_runs, remove_temporary_files,
    run_lean_process_with_memory_limit,
};
use crate::scanner::{
    ALLOWED_STANDARD_AXIOMS, ScanResult, declared_names, extract_import_modules,
    scan_forbidden_constructs_with_mathlib, strip_lean_comments, validate_theorem_name,
};
use crate::statement::{
    audit_output_tail, axioms_output_segment, normalize_lean_statement, parse_axioms_output,
    parse_check_signatures, parse_expected_signature, rewrite_binder_header,
};
use crate::token::{random_token, utc_now_iso};

/// Environment variable naming the Lean workspace for scanner probes.
pub const LEAN_WORKSPACE_ENV: &str = "MATHMIND_LEAN_WORKSPACE";

/// Backend configuration for one or more verification runs.
#[derive(Debug, Clone)]
pub struct LeanConfig {
    /// Lean workspace containing `lakefile.toml` and `.lake`.
    pub lean_workspace: PathBuf,
    /// Explicit `lean` executable, overriding `PATH`.
    pub lean_executable: Option<PathBuf>,
    /// Explicit `lake` executable, overriding `PATH`.
    pub lake_executable: Option<PathBuf>,
    /// Cap on captured Lean output bytes.
    pub max_output_bytes: usize,
    /// Memory cap per Lean process in MiB (default 2048).
    ///
    /// Passed to Lean as its native `-M` flag and, on Unix, additionally
    /// enforced as a hard `ulimit -v` address-space backstop.
    pub max_memory_mb: u64,
}

impl LeanConfig {
    /// Configuration for `lean_workspace` with default limits.
    #[must_use]
    pub fn new(lean_workspace: impl Into<PathBuf>) -> Self {
        Self {
            lean_workspace: lean_workspace.into(),
            lean_executable: None,
            lake_executable: None,
            max_output_bytes: crate::process::default_max_output_bytes(),
            max_memory_mb: DEFAULT_MAX_MEMORY_MB,
        }
    }

    /// Configuration from `MATHMIND_LEAN_WORKSPACE` (required) and optional
    /// `MATHMIND_LEAN` / `MATHMIND_LAKE` executable overrides.
    pub fn from_env() -> Result<Self, LeanError> {
        let workspace = std::env::var_os(LEAN_WORKSPACE_ENV)
            .ok_or_else(|| LeanError::Workspace(format!("{LEAN_WORKSPACE_ENV} is not set")))?;
        let mut config = Self::new(PathBuf::from(workspace));
        config.lean_executable = std::env::var_os("MATHMIND_LEAN").map(PathBuf::from);
        config.lake_executable = std::env::var_os("MATHMIND_LAKE").map(PathBuf::from);
        Ok(config)
    }

    /// Honest Mathlib probe for an explicit workspace path: the workspace must
    /// really contain a cached `.lake/packages/mathlib`.
    #[must_use]
    pub fn mathlib_available_in(workspace: &Path) -> bool {
        workspace
            .join(".lake")
            .join("packages")
            .join("mathlib")
            .is_dir()
    }

    /// Honest Mathlib probe for this configuration's workspace.
    ///
    /// The configured path is made absolute first so a relative workspace is
    /// resolved against the current directory exactly once, independently of
    /// any later `current_dir` change for a child process (W22-L-02).
    #[must_use]
    pub fn mathlib_available(&self) -> bool {
        let workspace = std::path::absolute(&self.lean_workspace)
            .unwrap_or_else(|_| self.lean_workspace.clone());
        Self::mathlib_available_in(&workspace)
    }

    fn environment_snapshot(&self) -> JsonMap {
        let mut map = JsonMap::new();
        map.insert(
            "platform".to_owned(),
            Value::String(format!(
                "{}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            )),
        );
        map.insert(
            "lean_workspace".to_owned(),
            Value::String(self.lean_workspace.display().to_string()),
        );
        map.insert(
            "mathlib_available".to_owned(),
            Value::Bool(self.mathlib_available()),
        );
        map.insert("sandboxed".to_owned(), Value::Bool(false));
        map.insert(
            "max_concurrent_lean".to_owned(),
            Value::from(max_concurrent_lean_runs() as u64),
        );
        map.insert(
            "lean_max_memory_mb".to_owned(),
            Value::from(self.max_memory_mb),
        );
        map.insert(
            "lean_backend".to_owned(),
            Value::String("rust-mathmind-lean".to_owned()),
        );
        map
    }
}

/// Mathlib availability for the workspace named by the environment.
///
/// Used only by the environment-based scanner convenience functions; an
/// unset/unreadable workspace honestly reports `false`.
#[must_use]
pub fn env_workspace_has_mathlib() -> bool {
    let workspace = std::env::var_os(LEAN_WORKSPACE_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../lean_workspace"));
    workspace
        .join(".lake")
        .join("packages")
        .join("mathlib")
        .is_dir()
}

fn artifact_id() -> String {
    format!("va_{}", &random_token()[..16])
}

fn timeout_duration(timeout_s: f64) -> Duration {
    Duration::try_from_secs_f64(timeout_s).unwrap_or(Duration::from_secs(30))
}

fn reject(
    request: &LeanVerifyRequest,
    config: &LeanConfig,
    theorem_name: &str,
    expected_statement: &str,
    stderr: impl Into<String>,
) -> VerificationArtifactDTO {
    VerificationArtifactDTO {
        id: artifact_id(),
        knowledge_item_id: request.knowledge_item_id.clone(),
        backend: "lean4".to_owned(),
        theorem_name: theorem_name.to_owned(),
        expected_statement: expected_statement.to_owned(),
        exit_code: 1,
        stdout: String::new(),
        stderr: stderr.into(),
        has_sorry: false,
        forbidden_constructs: Vec::new(),
        axioms_used: Vec::new(),
        unintended_axioms: Vec::new(),
        statement_matched: false,
        verified: false,
        environment: config.environment_snapshot(),
        created_at: utc_now_iso(),
    }
}

/// Per-run temp files under `<workspace>/.tmp_checks`, deleted on drop.
///
/// Deletion retries past the Windows sharing violations that a just-killed
/// Lean child can cause, so files are never silently leaked.
struct TempFiles {
    paths: Vec<PathBuf>,
}

impl TempFiles {
    fn track(&mut self, path: PathBuf) -> PathBuf {
        self.paths.push(path.clone());
        path
    }
}

impl Drop for TempFiles {
    fn drop(&mut self) {
        remove_temporary_files(&self.paths);
    }
}

/// The audit epilogue appended to the submitted source.
fn audit_source(
    lean_source: &str,
    theorem_name: &str,
    marker: &str,
    axioms_begin: &str,
    axioms_end: &str,
) -> String {
    format!(
        "{}\n\nsection\n\
         set_option pp.all false\n\
         set_option pp.universes true\n\
         set_option pp.explicit true\n\
         set_option pp.proofs true\n\
         set_option pp.beta false\n\
         set_option pp.coercions true\n\
         set_option pp.fullNames true\n\
         #check (\"{marker}\" : _root_.String)\n\
         #check (\"{axioms_begin}\" : _root_.String)\n\
         #print axioms _root_.{theorem_name}\n\
         #check (\"{axioms_end}\" : _root_.String)\n\
         set_option pp.notation false in\n\
         #check @_root_.{theorem_name}\n\
         set_option pp.notation true in\n\
         #check @_root_.{theorem_name}\n\
         end\n",
        lean_source.trim_end()
    )
}

/// Build a Lean file that prints `expected_term` in a clean notation context.
///
/// Only the source's imports are used - never the source itself - so a
/// source-declared notation or unexpander cannot influence how the expected
/// statement is read or printed.
fn clean_statement_check_source(
    import_modules: &[String],
    expected_term: &str,
    marker: &str,
) -> String {
    let mut lines: Vec<String> = import_modules
        .iter()
        .map(|module| format!("import {module}"))
        .collect();
    lines.extend([
        "section".to_owned(),
        "set_option pp.all false".to_owned(),
        // Explicit/universes/proofs stay ON: with them off, distinct
        // propositions can print identically (e.g. `(0 : Fin 1) = 1` and
        // `0 = 1` both print as `Eq 0 1`), making textual comparison
        // spoofable. Notation stays OFF so source-declared notation cannot
        // repaint the expected statement.
        "set_option pp.universes true".to_owned(),
        "set_option pp.explicit true".to_owned(),
        "set_option pp.proofs true".to_owned(),
        "set_option pp.beta false".to_owned(),
        "set_option pp.notation false".to_owned(),
        "set_option pp.coercions true".to_owned(),
        "set_option pp.fullNames true".to_owned(),
        format!("#check (\"{marker}\" : _root_.String)"),
        format!("#check ({expected_term})"),
        "end".to_owned(),
    ]);
    lines.join("\n") + "\n"
}

/// `expected_statement` as an embeddable Lean term, or `None` when unsafe.
///
/// Newlines and `#` (which can start a new command such as `#eval`) are
/// rejected, as is any construct already rejected in submitted sources.
fn expected_term_for_clean_check(
    expected_statement: &str,
    mathlib_available: bool,
) -> Option<String> {
    let term = rewrite_binder_header(expected_statement);
    if term.is_empty() || term.contains(['\n', '\r', '#']) {
        return None;
    }
    let scan = scan_forbidden_constructs_with_mathlib(&term, mathlib_available);
    if !scan.forbidden.is_empty() {
        return None;
    }
    Some(term)
}

/// Whether a clean-context signature can be embedded verbatim as Lean syntax.
///
/// The signature is produced by Lean's pretty-printer, but it is still treated
/// as untrusted text: it must be a single line without a command separator
/// (`#`) and without comment markers outside string literals.
fn embeddable_expected_signature(signature: &str) -> bool {
    !signature.is_empty()
        && !signature.contains(['\n', '\r', '#'])
        && strip_lean_comments(signature) == signature
}

/// Random expected-statement and kernel-probe declaration names.
fn kernel_probe_names() -> (String, String) {
    let token = random_token();
    (
        format!("_mathmind_expected_{}", &token[..16]),
        format!("_mathmind_kernel_probe_{}", &token[16..]),
    )
}

/// Drop the leading `import` block from `source`.
///
/// The kernel-probe file re-emits the imports itself (they must precede the
/// expected-statement definition), so the embedded source must not repeat
/// them. The analysis runs on the comment-free text, whose line numbering
/// matches the original, so comments between imports are dropped with them.
fn strip_import_block(source: &str) -> String {
    let stripped = strip_lean_comments(source);
    let analysed: Vec<&str> = stripped.lines().collect();
    let original: Vec<&str> = source.lines().collect();
    let mut index = 0;
    let mut in_import = false;
    while index < analysed.len() {
        let trimmed = analysed[index].trim();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if in_import && is_module_name_line(trimmed) {
            index += 1;
            continue;
        }
        in_import = false;
        if trimmed == "import" {
            in_import = true;
            index += 1;
            continue;
        }
        if trimmed
            .strip_prefix("import")
            .is_some_and(|rest| rest.starts_with([' ', '\t']))
        {
            index += 1;
            continue;
        }
        break;
    }
    original[index.min(original.len())..].join("\n")
}

/// Whether `line` consists of dotted Lean module-name segments only.
fn is_module_name_line(line: &str) -> bool {
    !line.is_empty()
        && line
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\'' | '.'))
        && line
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
}

/// Build the kernel-level binding probe file.
///
/// The expected statement (already validated in a clean, imports-only
/// context) is elaborated *before* the submitted source into a definition, so
/// no source-declared name, `open` or namespace can change its meaning. The
/// submitted theorem must then inhabit that exact definition, and `#print`
/// must show the proof term is the bare theorem constant - a coercion wrapper
/// inserted by a source-declared instance is visible and rejected.
fn kernel_probe_source(
    import_modules: &[String],
    lean_source: &str,
    theorem_name: &str,
    expected_signature: &str,
    expected_name: &str,
    probe_name: &str,
) -> String {
    let mut lines: Vec<String> = import_modules
        .iter()
        .map(|module| format!("import {module}"))
        .collect();
    lines.push(format!(
        "def _root_.{expected_name} : Prop := ({expected_signature})"
    ));
    lines.push(String::new());
    lines.push(strip_import_block(lean_source).trim_end().to_owned());
    lines.push(String::new());
    lines.push(format!(
        "theorem _root_.{probe_name} : _root_.{expected_name} := @_root_.{theorem_name}"
    ));
    lines.push("set_option pp.fullNames true in".to_owned());
    lines.push(format!("#print _root_.{probe_name}"));
    lines.join("\n") + "\n"
}

/// Proof body printed by `#print` for the kernel-probe theorem.
///
/// The `#print` command is the last command of the probe file, so everything
/// after the header's `:=` belongs to the body.
fn parse_print_body(stdout: &str, probe_name: &str) -> Option<String> {
    let header = format!("theorem {probe_name}");
    let lines: Vec<&str> = stdout.lines().collect();
    let start = lines.iter().position(|line| {
        line.trim_start()
            .strip_prefix(&header)
            .is_some_and(|rest| rest.starts_with([' ', ':']))
    })?;
    let first = lines[start];
    let assignment = first.find(":=")?;
    let mut body = first[assignment + 2..].trim().to_owned();
    for line in &lines[start + 1..] {
        body.push(' ');
        body.push_str(line.trim());
    }
    let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
    (!body.is_empty()).then_some(body)
}

/// Whether a printed proof body is exactly the theorem constant.
///
/// Accepted spellings: `Foo.t`, `@Foo.t`, `_root_.Foo.t` and `@_root_.Foo.t`.
/// Anything else - in particular a coercion application such as
/// `instCoeTrueEq._proof_1 t` - is rejected.
fn printed_body_is_theorem(body: &str, theorem_name: &str) -> bool {
    let body = body.trim();
    let body = body.strip_prefix('@').unwrap_or(body);
    let body = body.strip_prefix("_root_.").unwrap_or(body);
    body == theorem_name
}

/// Run the full 4-stage audit.
pub fn verify_lean_code(
    request: &LeanVerifyRequest,
    config: &LeanConfig,
) -> Result<VerificationArtifactDTO, LeanError> {
    verify_lean_code_with_cancellation(request, config, None)
}

/// Run the full 4-stage audit with cooperative cancellation.
///
/// Validation failures return a rejected artifact; only cancellation or
/// workspace I/O failures return `Err`.
pub fn verify_lean_code_with_cancellation(
    request: &LeanVerifyRequest,
    config: &LeanConfig,
    cancellation: Option<&CancellationToken>,
) -> Result<VerificationArtifactDTO, LeanError> {
    if let Some(token) = cancellation {
        token.raise_if_cancelled()?;
    }
    request.validate()?;

    // W22-L-02: resolve the workspace once against the caller's current
    // directory, before any child process runs with a different cwd. Every
    // temp path, command and child cwd below uses this absolute path, so a
    // relative `lean_workspace` (the shipped default) is no longer resolved a
    // second time inside the child.
    let workspace = std::path::absolute(&config.lean_workspace)?;

    let expected = request.expected_statement.trim();
    let raw_name = request.theorem_name.trim();

    if raw_name.is_empty() || raw_name == "example" {
        return Ok(reject(
            request,
            config,
            raw_name,
            expected,
            "Mandatory non-empty theorem_name is required (anonymous 'example' is rejected).",
        ));
    }
    if expected.is_empty() {
        return Ok(reject(
            request,
            config,
            raw_name,
            expected,
            "Mandatory non-empty expected_statement is required.",
        ));
    }
    let theorem_name = match validate_theorem_name(raw_name) {
        Ok(name) => name,
        Err(message) => return Ok(reject(request, config, raw_name, expected, message)),
    };

    if !declared_names(&request.lean_source).contains(&theorem_name) {
        return Ok(reject(
            request,
            config,
            &theorem_name,
            expected,
            format!(
                "theorem_name '{theorem_name}' is not declared in the submitted lean_source \
                 (imported theorems are not accepted)."
            ),
        ));
    }

    let mathlib_available = LeanConfig::mathlib_available_in(&workspace);
    let scan: ScanResult =
        scan_forbidden_constructs_with_mathlib(&request.lean_source, mathlib_available);
    if !scan.forbidden.is_empty() {
        let mut artifact = reject(
            request,
            config,
            &theorem_name,
            expected,
            format!(
                "Stage 1 audit rejected forbidden constructs: {}",
                scan.forbidden.join(", ")
            ),
        );
        artifact.has_sorry = scan.has_sorry;
        artifact.forbidden_constructs = scan.forbidden;
        return Ok(artifact);
    }
    let mut has_sorry = scan.has_sorry;

    let toolchain = LeanToolchain::resolve(
        config.lean_executable.as_deref(),
        config.lake_executable.as_deref(),
    );
    if !toolchain.is_available() {
        let mut artifact = reject(
            request,
            config,
            &theorem_name,
            expected,
            "Lean 4 executable not found on host.",
        );
        artifact.exit_code = 127;
        return Ok(artifact);
    }

    // Admission control: the slot is held until this verification ends.
    let _slot = acquire_lean_slot(cancellation)?;

    let timeout = timeout_duration(request.timeout_s);
    let tmp_dir = workspace.join(".tmp_checks");
    std::fs::create_dir_all(&tmp_dir)?;
    let mut temp_files = TempFiles { paths: Vec::new() };

    let command_for = |source: &Path| -> Option<Vec<String>> {
        toolchain.command_for_with_memory(&workspace, source, config.max_memory_mb)
    };

    // Stage 2a: Lean-authoritative provenance. The target must not already
    // exist in the environment of the source's imports.
    let probe_file = temp_files.track(tmp_dir.join(format!("probe_{}.lean", random_token())));
    let mut probe_lines: Vec<String> = extract_import_modules(&request.lean_source)
        .iter()
        .map(|module| format!("import {module}"))
        .collect();
    probe_lines.push(format!("#check_failure @_root_.{theorem_name}"));
    std::fs::write(&probe_file, probe_lines.join("\n") + "\n")?;
    let Some(probe_cmd) = command_for(&probe_file) else {
        let mut artifact = reject(
            request,
            config,
            &theorem_name,
            expected,
            "Lean 4 executable not found on host.",
        );
        artifact.exit_code = 127;
        return Ok(artifact);
    };
    let probe = run_lean_process_with_memory_limit(
        &probe_cmd,
        &workspace,
        timeout,
        config.max_output_bytes,
        Some(config.max_memory_mb),
        cancellation,
    )?;
    if probe.exit_code != 0 {
        let tail: String = probe
            .stderr
            .chars()
            .rev()
            .take(500)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Ok(reject(
            request,
            config,
            &theorem_name,
            expected,
            format!(
                "theorem_name '{theorem_name}' is not declared in the submitted lean_source \
                 (it resolves to an imported declaration). {}",
                tail.trim()
            ),
        ));
    }

    // Stage 2b: isolated audit file with per-run sentinels.
    let marker = format!("__mathmind_audit_{}__", random_token());
    let axioms_begin = format!("__mathmind_axioms_begin_{}__", random_token());
    let axioms_end = format!("__mathmind_axioms_end_{}__", random_token());
    let audit_file = temp_files.track(tmp_dir.join(format!("audit_{}.lean", random_token())));
    let source = audit_source(
        &request.lean_source,
        &theorem_name,
        &marker,
        &axioms_begin,
        &axioms_end,
    );
    std::fs::write(&audit_file, source)?;
    let Some(audit_cmd) = command_for(&audit_file) else {
        let mut artifact = reject(
            request,
            config,
            &theorem_name,
            expected,
            "Lean 4 executable not found on host.",
        );
        artifact.exit_code = 127;
        return Ok(artifact);
    };
    let run = run_lean_process_with_memory_limit(
        &audit_cmd,
        &workspace,
        timeout,
        config.max_output_bytes,
        Some(config.max_memory_mb),
        cancellation,
    )?;
    let exit_code = run.exit_code;
    let stdout = run.stdout;
    let mut stderr = run.stderr;
    let audit_tail = audit_output_tail(&stdout, &marker);

    // Stage 3: unconditional axiom audit - exact fully-qualified name, only
    // the segment between the per-run axiom sentinels.
    let (axiom_resolved, axioms_used) = match &audit_tail {
        None => {
            stderr = format!("{stderr}\nAudit sentinel not found in Lean output.")
                .trim()
                .to_owned();
            (false, Vec::new())
        }
        Some(tail) => match axioms_output_segment(tail, &axioms_begin, &axioms_end) {
            None => {
                stderr = format!("{stderr}\nAxioms audit sentinels not found in Lean output.")
                    .trim()
                    .to_owned();
                (false, Vec::new())
            }
            Some(segment) => parse_axioms_output(&segment, &theorem_name),
        },
    };
    let unintended_axioms: Vec<String> = axioms_used
        .iter()
        .filter(|axiom| !ALLOWED_STANDARD_AXIOMS.contains(&axiom.as_str()))
        .cloned()
        .collect();
    if axioms_used.iter().any(|axiom| axiom == "sorryAx") {
        has_sorry = true;
    }

    // Stage 4a: elaborate the expected statement in a clean context.
    let mut clean_sig: Option<String> = None;
    let clean_expected = if audit_tail.is_some() {
        expected_term_for_clean_check(expected, mathlib_available)
    } else {
        None
    };
    if let Some(clean_expected) = clean_expected {
        let clean_marker = format!("__mathmind_stmt_{}__", random_token());
        let clean_file = temp_files.track(tmp_dir.join(format!("stmt_{}.lean", random_token())));
        let clean_source = clean_statement_check_source(
            &extract_import_modules(&request.lean_source),
            &clean_expected,
            &clean_marker,
        );
        std::fs::write(&clean_file, clean_source)?;
        if let Some(clean_cmd) = command_for(&clean_file) {
            let clean = run_lean_process_with_memory_limit(
                &clean_cmd,
                &workspace,
                timeout,
                config.max_output_bytes,
                Some(config.max_memory_mb),
                cancellation,
            )?;
            if clean.exit_code == 0 {
                clean_sig = parse_expected_signature(&clean.stdout, &clean_marker);
            }
        }
    }

    // Stage 4b: elaborated signature verification.
    let (core_sig, notation_sig) = match &audit_tail {
        None => (None, None),
        Some(tail) => {
            let signatures = parse_check_signatures(tail, &theorem_name);
            match signatures.len() {
                0 => (None, None),
                1 => (None, Some(signatures[0].clone())),
                _ => (Some(signatures[0].clone()), Some(signatures[1].clone())),
            }
        }
    };

    let mut statement_matched = false;
    let expected_is_true = expected == "True";
    let ambiguous = format!("{stdout}{stderr}")
        .to_lowercase()
        .contains("ambiguous");
    if !ambiguous {
        if let (Some(core), Some(clean)) = (&core_sig, &clean_sig) {
            let norm_core = normalize_lean_statement(core);
            let norm_clean = normalize_lean_statement(clean);
            if norm_core == norm_clean && (norm_core != "True" || expected_is_true) {
                statement_matched = true;
            }
        } else if let (Some(notation), Some(_clean)) = (&notation_sig, &clean_sig) {
            // Fallback for statements that only elaborate against
            // source-declared names. It is only reached when the expected
            // statement elaborated in the clean (imports-only) context
            // (C4T-01): otherwise the name is defined by the submitted source
            // and the textual match would certify an ambiguous claim.
            let norm_elab = normalize_lean_statement(notation);
            let norm_expected = normalize_lean_statement(expected);
            if norm_elab == norm_expected && (norm_elab != "True" || expected_is_true) {
                statement_matched = true;
            }
        }
    }

    // Stage 4c: kernel-level binding probe. The expected statement is
    // elaborated before the source (so no source declaration, `open` or
    // namespace can alter its meaning), the theorem must inhabit it, and
    // `#print` must show the bare theorem constant as the proof term.
    let mut kernel_probe: Option<bool> = None;
    if let Some(clean) = clean_sig
        .as_deref()
        .filter(|signature| embeddable_expected_signature(signature))
    {
        let (expected_name, probe_name) = kernel_probe_names();
        let probe_source = kernel_probe_source(
            &extract_import_modules(&request.lean_source),
            &request.lean_source,
            &theorem_name,
            clean,
            &expected_name,
            &probe_name,
        );
        let probe_file = temp_files.track(tmp_dir.join(format!("kernel_{}.lean", random_token())));
        std::fs::write(&probe_file, probe_source)?;
        if let Some(probe_cmd) = command_for(&probe_file) {
            let probe = run_lean_process_with_memory_limit(
                &probe_cmd,
                &workspace,
                timeout,
                config.max_output_bytes,
                Some(config.max_memory_mb),
                cancellation,
            )?;
            let passed = probe.exit_code == 0
                && parse_print_body(&probe.stdout, &probe_name)
                    .is_some_and(|body| printed_body_is_theorem(&body, &theorem_name));
            if !passed {
                stderr = format!(
                    "{stderr}\nKernel binding probe failed: the theorem does not \
                     definitionally inhabit the expected statement. {}",
                    probe.stderr.trim()
                )
                .trim()
                .to_owned();
            }
            kernel_probe = Some(passed);
        }
    }
    // A validated expected term always demands a passing kernel probe; when
    // the expected statement never elaborated cleanly there is nothing for
    // the probe to bind against and the textual audit decides alone.
    if clean_sig.is_some() && kernel_probe.is_none() {
        stderr = format!(
            "{stderr}\nKernel binding probe could not be attempted for the \
             validated expected statement."
        )
        .trim()
        .to_owned();
    }
    let kernel_probe_ok = clean_sig.is_none() || kernel_probe == Some(true);

    let verified = exit_code == 0
        && !has_sorry
        && scan.forbidden.is_empty()
        && axiom_resolved
        && unintended_axioms.is_empty()
        && statement_matched
        && kernel_probe_ok;

    let mut environment = config.environment_snapshot();
    if let Some(probe) = kernel_probe {
        environment.insert("kernel_probe".to_owned(), Value::Bool(probe));
    }
    environment.insert(
        "lean_kernel_trust_flags".to_owned(),
        Value::String(LEAN_KERNEL_TRUST_FLAGS.join(" ")),
    );

    Ok(VerificationArtifactDTO {
        id: artifact_id(),
        knowledge_item_id: request.knowledge_item_id.clone(),
        backend: "lean4".to_owned(),
        theorem_name,
        expected_statement: expected.to_owned(),
        exit_code,
        stdout,
        stderr,
        has_sorry,
        forbidden_constructs: scan.forbidden,
        axioms_used,
        unintended_axioms,
        statement_matched,
        verified,
        environment,
        created_at: utc_now_iso(),
    })
}

/// A [`VerificationArtifactDTO`] that passed the complete 4-stage audit.
///
/// The tuple field is private to this module and the only constructor is the
/// private [`VerifiedArtifact::seal`], reached exclusively through
/// [`VerifiedArtifact::verify`] after an audit produced a passing artifact.
/// The DTO itself is freely constructible, so downstream code cannot obtain a
/// sealed wrapper for a rejected or partial artifact even by building a DTO
/// that merely looks verified: the seal re-checks every stage's evidence.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedArtifact(VerificationArtifactDTO);

impl VerifiedArtifact {
    /// Run the full 4-stage audit and seal the artifact only when it passed.
    ///
    /// `Ok(None)` means the audit ran and rejected the submission; the
    /// unsealed DTO remains available from [`verify_lean_code`].
    pub fn verify(
        request: &LeanVerifyRequest,
        config: &LeanConfig,
    ) -> Result<Option<Self>, LeanError> {
        let artifact = verify_lean_code(request, config)?;
        Ok(Self::seal(artifact))
    }

    /// Run the full 4-stage audit with cancellation and seal on success.
    pub fn verify_with_cancellation(
        request: &LeanVerifyRequest,
        config: &LeanConfig,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Option<Self>, LeanError> {
        let artifact = verify_lean_code_with_cancellation(request, config, cancellation)?;
        Ok(Self::seal(artifact))
    }

    /// Private sealing constructor: only a fully passing audit may seal.
    fn seal(artifact: VerificationArtifactDTO) -> Option<Self> {
        four_stage_audit_passed(&artifact).then_some(Self(artifact))
    }

    /// Borrow the sealed DTO.
    #[must_use]
    pub fn as_dto(&self) -> &VerificationArtifactDTO {
        &self.0
    }

    /// Consume the wrapper and return the sealed DTO.
    #[must_use]
    pub fn into_dto(self) -> VerificationArtifactDTO {
        self.0
    }
}

/// Re-check the evidence of all four audit stages on a final artifact.
///
/// `verified` alone is not trusted: the individual stage fields must agree
/// with it, so a hand-built DTO cannot be sealed by flipping one boolean.
fn four_stage_audit_passed(artifact: &VerificationArtifactDTO) -> bool {
    artifact.verified
        && artifact.exit_code == 0
        && !artifact.has_sorry
        // Stage 1: lexical audit.
        && artifact.forbidden_constructs.is_empty()
        // Stage 2/3: the theorem is the declared one and the axiom audit ran.
        && !artifact.axioms_used.iter().any(|axiom| axiom == "sorryAx")
        && artifact.unintended_axioms.is_empty()
        // Stage 4: statement match plus kernel binding probe, when attempted.
        && artifact.statement_matched
        && artifact
            .environment
            .get("kernel_probe")
            .is_none_or(|value| value == &Value::Bool(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_uses_try_from_secs_f64() {
        assert_eq!(timeout_duration(f64::NAN), Duration::from_secs(30));
        assert_eq!(timeout_duration(f64::INFINITY), Duration::from_secs(30));
        assert_eq!(timeout_duration(-5.0), Duration::from_secs(30));
        assert_eq!(timeout_duration(0.0), Duration::ZERO);
        assert_eq!(timeout_duration(2.5), Duration::from_millis(2500));
    }

    #[test]
    fn invalid_timeout_is_rejected_before_running() {
        let request = LeanVerifyRequest {
            lean_source: "theorem t : True := trivial".to_owned(),
            theorem_name: "t".to_owned(),
            expected_statement: "True".to_owned(),
            knowledge_item_id: None,
            timeout_s: 0.0,
        };
        let config = LeanConfig::new("unused");
        match verify_lean_code(&request, &config) {
            Err(LeanError::InvalidRequest(message)) => assert!(message.contains("timeout_s")),
            other => panic!("expected an invalid-request error, got {other:?}"),
        }
    }

    #[test]
    fn expected_term_rejects_unsafe_statements() {
        assert_eq!(
            expected_term_for_clean_check("(n : Nat) : n = n", false),
            Some("forall (n : Nat), n = n".to_owned())
        );
        assert_eq!(
            expected_term_for_clean_check("1 = 1", false),
            Some("1 = 1".to_owned())
        );
        assert_eq!(expected_term_for_clean_check("1 = 1\n#eval 0", false), None);
        assert_eq!(expected_term_for_clean_check("sorry", false), None);
        assert_eq!(
            expected_term_for_clean_check("axiom x : False", false),
            None
        );
        assert_eq!(expected_term_for_clean_check("   ", false), None);
    }

    #[test]
    fn audit_source_contains_sentinels_and_hardened_options() {
        let source = audit_source(
            "theorem t : True := trivial\n\n",
            "Foo.t",
            "__marker__",
            "__begin__",
            "__end__",
        );
        assert!(source.starts_with("theorem t : True := trivial\n\nsection"));
        assert!(source.contains("set_option pp.explicit true"));
        assert!(source.contains("set_option pp.universes true"));
        assert!(source.contains("set_option pp.proofs true"));
        assert!(!source.contains("set_option pp.notation false\n"));
        assert!(source.contains("#print axioms _root_.Foo.t"));
        assert!(source.contains("set_option pp.notation false in\n#check @_root_.Foo.t"));
        assert!(source.contains("set_option pp.notation true in\n#check @_root_.Foo.t"));
        assert!(source.ends_with("end\n"));
    }

    #[test]
    fn clean_source_uses_imports_only_and_hardened_options() {
        let source = clean_statement_check_source(
            &["Init.Prelude".to_owned(), "MathMindLean".to_owned()],
            "1 = 1",
            "__stmt__",
        );
        assert!(source.starts_with("import Init.Prelude\nimport MathMindLean\nsection\n"));
        assert!(source.contains("set_option pp.explicit true"));
        assert!(source.contains("set_option pp.notation false"));
        assert!(source.contains("#check (\"__stmt__\" : _root_.String)"));
        assert!(source.contains("#check (1 = 1)"));
        assert!(source.ends_with("end\n"));
    }

    #[test]
    fn expected_signature_embeddability_rejects_injection() {
        assert!(embeddable_expected_signature("@Eq.{1} Nat 1 1"));
        assert!(embeddable_expected_signature("∀ (n : Nat), n = n"));
        assert!(!embeddable_expected_signature(""));
        assert!(!embeddable_expected_signature("1 = 1\n#eval 0"));
        assert!(!embeddable_expected_signature("1 = 1 #eval 0"));
        assert!(!embeddable_expected_signature("1 = 1 -- comment"));
        // Comment markers inside literals are harmless.
        assert!(embeddable_expected_signature("@Eq String \"--\" \"--\""));
    }

    #[test]
    fn strips_leading_import_block_only() {
        assert_eq!(
            strip_import_block("import Init.Prelude\ntheorem t : True := trivial\n"),
            "theorem t : True := trivial"
        );
        // Multi-line imports and comments between imports disappear together.
        assert_eq!(
            strip_import_block(
                "import\n  Mathlib.Data.Nat.Basic\n-- dropped\nimport Init.Prelude\ntheorem t : True := trivial\n"
            ),
            "theorem t : True := trivial"
        );
        // Content after the import block is untouched.
        assert_eq!(
            strip_import_block("import Init.Prelude\nopen Nat\n#check 1\n"),
            "open Nat\n#check 1"
        );
        // No import block: the source is unchanged.
        assert_eq!(
            strip_import_block("theorem t : True := trivial\n"),
            "theorem t : True := trivial"
        );
    }

    #[test]
    fn kernel_probe_source_orders_expected_definition_before_source() {
        let source = kernel_probe_source(
            &["Init.Prelude".to_owned()],
            "import Init.Prelude\ntheorem t : 1 = 1 := rfl\n",
            "t",
            "@Eq.{1} Nat 1 1",
            "_mm_exp",
            "_mm_probe",
        );
        let def_pos = source
            .find("def _root_._mm_exp : Prop := (@Eq.{1} Nat 1 1)")
            .unwrap();
        let source_pos = source.find("theorem t : 1 = 1 := rfl").unwrap();
        let probe_pos = source
            .find("theorem _root_._mm_probe : _root_._mm_exp := @_root_.t")
            .unwrap();
        let print_pos = source.find("#print _root_._mm_probe").unwrap();
        assert!(source.starts_with("import Init.Prelude\n"));
        assert!(def_pos < source_pos && source_pos < probe_pos && probe_pos < print_pos);
        // The source's own import is not repeated after the definition.
        assert_eq!(source.matches("import Init.Prelude").count(), 1);
    }

    #[test]
    fn parses_printed_probe_body_and_requires_bare_constant() {
        let stdout = "theorem _mm_probe : _mm_exp :=\nFoo.myThm\n";
        assert_eq!(
            parse_print_body(stdout, "_mm_probe"),
            Some("Foo.myThm".to_owned())
        );
        assert_eq!(parse_print_body("no print here", "_mm_probe"), None);

        assert!(printed_body_is_theorem("Foo.myThm", "Foo.myThm"));
        assert!(printed_body_is_theorem("@Foo.myThm", "Foo.myThm"));
        assert!(printed_body_is_theorem("_root_.Foo.myThm", "Foo.myThm"));
        assert!(printed_body_is_theorem("@_root_.Foo.myThm", "Foo.myThm"));
        assert!(!printed_body_is_theorem(
            "instCoeTrueEq._proof_1 Foo.myThm",
            "Foo.myThm"
        ));
        assert!(!printed_body_is_theorem("Foo.other", "Foo.myThm"));
        assert!(!printed_body_is_theorem("", "Foo.myThm"));
    }

    #[test]
    fn kernel_probe_names_are_unique_and_distinct() {
        let (a, b) = kernel_probe_names();
        let (c, d) = kernel_probe_names();
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_ne!(b, d);
        assert!(a.starts_with("_mathmind_expected_"));
        assert!(b.starts_with("_mathmind_kernel_probe_"));
    }

    #[test]
    fn reject_artifact_is_unverified_and_records_reason() {
        let request = LeanVerifyRequest {
            lean_source: "theorem t : True := trivial".to_owned(),
            theorem_name: "t".to_owned(),
            expected_statement: "True".to_owned(),
            knowledge_item_id: Some("ki_1".to_owned()),
            timeout_s: 30.0,
        };
        let config = LeanConfig::new("unused");
        let artifact = reject(&request, &config, "t", "True", "boom");
        assert!(!artifact.verified);
        assert!(!artifact.statement_matched);
        assert_eq!(artifact.exit_code, 1);
        assert_eq!(artifact.stderr, "boom");
        assert_eq!(artifact.knowledge_item_id.as_deref(), Some("ki_1"));
        assert!(artifact.id.starts_with("va_"));
        assert_eq!(artifact.backend, "lean4");
    }

    fn sample_request() -> LeanVerifyRequest {
        LeanVerifyRequest {
            lean_source: "theorem t : True := trivial".to_owned(),
            theorem_name: "t".to_owned(),
            expected_statement: "True".to_owned(),
            knowledge_item_id: None,
            timeout_s: 30.0,
        }
    }

    fn passing_artifact() -> VerificationArtifactDTO {
        let request = sample_request();
        let config = LeanConfig::new("unused");
        let mut artifact = reject(&request, &config, "t", "True", "");
        artifact.exit_code = 0;
        artifact.verified = true;
        artifact.statement_matched = true;
        artifact
            .environment
            .insert("kernel_probe".to_owned(), Value::Bool(true));
        artifact
    }

    #[test]
    fn lean_config_defaults_to_the_documented_memory_cap() {
        let config = LeanConfig::new("unused");
        assert_eq!(config.max_memory_mb, DEFAULT_MAX_MEMORY_MB);
        assert_eq!(
            config.environment_snapshot().get("lean_max_memory_mb"),
            Some(&Value::from(DEFAULT_MAX_MEMORY_MB))
        );
    }

    #[test]
    fn verified_artifact_seals_only_a_passing_audit() {
        let passing = passing_artifact();
        let sealed = VerifiedArtifact::seal(passing.clone()).expect("passing audit must seal");
        assert_eq!(sealed.as_dto(), &passing);
        assert_eq!(sealed.clone().into_dto(), passing);

        // A rejected artifact never seals.
        let request = sample_request();
        let config = LeanConfig::new("unused");
        let rejected = reject(&request, &config, "t", "True", "boom");
        assert!(VerifiedArtifact::seal(rejected).is_none());

        // Every stage must agree with `verified`; flipping one field is not
        // enough to forge a seal.
        let mut forged = passing_artifact();
        forged.statement_matched = false;
        assert!(VerifiedArtifact::seal(forged).is_none());

        let mut forged = passing_artifact();
        forged.has_sorry = true;
        forged.forbidden_constructs = vec!["sorry".to_owned()];
        assert!(VerifiedArtifact::seal(forged).is_none());

        let mut forged = passing_artifact();
        forged.unintended_axioms = vec!["custom_axiom".to_owned()];
        assert!(VerifiedArtifact::seal(forged).is_none());

        let mut forged = passing_artifact();
        forged
            .environment
            .insert("kernel_probe".to_owned(), Value::Bool(false));
        assert!(VerifiedArtifact::seal(forged).is_none());
    }
}
