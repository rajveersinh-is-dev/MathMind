//! Command-line interface for the native MCP server.
//!
//! Subcommands:
//!
//! - `serve` (default): speak MCP JSON-RPC over stdio;
//! - `health`: print a one-shot compact JSON health snapshot;
//! - `bench`: run the native Rust benchmark suite;
//! - `schema`: print a compact JSON description of the whole MCP surface;
//! - `verify`: run the Lean 4 audit directly from Lean source or a JSON
//!   request and print the artifact as compact JSON (exit 1 when unverified).
//!
//! `--transport` is accepted for compatibility with the Python entrypoint but
//! only `stdio` is implemented here; HTTP transports are refused explicitly.

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use mathmind_core::schemas::LeanVerifyRequest;
use mathmind_lean::{LEAN_WORKSPACE_ENV, LeanConfig, verify_lean_code};
use serde_json::Value;

use crate::health::{health_json, run_benchmarks};
use crate::introspection::schema_document;
use crate::runtime::{RuntimeConfig, ServerRuntime, resolve_db_path};
use crate::server::{McpServer, serve_stdio};

/// Help text for `--help`.
pub const HELP: &str = "\
mathmind-mcp - native MathMind Model Context Protocol server

Usage:
  mathmind-mcp [serve] [--db-path <path>] [--transport stdio] [--compact]
  mathmind-mcp health  [--db-path <path>]
  mathmind-mcp bench   [--scale <n>]
  mathmind-mcp schema
  mathmind-mcp verify  [--file <path>] [--theorem <name> --expected <statement>]
                       [--workspace <path>] [--timeout-s <seconds>]
                       [--max-memory-mb <n>]

Commands:
  serve    Run the MCP stdio server (default)
  health   Print a one-shot JSON health check
  bench    Run the native Rust benchmark suite
  schema   Print a compact JSON description of all tools, prompts and resources
  verify   Run the Lean 4 audit directly and print the artifact as compact JSON;
           exits 1 when the artifact is not verified

Options:
  --db-path <path>   SQLite path (default: $MATHMIND_DB_PATH or data/mathmind.db)
  --transport <t>    Transport; only 'stdio' is implemented
  --compact          serve: default tool responses to the minimal-token form
  --scale <n>        Benchmark iteration scale (1..=100, default 1)
  --file <path>      verify: Lean source (with --theorem/--expected) or request JSON
  --theorem <name>   verify: theorem name declared in the Lean source
  --expected <type>  verify: expected Lean type of the theorem
  --workspace <path> verify: Lean workspace (default $MATHMIND_LEAN_WORKSPACE)
  --timeout-s <n>    verify: Lean timeout seconds (0.5 < n <= 120, default 30)
  --max-memory-mb <n> verify: Lean memory cap in MiB (32..=8192, default 2048)
  -h, --help         Show this help
  -V, --version      Show the crate version
";

/// Selected subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Command {
    /// MCP stdio server.
    #[default]
    Serve,
    /// One-shot JSON health check.
    Health,
    /// Native Rust benchmarks.
    Bench,
    /// Compact JSON description of the MCP surface.
    Schema,
    /// Direct Lean 4 verification.
    Verify,
}

/// Options of the `verify` subcommand.
#[derive(Debug, Clone, Default)]
pub struct VerifyOptions {
    /// Lean source file (flag mode) or JSON request file (JSON mode).
    pub file: Option<PathBuf>,
    /// Theorem name declared in the Lean source.
    pub theorem: Option<String>,
    /// Expected Lean type of the theorem.
    pub expected: Option<String>,
    /// Lean workspace override.
    pub workspace: Option<PathBuf>,
    /// Lean timeout in seconds.
    pub timeout_s: Option<f64>,
    /// Lean memory cap in MiB (`LeanConfig::max_memory_mb`).
    pub max_memory_mb: Option<u64>,
}

/// Parsed command-line options.
#[derive(Debug, Clone, Default)]
pub struct CliOptions {
    /// Selected subcommand.
    pub command: Command,
    /// SQLite path override.
    pub db_path: Option<PathBuf>,
    /// Benchmark iteration scale.
    pub bench_scale: u32,
    /// `serve`: default tool responses to the minimal-token form.
    pub compact: bool,
    /// `verify` options.
    pub verify: VerifyOptions,
}

/// Result of parsing: run, or print one informational text.
#[derive(Debug, Clone)]
pub enum ParseOutcome {
    /// Options to execute.
    Run(CliOptions),
    /// Print [`HELP`].
    Help,
    /// Print the crate version.
    Version,
}

