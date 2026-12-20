"""Verify the OpenCode MCP configuration by launching the configured stdio server and calling tools."""

from __future__ import annotations

import asyncio
import json
import sys
from pathlib import Path

from mcp.client.stdio import StdioServerParameters, stdio_client

from mcp import ClientSession


async def verify() -> None:
    repo_root = Path(__file__).resolve().parents[2]
    config_path = Path(__file__).resolve().parent / "opencode.json"
    config = json.loads(config_path.read_text(encoding="utf-8"))

    entry = config["mcp"]["mathmind"]
    cmd_parts = entry["command"]
    assert cmd_parts[0] == "uv", cmd_parts
    launcher_idx = next(
        (index for index, part in enumerate(cmd_parts) if part.endswith("launch_mcp.py")),
        None,
    )
    assert launcher_idx is not None, cmd_parts

    # Spawn the configured launcher with the active interpreter. `--no-build`
    # keeps verification quick; only flags understood by both the Rust and
    # Python servers are forwarded.
    server_args = cmd_parts[launcher_idx:] + ["--no-build"]

    params = StdioServerParameters(
        command=sys.executable,
        args=server_args,
        cwd=str(repo_root),
        env=entry.get("environment"),
    )

    async with stdio_client(params) as (read_stream, write_stream):
        async with ClientSession(read_stream, write_stream) as session:
            await session.initialize()
            tools_res = await session.list_tools()
            tool_names = {t.name for t in tools_res.tools}
            assert "analyze_structure" in tool_names
            assert "verify_lean" in tool_names

            res = await session.call_tool(
                "analyze_structure",
                {"expression": "(x + 1)^2 - (x^2 + 2*x + 1)", "domain": "expression"},
            )
            assert not res.is_error, res.content
            payload = json.loads(res.content[0].text)
            print(f"[opencode] Verified {len(tool_names)} MCP tools; status={payload['verification_status']}")


if __name__ == "__main__":
    asyncio.run(verify())
