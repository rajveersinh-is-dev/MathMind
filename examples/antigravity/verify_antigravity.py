"""Verify the Antigravity MCP configuration against a live MathMind MCP stdio server."""

from __future__ import annotations

import asyncio
import json
import sys
from pathlib import Path

from mcp.client.stdio import StdioServerParameters, stdio_client

from mcp import ClientSession


async def verify() -> None:
    repo_root = Path(__file__).resolve().parents[2]
    config_path = Path(__file__).resolve().parent / "mcp_config.json"
    config = json.loads(config_path.read_text(encoding="utf-8"))

    entry = config["mcpServers"]["mathmind"]
    args = entry["args"]
    module_idx = args.index("-m")
    server_args = args[module_idx:] + ["--execution-mode", "in_process"]

    params = StdioServerParameters(
        command=sys.executable,
        args=server_args,
        cwd=str(repo_root),
        env=entry.get("env"),
    )

    async with stdio_client(params) as (read_stream, write_stream):
        async with ClientSession(read_stream, write_stream) as session:
            await session.initialize()
            resources_res = await session.list_resources()
            uris = {str(r.uri) for r in resources_res.resources}
            assert "mathmind://operators/catalog" in uris
            assert "mathmind://knowledge/tiers" in uris

            res = await session.call_tool(
                "attack_conjecture",
                {"conjecture": "n^2 + n + 41 is prime", "domain": "naturals", "search_bound": 45},
            )
            assert not res.is_error, res.content
            payload = json.loads(res.content[0].text)
            print(
                f"[antigravity] Verified resources={sorted(uris)}; "
                f"attack_conjecture status={payload['verification_status']}"
            )


if __name__ == "__main__":
    asyncio.run(verify())
