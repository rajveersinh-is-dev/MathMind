# Claude Code + MathMind (plugin and MCP)

This folder contains a Claude Code MCP configuration and a live verification
script for MathMind's **zero-API-key** MCP server.

| File | Purpose |
| :--- | :--- |
| `.mcp.json` | Copy-paste stdio server entry (identical to the repository-root `.mcp.json`). |
| `verify_claude_code.py` | Real `mcp.ClientSession` handshake against `mathmind.mcp.server`, including tools, resources, operators and knowledge memory. |

## Prerequisites

- Claude Code.
- `uv sync --dev` run once in the MathMind repository root.
- Lean 4 (optional) only if you want `verify_lean` to kernel-check proofs.

## Setup

### Option A - project MCP config (simplest)

1. Keep `.mcp.json` in the project root (it already ships there).
2. Start Claude Code in the MathMind repository root so `uv run` can find
   `pyproject.toml`.
3. Approve the `mathmind` server when Claude Code prompts, or run `/mcp` and
   enable it.

No API key is needed. The only optional variable is
`MATHMIND_LOG_LEVEL=WARNING` (plus `MATHMIND_DB_PATH` and
`MATHMIND_EXECUTION_MODE` if you want to override the defaults).

### Option B - load the plugin for a session

From the MathMind repository root:

```powershell
claude --plugin-dir .
```

The plugin manifest is `.claude-plugin/plugin.json`, the bundled skill is
`.claude-plugin/skills/mathmind/SKILL.md`, and the MCP server is declared in
`.mcp.json`.

### Option C - use MathMind from another project

Copy `examples/claude_code/.mcp.json` into that project and point `uv` at the
MathMind checkout, for example:

```json
{
  "mcpServers": {
    "mathmind": {
      "type": "stdio",
      "command": "uv",
      "args": [
        "run",
        "--project",
        "C:/path/to/MathMind",
        "mathmind-mcp",
        "--transport",
        "stdio"
      ]
    }
  }
}
```

## What the agent gets

- **18 MCP tools**: 11 reasoning operators, the orchestrator, knowledge
  search/store/dependencies, Lean 4 verification and async job control.
- **2 MCP resources**: `mathmind://operators/catalog` and
  `mathmind://knowledge/tiers`.
- **4 guided MCP prompts** published by the server and documented in the skill:
  `investigate_problem`, `discover_and_verify_invariant`,
  `refute_or_repair_conjecture`, `formalize_and_verify_lean4`.

## Verify

From the MathMind repository root:

```powershell
uv run python examples/claude_code/verify_claude_code.py
```

The script checks the root `.mcp.json` (stdio transport, `mathmind-mcp`, no
credential-shaped environment variables), spawns `mathmind.mcp.server` over
stdio, asserts the 18 tools, 2 resources and 4 prompts, invokes every prompt
template, runs operators, round-trips a knowledge item, and confirms the
anti-conflation guard rejects an invalid `VERIFIED_KNOWLEDGE` promotion.
