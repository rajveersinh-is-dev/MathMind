# MathMind Agent Integration Examples

This directory contains ready-to-run integration configurations and client workflows connecting external coding/reasoning agents to **MathMind** via **MCP 2.3.0** (`stdio`, `streamable-http`, `sse`) and the **FastAPI REST API**.

## Contents

| Integration | Files | Description |
| :--- | :--- | :--- |
| **Claude Code** | `examples/claude_code/.mcp.json`, `verify_claude_code.py` | Claude Code plugin/MCP configuration plus live verification script (tool surface, resources, prompts, knowledge round-trip). |
| **OpenCode** | `examples/opencode/opencode.json`, `verify_opencode.py` | OpenCode MCP server configuration (`stdio` and `streamable-http`) plus live verification script. |
| **Antigravity** | `examples/antigravity/mcp_config.json`, `verify_antigravity.py` | Antigravity MCP server configuration (`stdio` and `streamable-http`) plus live verification script. |
| **Python Agent** | `examples/python_agent/agent_workflow.py` | End-to-end Python agent workflow combining REST (`httpx` / ASGI) and MCP (`stdio`) across structure analysis, invariant discovery, conjecture attack, Lean 4 verification, and tiered knowledge storage. |
| **Generic MCP Client** | `examples/generic_mcp_client/mcp_client_demo.py` | Standalone `mcp.ClientSession` + `stdio_client` demo listing the MCP tool surface (18 tools on Python, 23 on Rust) and 2 resources, reading catalogs, and invoking mathematical operators + Lean 4 verification. |

The Claude Code and OpenCode configs launch `scripts/launch_mcp.py`. It prefers
the native Rust MCP server (`rust/target/release/mathmind-mcp[.exe]`, built from
the `rust/` Cargo workspace and exposing 23 tools), builds it with cargo when
cargo is available, and otherwise starts the Python server
`mathmind.mcp.server` (18 tools). The shipped configs pass `--no-build` to skip
the optional Rust build; `--print-command` inspects the resolved backend.

## Quick Verification Commands

Run from the repository root (`MathMind/`):

```powershell
uv run python examples/generic_mcp_client/mcp_client_demo.py
uv run python examples/python_agent/agent_workflow.py
uv run python examples/claude_code/verify_claude_code.py
uv run python examples/opencode/verify_opencode.py
uv run python examples/antigravity/verify_antigravity.py
```
