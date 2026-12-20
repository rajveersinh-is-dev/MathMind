//! MathMind Model Context Protocol server (native Rust implementation).
//!
//! The crate provides:
//!
//! - a zero-external-LLM-key **MCP stdio JSON-RPC 2.0 server** with a 2 MiB
//!   frame cap, concurrent bounded dispatch, cooperative cancellation, clean
//!   EOF handling, and bounded background-job tracking;
//! - **23 tools**: the 11 standardized reasoning operators, 9 service tools
//!   (`orchestrate_reasoning`, `verify_lean`, `knowledge_query`,
//!   `knowledge_search`, `knowledge_dependencies`, `knowledge_store`,
//!   `get_job_status`, `cancel_job`, `system_health`) and 3 machine-oriented
//!   composites (`batch_investigate`, `verify_and_store`, `batch_verify_lean`);
//! - the **4 guided prompts** and **2 read-only resources** of the MathMind
//!   MCP surface;
//! - a CLI with `serve` (default), `health`, `bench`, `schema`, and `verify`
//!   subcommands.
//!
//! Reasoning runs on the native Rust engines in `mathmind-orchestrator`;
//! persistence uses `mathmind-knowledge` (SQLite), and Lean 4 auditing uses
//! `mathmind-lean`. No API key is read or required anywhere.

pub mod cli;
pub mod error;
pub mod health;
pub mod introspection;
pub mod jobs;
pub mod prompts;
pub mod protocol;
pub mod resources;
pub mod runtime;
pub mod server;
pub mod tools;

/// MCP server name advertised in `initialize`.
pub const SERVER_NAME: &str = "mathmind-mcp";
/// Human-readable server title.
pub const SERVER_TITLE: &str = "MathMind";
/// Crate version advertised in `initialize` and health output.
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// MCP protocol revisions understood by this server, newest first.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// Protocol revision used when the client requests an unknown one.
pub const LATEST_PROTOCOL_VERSION: &str = SUPPORTED_PROTOCOL_VERSIONS[0];

/// Server instructions sent in the `initialize` result.
pub const SERVER_INSTRUCTIONS: &str = "MathMind algorithmic mathematical reasoning engine with formal Lean 4 verification, persistent tiered knowledge memory, and adaptive orchestration. All reasoning is deterministic and native: no external LLM or API key is used.";
