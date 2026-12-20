//! Binary entrypoint for the native MathMind MCP server.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match mathmind_mcp::cli::run(&args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("mathmind-mcp: {message}");
            ExitCode::from(2)
        }
    }
}
