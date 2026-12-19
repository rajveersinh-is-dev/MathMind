"""Generic MCP 2.3.0 stdio client demonstrating tools, resources, and Lean 4 verification."""

from __future__ import annotations

import asyncio
import json
import sys
import tempfile
from pathlib import Path
from typing import Any

from mcp.client.stdio import StdioServerParameters, stdio_client

from mcp import ClientSession


async def run_mcp_demo() -> dict[str, Any]:
    repo_root = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory(prefix="mathmind_mcp_demo_") as tmp_dir:
        db_path = Path(tmp_dir) / "mcp_demo.db"
        server_params = StdioServerParameters(
            command=sys.executable,
            args=[
                "-m",
                "mathmind.mcp.server",
                "--transport",
                "stdio",
                "--db-path",
                str(db_path),
                "--execution-mode",
                "in_process",
            ],
            cwd=str(repo_root),
            env={"MATHMIND_LOG_LEVEL": "WARNING"},
        )

        async with stdio_client(server_params) as (read_stream, write_stream):
            async with ClientSession(read_stream, write_stream) as session:
                init_res = await session.initialize()
                server_name = init_res.server_info.name if init_res.server_info else "unknown"
                print("Connected to MCP server:", server_name)

                # 1. List tools and resources
                tools_list = await session.list_tools()
                tool_names = [t.name for t in tools_list.tools]
                print(f"Discovered {len(tool_names)} tools:", tool_names)

                resources_list = await session.list_resources()
                resource_uris = [str(r.uri) for r in resources_list.resources]
                print("Discovered resources:", resource_uris)

                # 2. Read read-only MCP resources
                cat_res = await session.read_resource("mathmind://operators/catalog")
                catalog_data = json.loads(cat_res.contents[0].text)
                print("Catalog operator count:", len(catalog_data["operators"]))

                tiers_res = await session.read_resource("mathmind://knowledge/tiers")
                tiers_data = json.loads(tiers_res.contents[0].text)
                print("Knowledge tiers:", list(tiers_data["tiers"].keys()))

                # 3. Invoke discover_invariants
                inv_res = await session.call_tool(
                    "discover_invariants",
                    {
                        "system_type": "transition",
                        "transitions": {"x": "x + 2", "y": "y - 2"},
                        "initial_state": {"x": 1, "y": 9},
                        "max_degree": 2,
                    },
                )
                assert not inv_res.is_error, inv_res.content
                inv_payload = json.loads(inv_res.content[0].text)
                print("discover_invariants status:", inv_payload["verification_status"])

                # 4. Invoke attack_conjecture
                atk_res = await session.call_tool(
                    "attack_conjecture",
                    {
                        "conjecture": "n^2 - n + 41 is prime",
                        "domain": "naturals",
                        "search_bound": 45,
                    },
                )
                assert not atk_res.is_error, atk_res.content
                atk_payload = json.loads(atk_res.content[0].text)
                print("attack_conjecture status:", atk_payload["verification_status"])

                # 5. Invoke verify_lean
                lean_res = await session.call_tool(
                    "verify_lean",
                    {
                        "lean_source": (
                            "theorem mul_one_demo (n : Nat) : n * 1 = n := by\n"
                            "  exact Nat.mul_one n\n"
                        ),
                        "theorem_name": "mul_one_demo",
                        "expected_statement": "forall (n : Nat), n * 1 = n",
                    },
                )
                assert not lean_res.is_error, lean_res.content
                lean_payload = json.loads(lean_res.content[0].text)
                print("verify_lean verified:", lean_payload["verified"])

                # 6. Verify anti-conflation error reporting in knowledge_store
                bad_store_res = await session.call_tool(
                    "knowledge_store",
                    {
                        "title": "Unverified Attempt",
                        "domain": "algebra",
                        "tier": "VERIFIED_KNOWLEDGE",
                        "verification_status": "CANDIDATE",
                        "statement_text": "x + y = 10",
                    },
                )
                assert bad_store_res.is_error
                print("Anti-conflation error reported cleanly:", bad_store_res.content[0].text)

                return {
                    "tool_count": len(tool_names),
                    "resource_uris": resource_uris,
                    "invariant_status": inv_payload["verification_status"],
                    "attack_status": atk_payload["verification_status"],
                    "lean_verified": lean_payload["verified"],
                }


if __name__ == "__main__":
    summary = asyncio.run(run_mcp_demo())
    print("MCP Demo summary:", json.dumps(summary, indent=2))
