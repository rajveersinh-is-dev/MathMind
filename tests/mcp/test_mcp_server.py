"""End-to-end MCP 2.3.0 stdio client/server tests verifying 18 tools, 2 resources, Lean 4, and anti-conflation."""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path

from mcp.client.stdio import StdioServerParameters, stdio_client

from mathmind.core.reproducibility import resolve_lean_executable
from mcp import ClientSession


async def test_mcp_stdio_session_tools_resources_lean_and_anti_conflation(
    tmp_path: Path,
) -> None:
    repo_root = Path(__file__).resolve().parents[2]
    db_path = tmp_path / "mcp_e2e.db"
    env = {
        "MATHMIND_LOG_LEVEL": "WARNING",
        "PATH": os.environ.get("PATH", ""),
    }
    if "SYSTEMROOT" in os.environ:
        env["SYSTEMROOT"] = os.environ["SYSTEMROOT"]

    params = StdioServerParameters(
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
        env=env,
    )

    async with stdio_client(params) as (read_stream, write_stream):
        async with ClientSession(read_stream, write_stream) as session:
            init_res = await session.initialize()
            assert init_res.server_info is not None
            assert init_res.server_info.name == "mathmind"

            # 18 tools
            tools_res = await session.list_tools()
            tool_names = {t.name for t in tools_res.tools}
            assert len(tools_res.tools) == 18
            expected_tools = {
                "analyze_structure",
                "search_representations",
                "discover_invariants",
                "transfer_analogy",
                "find_recursive_structure",
                "attack_conjecture",
                "abstract_problem",
                "refine_abstraction",
                "experiment",
                "generate_intermediate_lemmas",
                "rank_reasoning_paths",
                "orchestrate_reasoning",
                "knowledge_search",
                "knowledge_store",
                "knowledge_dependencies",
                "verify_lean",
                "get_job_status",
                "cancel_job",
            }
            assert tool_names == expected_tools

            # 2 resources
            resources_res = await session.list_resources()
            uris = {str(r.uri) for r in resources_res.resources}
            assert {"mathmind://operators/catalog", "mathmind://knowledge/tiers"} <= uris

            cat_res = await session.read_resource("mathmind://operators/catalog")
            cat_json = json.loads(cat_res.contents[0].text)
            assert len(cat_json["operators"]) == 11

            tiers_res = await session.read_resource("mathmind://knowledge/tiers")
            tiers_json = json.loads(tiers_res.contents[0].text)
            assert "VERIFIED_KNOWLEDGE" in tiers_json["tiers"]

            # Operator tool execution
            op_res = await session.call_tool(
                "analyze_structure",
                {"expression": "(x + y)^2", "domain": "expression", "compare_with": "x^2 + 2*x*y + y^2"},
            )
            assert not op_res.is_error, op_res.content
            op_payload = json.loads(op_res.content[0].text)
            assert op_payload["operator_name"] == "analyze_structure"
            assert op_payload["verification_status"] == "CANDIDATE"

            # Structured is_error=True on anti-conflation knowledge_store
            bad_store = await session.call_tool(
                "knowledge_store",
                {
                    "title": "Illegal Promotion",
                    "domain": "algebra",
                    "tier": "VERIFIED_KNOWLEDGE",
                    "verification_status": "CANDIDATE",
                    "statement_text": "x + 1 = 1 + x",
                },
            )
            assert bad_store.is_error is True
            err_text = bad_store.content[0].text
            assert "TIER_PROMOTION_ERROR" in err_text
            json_start = err_text.find("{")
            assert json_start != -1
            err_payload = json.loads(err_text[json_start:])
            assert err_payload["error_code"] == "TIER_PROMOTION_ERROR"

            # Real Lean 4 verification over MCP when Lean 4 is installed
            if resolve_lean_executable() is not None:
                lean_res = await session.call_tool(
                    "verify_lean",
                    {
                        "lean_source": (
                            "theorem mcp_nat_add_zero (n : Nat) : n + 0 = n := by\n"
                            "  exact Nat.add_zero n\n"
                        ),
                        "theorem_name": "mcp_nat_add_zero",
                        "expected_statement": "forall (n : Nat), n + 0 = n",
                    },
                )
                assert not lean_res.is_error, lean_res.content
                lean_payload = json.loads(lean_res.content[0].text)
                assert lean_payload["verified"] is True
                assert lean_payload["statement_matched"] is True