/// Parse CLI arguments (without the program name).
pub fn parse_args(args: &[String]) -> Result<ParseOutcome, String> {
    let mut options = CliOptions {
        bench_scale: 1,
        ..CliOptions::default()
    };
    let mut command_set = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "-h" | "--help" => return Ok(ParseOutcome::Help),
            "-V" | "--version" => return Ok(ParseOutcome::Version),
            "serve" | "health" | "bench" | "schema" | "verify" => {
                if command_set {
                    return Err(format!("duplicate subcommand: {arg}"));
                }
                command_set = true;
                options.command = match arg.as_str() {
                    "health" => Command::Health,
                    "bench" => Command::Bench,
                    "schema" => Command::Schema,
                    "verify" => Command::Verify,
                    _ => Command::Serve,
                };
            }
            "--db-path" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--db-path requires a value".to_owned())?;
                options.db_path = Some(PathBuf::from(value));
            }
            "--scale" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--scale requires a value".to_owned())?;
                let scale = value
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --scale value: {value}"))?;
                if !(1..=100).contains(&scale) {
                    return Err(format!("--scale must be in 1..=100, got {scale}"));
                }
                options.bench_scale = scale;
            }
            "--file" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--file requires a value".to_owned())?;
                options.verify.file = Some(PathBuf::from(value));
            }
            "--theorem" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--theorem requires a value".to_owned())?;
                options.verify.theorem = Some(value.clone());
            }
            "--expected" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--expected requires a value".to_owned())?;
                options.verify.expected = Some(value.clone());
            }
            "--workspace" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--workspace requires a value".to_owned())?;
                options.verify.workspace = Some(PathBuf::from(value));
            }
            "--timeout-s" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--timeout-s requires a value".to_owned())?;
                options.verify.timeout_s = Some(
                    value
                        .parse::<f64>()
                        .map_err(|_| format!("invalid --timeout-s value: {value}"))?,
                );
            }
            "--max-memory-mb" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--max-memory-mb requires a value".to_owned())?;
                let parsed = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --max-memory-mb value: {value}"))?;
                crate::tools::validate_memory_mb(Some(parsed)).map_err(|error| error.detail)?;
                options.verify.max_memory_mb = Some(parsed);
            }
            "--compact" => options.compact = true,
            "--transport" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--transport requires a value".to_owned())?;
                if value != "stdio" {
                    return Err(format!(
                        "unsupported transport {value:?}: the native Rust server implements stdio only"
                    ));
                }
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option: {other}"));
            }
            other => return Err(format!("unknown command: {other}")),
        }
        index += 1;
    }
    Ok(ParseOutcome::Run(options))
}

fn build_runtime(db_path: Option<PathBuf>, compact: bool) -> ServerRuntime {
    ServerRuntime::new(RuntimeConfig {
        db_path: Some(resolve_db_path(db_path)),
        compact,
        ..RuntimeConfig::default()
    })
}

fn read_verify_input(file: Option<&PathBuf>) -> Result<String, String> {
    match file {
        Some(path) => std::fs::read_to_string(path)
            .map_err(|error| format!("could not read {}: {error}", path.display())),
        None => {
            let mut text = String::new();
            io::stdin()
                .read_to_string(&mut text)
                .map_err(|error| format!("could not read stdin: {error}"))?;
            Ok(text)
        }
    }
}

/// Build the Lean request from flags (`--theorem`/`--expected`) or JSON.
///
/// JSON mode accepts a flat [`LeanVerifyRequest`] object, optionally with an
/// `options` object whose keys fill in missing top-level fields.
fn verify_request(options: &VerifyOptions) -> Result<LeanVerifyRequest, String> {
    match (&options.theorem, &options.expected) {
        (Some(theorem), Some(expected)) => Ok(LeanVerifyRequest {
            lean_source: read_verify_input(options.file.as_ref())?,
            theorem_name: theorem.clone(),
            expected_statement: expected.clone(),
            knowledge_item_id: None,
            timeout_s: options.timeout_s.unwrap_or(30.0),
        }),
        (None, None) => {
            let text = read_verify_input(options.file.as_ref())?;
            let value: Value = serde_json::from_str(&text)
                .map_err(|error| format!("invalid verify JSON: {error}"))?;
            let Value::Object(mut map) = value else {
                return Err("verify JSON must be an object".to_owned());
            };
            if let Some(Value::Object(overrides)) = map.remove("options") {
                for (key, value) in overrides {
                    map.entry(key).or_insert(value);
                }
            }
            let mut request: LeanVerifyRequest = serde_json::from_value(Value::Object(map))
                .map_err(|error| format!("invalid verify request: {error}"))?;
            if let Some(timeout) = options.timeout_s {
                request.timeout_s = timeout;
            }
            Ok(request)
        }
        _ => Err("--theorem and --expected must be provided together".to_owned()),
    }
}

