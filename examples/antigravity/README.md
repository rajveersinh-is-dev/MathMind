# Antigravity + MathMind MCP Integration

This folder provides an Antigravity-compatible `mcp_config.json` connecting Antigravity agents to MathMind's MCP 2.3.0 tools and resources.

## Setup

1. Merge `examples/antigravity/mcp_config.json` into your Antigravity MCP configuration (`~/.gemini/antigravity/mcp_config.json`), setting `"cwd"` or running from the `MathMind` repository root.
2. Optional HTTP mode (`mathmind-http`): launch the MCP server via:

```powershell
uv run python -m mathmind.mcp.server --transport streamable-http --host 127.0.0.1 --port 8001
```

## Verification

Run the verification script from the repository root to validate `mcp_config.json` against a live MCP stdio session:

```powershell
uv run python examples/antigravity/verify_antigravity.py
```
