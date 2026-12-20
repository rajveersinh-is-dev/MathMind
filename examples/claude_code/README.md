# Claude Code + MathMind (plugin and MCP)

This folder contains a Claude Code MCP configuration and a live verification
script for MathMind's **zero-API-key** MCP server.

| File | Purpose |
| :--- | :--- |
| `.mcp.json` | Copy-paste stdio server entry (same launcher command as the repository-root `.mcp.json`). |
| `verify_claude_code.py` | Real `mcp.ClientSession` handshake through `scripts/launch_mcp.py` (Rust server when available, otherwise `mathmind.mcp.server`), including tools, resources, operators and knowledge memory. |

## Prerequisites

- Claude Code.
- `uv sync --dev` run once in the MathMind repository root.
- Lean 4 (optional) only if you want `verify_lean` to kernel-check proofs.

## Setup

### Option A - project MCP config (simplest)

1. Keep `.mcp.json` in the project root (it already ships there). It launches
   `uv run python scripts/launch_mcp.py --no-build --transport stdio`: the
   launcher uses `rust/target/release/mathmind-mcp[.exe]` (23 tools) when a
   prebuilt release binary exists and otherwise falls back to the Python server
   (18 tools) - it never starts a cold cargo build during the MCP handshake.
   To use the Rust backend, build it explicitly once first:
   `cargo build --release -p mathmind-mcp` from `rust/` (or install a release
   binary with `scripts/install.ps1` / `scripts/install.sh`).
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

Copy `examples/claude_code/.mcp.json` into that project when that project is
the MathMind checkout. From another project, use absolute paths so the launcher
can still find its repository root:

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
        "python",
        "C:/path/to/MathMind/scripts/launch_mcp.py",
        "--no-build",
        "--transport",
        "stdio"
      ]
    }
  }
}
```

## What the agent gets

- **The MCP tool surface**: 23 tools on the native Rust server (11 reasoning
  operators, 9 service tools and 3 composites, including `batch_verify_lean`) or 18 on the Python fallback
  (11 reasoning operators, orchestrator, knowledge search/store/dependencies,
  Lean 4 verification and async job control).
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

The script checks the root `.mcp.json` (stdio transport, launcher entry, no
credential-shaped environment variables), spawns `scripts/launch_mcp.py` over
stdio, requires the shared core tool surface (exactly 23 tools on Rust or 18 on
the Python fallback), asserts
2 resources and 4 prompts, invokes every prompt template, runs operators,
round-trips a knowledge item, and confirms the anti-conflation guard rejects an
invalid `VERIFIED_KNOWLEDGE` promotion.
