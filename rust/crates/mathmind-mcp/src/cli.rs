//! Command-line interface for the native MCP server.
//!
//! Subcommands:
//!
//! - `serve` (default): speak MCP JSON-RPC over stdio;
//! - `health`: print a one-shot compact JSON health snapshot;
//! - `bench`: run the native Rust benchmark suite.
//!
//! `--transport` is accepted for compatibility with the Python entrypoint but
//! only `stdio` is implemented here; HTTP transports are refused explicitly.

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use crate::health::{health_json, run_benchmarks};
use crate::runtime::{RuntimeConfig, ServerRuntime, resolve_db_path};
use crate::server::{McpServer, serve_stdio};

/// Help text for `--help`.
pub const HELP: &str = "\
mathmind-mcp - native MathMind Model Context Protocol server

Usage:
  mathmind-mcp [serve] [--db-path <path>] [--transport stdio]
  mathmind-mcp health  [--db-path <path>]
  mathmind-mcp bench   [--scale <n>]

Commands:
  serve   Run the MCP stdio server (default)
  health  Print a one-shot JSON health check
  bench   Run the native Rust benchmark suite

Options:
  --db-path <path>  SQLite path (default: $MATHMIND_DB_PATH or data/mathmind.db)
  --transport <t>   Transport; only 'stdio' is implemented
  --scale <n>       Benchmark iteration scale (1..=100, default 1)
  -h, --help        Show this help
  -V, --version     Show the crate version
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
            "serve" | "health" | "bench" => {
                if command_set {
                    return Err(format!("duplicate subcommand: {arg}"));
                }
                command_set = true;
                options.command = match arg.as_str() {
                    "health" => Command::Health,
                    "bench" => Command::Bench,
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

fn build_runtime(db_path: Option<PathBuf>) -> ServerRuntime {
    ServerRuntime::new(RuntimeConfig {
        db_path: Some(resolve_db_path(db_path)),
        ..RuntimeConfig::default()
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
                let runtime = Arc::new(build_runtime(options.db_path));
                let server = McpServer::new(runtime);
                serve_stdio(&server, io::stdin().lock(), io::stdout().lock())
                    .map_err(|error| format!("stdio transport failed: {error}"))?;
                Ok(ExitCode::SUCCESS)
            }
            Command::Health => {
                let runtime = build_runtime(options.db_path);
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
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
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
        assert!(matches!(
            parse_args(&args(&["serve", "--transport", "stdio"])).unwrap(),
            ParseOutcome::Run(_)
        ));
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
}