fn verify_workspace(options: &VerifyOptions) -> Result<PathBuf, String> {
    options
        .workspace
        .clone()
        .or_else(|| std::env::var_os(LEAN_WORKSPACE_ENV).map(PathBuf::from))
        .or_else(|| Some(PathBuf::from("lean_workspace")).filter(|path| path.is_dir()))
        .ok_or_else(|| {
            format!(
                "no Lean workspace: pass --workspace, set {LEAN_WORKSPACE_ENV}, or create ./lean_workspace"
            )
        })
}

fn run_verify(options: &VerifyOptions) -> Result<ExitCode, String> {
    let request = verify_request(options)?;
    request.validate().map_err(|error| error.to_string())?;
    let workspace = verify_workspace(options)?;
    let mut config = LeanConfig::new(workspace);
    if let Some(max_memory_mb) = options.max_memory_mb {
        config.max_memory_mb = max_memory_mb;
    }
    let artifact = verify_lean_code(&request, &config)
        .map_err(|error| format!("Lean verification failed: {error}"))?;
    println!(
        "{}",
        serde_json::to_string(&artifact)
            .map_err(|error| format!("could not encode verification JSON: {error}"))?
    );
    Ok(if artifact.verified {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

/// Execute the CLI and return the process exit code.
pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match parse_args(args)? {
        ParseOutcome::Help => {
            println!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        ParseOutcome::Version => {
            println!("mathmind-mcp {}", crate::SERVER_VERSION);
            Ok(ExitCode::SUCCESS)
        }
        ParseOutcome::Run(options) => match options.command {
            Command::Serve => {
                let runtime = Arc::new(build_runtime(options.db_path, options.compact));
                let server = McpServer::new(runtime);
                serve_stdio(&server, io::stdin().lock(), io::stdout())
                    .map_err(|error| format!("stdio transport failed: {error}"))?;
                Ok(ExitCode::SUCCESS)
            }
            Command::Health => {
                let runtime = build_runtime(options.db_path, options.compact);
                let health = health_json(&runtime);
                println!(
                    "{}",
                    serde_json::to_string(&health)
                        .map_err(|error| format!("could not encode health JSON: {error}"))?
                );
                Ok(ExitCode::SUCCESS)
            }
            Command::Bench => {
                let report = run_benchmarks(options.bench_scale);
                println!(
                    "{}",
                    serde_json::to_string(&report)
                        .map_err(|error| format!("could not encode bench JSON: {error}"))?
                );
                Ok(ExitCode::SUCCESS)
            }
            Command::Schema => {
                println!(
                    "{}",
                    serde_json::to_string(&schema_document())
                        .map_err(|error| format!("could not encode schema JSON: {error}"))?
                );
                Ok(ExitCode::SUCCESS)
            }
            Command::Verify => run_verify(&options.verify),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn temp_file(name: &str, contents: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("mathmind-mcp-cli-{}-{name}", std::process::id()));
        std::fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn defaults_to_the_stdio_server() {
        match parse_args(&[]).unwrap() {
            ParseOutcome::Run(options) => {
                assert_eq!(options.command, Command::Serve);
                assert_eq!(options.db_path, None);
                assert_eq!(options.bench_scale, 1);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn subcommands_and_options_parse() {
        match parse_args(&args(&["health", "--db-path", "x.db"])).unwrap() {
            ParseOutcome::Run(options) => {
                assert_eq!(options.command, Command::Health);
                assert_eq!(options.db_path, Some(PathBuf::from("x.db")));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        match parse_args(&args(&["bench", "--scale", "7"])).unwrap() {
            ParseOutcome::Run(options) => {
                assert_eq!(options.command, Command::Bench);
                assert_eq!(options.bench_scale, 7);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        match parse_args(&args(&["schema"])).unwrap() {
            ParseOutcome::Run(options) => assert_eq!(options.command, Command::Schema),
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert!(matches!(
            parse_args(&args(&["serve", "--transport", "stdio"])).unwrap(),
            ParseOutcome::Run(_)
        ));
        assert!(matches!(
            parse_args(&args(&["serve", "--compact"])).unwrap(),
            ParseOutcome::Run(options) if options.compact
        ));
    }

    #[test]
    fn verify_options_parse() {
        match parse_args(&args(&[
            "verify",
            "--file",
            "proof.lean",
            "--theorem",
            "main",
            "--expected",
            "1 = 1",
            "--workspace",
            "ws",
            "--timeout-s",
            "12.5",
            "--max-memory-mb",
            "512",
        ]))
        .unwrap()
        {
            ParseOutcome::Run(options) => {
                assert_eq!(options.command, Command::Verify);
                assert_eq!(options.verify.file, Some(PathBuf::from("proof.lean")));
                assert_eq!(options.verify.theorem.as_deref(), Some("main"));
                assert_eq!(options.verify.expected.as_deref(), Some("1 = 1"));
                assert_eq!(options.verify.workspace, Some(PathBuf::from("ws")));
                assert_eq!(options.verify.timeout_s, Some(12.5));
                assert_eq!(options.verify.max_memory_mb, Some(512));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn help_and_version_short_circuit() {
        assert!(matches!(
            parse_args(&args(&["--help"])).unwrap(),
            ParseOutcome::Help
        ));
        assert!(matches!(
            parse_args(&args(&["-V"])).unwrap(),
            ParseOutcome::Version
        ));
    }

    #[test]
    fn invalid_arguments_are_rejected() {
        assert!(parse_args(&args(&["--transport", "http"])).is_err());
        assert!(parse_args(&args(&["--db-path"])).is_err());
        assert!(parse_args(&args(&["--scale", "many"])).is_err());
        assert!(parse_args(&args(&["--scale", "0"])).is_err());
        assert!(parse_args(&args(&["--scale", "101"])).is_err());
        assert!(parse_args(&args(&["nope"])).is_err());
        assert!(parse_args(&args(&["--frobnicate"])).is_err());
        assert!(parse_args(&args(&["health", "bench"])).is_err());
        assert!(parse_args(&args(&["verify", "--timeout-s", "soon"])).is_err());
        assert!(parse_args(&args(&["verify", "--file"])).is_err());
        assert!(parse_args(&args(&["verify", "--max-memory-mb", "soon"])).is_err());
        assert!(parse_args(&args(&["verify", "--max-memory-mb", "0"])).is_err());
        assert!(parse_args(&args(&["verify", "--max-memory-mb", "9000"])).is_err());
    }

    #[test]
    fn scale_is_validated_at_parse_time() {
        for value in ["1", "100"] {
            match parse_args(&args(&["bench", "--scale", value])).unwrap() {
                ParseOutcome::Run(options) => {
                    assert_eq!(options.bench_scale, value.parse::<u32>().unwrap());
                }
                other => panic!("unexpected outcome: {other:?}"),
            }
        }
    }

    #[test]
    fn verify_request_reads_flag_mode_from_a_file() {
        let path = temp_file("flag.lean", "theorem main : 1 = 1 := rfl\n");
        let options = VerifyOptions {
            file: Some(path.clone()),
            theorem: Some("main".to_owned()),
            expected: Some("1 = 1".to_owned()),
            timeout_s: Some(5.0),
            ..VerifyOptions::default()
        };
        let request = verify_request(&options).unwrap();
        assert_eq!(request.theorem_name, "main");
        assert_eq!(request.expected_statement, "1 = 1");
        assert_eq!(request.timeout_s, 5.0);
        assert!(request.lean_source.contains("theorem main"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn verify_request_reads_json_mode_and_merges_options() {
        let path = temp_file(
            "request.json",
            r#"{"lean_source":"theorem main : 1 = 1 := rfl\n","options":{"theorem_name":"main","expected_statement":"1 = 1","timeout_s":9}}"#,
        );
        let options = VerifyOptions {
            file: Some(path.clone()),
            ..VerifyOptions::default()
        };
        let request = verify_request(&options).unwrap();
        assert_eq!(request.theorem_name, "main");
        assert_eq!(request.expected_statement, "1 = 1");
        assert_eq!(request.timeout_s, 9.0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn verify_request_rejects_partial_flag_mode_and_bad_json() {
        let options = VerifyOptions {
            theorem: Some("main".to_owned()),
            ..VerifyOptions::default()
        };
        assert!(verify_request(&options).is_err());

        let path = temp_file("bad.json", "not json");
        let options = VerifyOptions {
            file: Some(path.clone()),
            ..VerifyOptions::default()
        };
        assert!(verify_request(&options).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn explicit_workspace_wins_for_verify() {
        let options = VerifyOptions {
            workspace: Some(PathBuf::from("explicit")),
            ..VerifyOptions::default()
        };
        assert_eq!(
            verify_workspace(&options).unwrap(),
            PathBuf::from("explicit")
        );
    }
}
