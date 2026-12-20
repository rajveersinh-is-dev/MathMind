# OpenCode + MathMind MCP Integration

This folder provides a working OpenCode MCP configuration (`opencode.json`) that connects OpenCode to MathMind's MCP 2.3.0 server.

## Setup

1. Copy `examples/opencode/opencode.json` into your project root as `opencode.json` (or merge the `"mcp"` block into `~/.config/opencode/opencode.json`).
2. Ensure `uv sync` has been run in the `MathMind` workspace. The `mathmind` entry launches `uv run python scripts/launch_mcp.py --transport stdio`; the launcher prefers the Rust release binary, builds it when cargo is available, and otherwise uses the Python server.
3. Optional HTTP transport (`mathmind_http`): start the server manually with:

```powershell
uv run python -m mathmind.mcp.server --transport streamable-http --host 127.0.0.1 --port 8001
```

## Verification

Run the included verification script to validate `opencode.json` and execute a live MCP stdio handshake + tool call using the exact command defined in the config:

```powershell
uv run python examples/opencode/verify_opencode.py
```
