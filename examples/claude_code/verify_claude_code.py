"""Verify the zero-API-key MathMind MCP setup with a real stdio ``ClientSession``.

The script reads the repository-root ``.mcp.json``, checks that it launches
``scripts/launch_mcp.py --transport stdio`` without external API-key variables,
and then performs a live MCP handshake through that launcher. It enumerates
tools/resources/prompts, reads both read-only resources, invokes operators, and
exercises the tiered knowledge memory plus its anti-conflation guard.

The launcher prefers the native Rust server (``rust/crates/mathmind-mcp``) and
falls back to the Python server (``backend/mathmind/mcp``). Both are accepted,
but the tool count must be exact: 23 tools for the Rust server and 18 for the
Python fallback, selected by ``initialize.server_info.name``. The check also
requires the shared core surface and at least one knowledge retrieval surface
(``knowledge_query`` or ``knowledge_search`` plus ``knowledge_dependencies``),
so a regression that drops tools fails instead of passing inside a range.
"""

from __future__ import annotations

import asyncio
import json
import re
import sys
import tempfile
from pathlib import Path
from typing import Any

from mcp.client.stdio import StdioServerParameters, stdio_client

from mcp import ClientSession

OPERATOR_TOOLS = {
    "abstract_problem",
    "analyze_structure",
    "attack_conjecture",
    "discover_invariants",
    "experiment",
    "find_recursive_structure",
    "generate_intermediate_lemmas",
    "rank_reasoning_paths",
    "refine_abstraction",
    "search_representations",
    "transfer_analogy",
}
CORE_SERVICE_TOOLS = {
    "cancel_job",
    "get_job_status",
    "knowledge_store",
    "orchestrate_reasoning",
    "verify_lean",
}
REQUIRED_TOOLS = OPERATOR_TOOLS | CORE_SERVICE_TOOLS
# The Python server exposes knowledge_search + knowledge_dependencies; the
# unified Rust server also exposes knowledge_query (search or fetch by id).
SPLIT_KNOWLEDGE_TOOLS = {"knowledge_search", "knowledge_dependencies"}
UNIFIED_KNOWLEDGE_TOOL = "knowledge_query"
# Batch Lean verification is a Rust-only composite; the Python fallback has no
# equivalent, so it is required only from the native server.
RUST_ONLY_TOOLS = {"batch_verify_lean"}
# Exact surfaces: 23 = unified Rust server (11 operators + 9 service tools +
# 3 composites), 18 = Python fallback (11 operators + 7 service tools). The
# server name from `initialize` selects which count is required.
EXPECTED_TOOL_COUNTS = {"mathmind-mcp": 23, "mathmind": 18}
EXPECTED_RESOURCES = {
    "mathmind://knowledge/tiers",
    "mathmind://operators/catalog",
}
EXPECTED_TIERS = {
    "CANDIDATE_KNOWLEDGE",
    "EXPERIMENTAL_EVIDENCE",
    "REJECTED_OR_INVALID_RESULTS",
    "VERIFIED_KNOWLEDGE",
}
EXPECTED_PROMPTS = {
    "discover_and_verify_invariant",
    "formalize_and_verify_lean4",
    "investigate_problem",
    "refute_or_repair_conjecture",
}
PROMPT_ARGUMENTS = {
    "discover_and_verify_invariant": {
        "system_description": "x -> x + 1, y -> y - 1",
        "system_type": "transition",
    },
    "formalize_and_verify_lean4": {
        "statement": "forall n : Nat, n + 0 = n",
        "theorem_name": "add_zero_demo",
    },
    "investigate_problem": {"problem": "Every odd square is congruent to 1 mod 8"},
    "refute_or_repair_conjecture": {
        "conjecture": "n^2 - n + 41 is prime",
        "domain": "naturals",
    },
}
CREDENTIAL_KEY = re.compile(r"(API[_-]?KEY|TOKEN|SECRET|PASSWORD|CREDENTIAL)", re.IGNORECASE)
# The Python server advertises "mathmind"; the Rust binary "mathmind-mcp".
SERVER_NAMES = {"mathmind", "mathmind-mcp"}


def load_config(repo_root: Path) -> dict[str, Any]:
    """Load and validate the root ``.mcp.json`` entry for the mathmind server."""
    config_path = repo_root / ".mcp.json"
    config = json.loads(config_path.read_text(encoding="utf-8"))
    entry = config["mcpServers"]["mathmind"]

    assert entry["command"] == "uv", entry
    assert entry["args"][:1] == ["run"], entry
    assert any(arg.endswith("launch_mcp.py") for arg in entry["args"]), entry
    transport_idx = entry["args"].index("--transport")
    assert entry["args"][transport_idx + 1] == "stdio", entry

    env = entry.get("env") or {}
    leaked = sorted(key for key in env if CREDENTIAL_KEY.search(key))
    assert not leaked, f"External API-key variables must not be required: {leaked}"
    return entry


def check_tool_surface(tools: set[str], server_name: str) -> str:
    """Assert the exact surface for the server and return the knowledge one."""
    missing = sorted(REQUIRED_TOOLS - tools)
    assert not missing, f"Missing core tools: {missing}"
    expected = EXPECTED_TOOL_COUNTS[server_name]
    assert len(tools) == expected, (
        f"Expected exactly {expected} tools from {server_name}, got "
        f"{len(tools)}: {sorted(tools)}"
    )
    if server_name == "mathmind-mcp":
        rust_missing = sorted(RUST_ONLY_TOOLS - tools)
        assert not rust_missing, f"Missing Rust-only tools: {rust_missing}"
    if SPLIT_KNOWLEDGE_TOOLS <= tools:
        return "knowledge_search+knowledge_dependencies"
    assert UNIFIED_KNOWLEDGE_TOOL in tools, (
        f"Need {sorted(SPLIT_KNOWLEDGE_TOOLS)} or {UNIFIED_KNOWLEDGE_TOOL}: {sorted(tools)}"
    )
    return UNIFIED_KNOWLEDGE_TOOL


async def verify() -> None:
    repo_root = Path(__file__).resolve().parents[2]
    entry = load_config(repo_root)

    skill_path = repo_root / ".claude-plugin" / "skills" / "mathmind" / "SKILL.md"
    skill_text = skill_path.read_text(encoding="utf-8")
    missing_prompts = [name for name in EXPECTED_PROMPTS if f"`{name}`" not in skill_text]
    assert not missing_prompts, f"Skill is missing MCP prompts: {missing_prompts}"

    args = entry["args"]
    launcher_idx = next(
        index for index, part in enumerate(args) if part.endswith("launch_mcp.py")
    )
    # Mirror examples/opencode/verify_opencode.py: spawn the configured
    # launcher, skip the optional cargo build, and forward only flags the Rust
    # and Python servers both understand (--transport, --db-path).
    transport_idx = args.index("--transport")
    transport_args = args[transport_idx : transport_idx + 2]

    with tempfile.TemporaryDirectory(prefix="mathmind_claude_code_") as tmp_dir:
        db_path = str(Path(tmp_dir) / "claude_code_verify.db")
        params = StdioServerParameters(
            command=sys.executable,
            args=[args[launcher_idx], *transport_args, "--no-build", "--db-path", db_path],
            cwd=str(repo_root),
            env=entry.get("env"),
        )

        async with stdio_client(params) as (read_stream, write_stream):
            async with ClientSession(read_stream, write_stream) as session:
                init = await session.initialize()
                assert init.server_info is not None
                assert init.server_info.name in SERVER_NAMES, init.server_info

                tools = {tool.name for tool in (await session.list_tools()).tools}
                knowledge_surface = check_tool_surface(tools, init.server_info.name)

                resources = {str(r.uri) for r in (await session.list_resources()).resources}
                assert EXPECTED_RESOURCES <= resources, resources

                prompts = [prompt.name for prompt in (await session.list_prompts()).prompts]
                assert set(prompts) == EXPECTED_PROMPTS, prompts
                for prompt_name in sorted(EXPECTED_PROMPTS):
                    prompt_result = await session.get_prompt(
                        prompt_name, PROMPT_ARGUMENTS[prompt_name]
                    )
                    assert prompt_result.messages, prompt_name

                catalog = json.loads(
                    (await session.read_resource("mathmind://operators/catalog")).contents[0].text
                )
                assert len(catalog["operators"]) == 11, catalog

                tiers = json.loads(
                    (await session.read_resource("mathmind://knowledge/tiers")).contents[0].text
                )
                assert set(tiers["tiers"]) == EXPECTED_TIERS, tiers

                structure_res = await session.call_tool(
                    "analyze_structure",
                    {
                        "expression": "(x + 1)^2 - (x^2 + 2*x + 1)",
                        "domain": "expression",
                        "compare_with": "0",
                    },
                )
                assert not structure_res.is_error, structure_res.content
                structure = json.loads(structure_res.content[0].text)

                invariant_res = await session.call_tool(
                    "discover_invariants",
                    {
                        "system_type": "transition",
                        "transitions": {"x": "x + 1", "y": "y - 1"},
                        "initial_state": {"x": 0, "y": 10},
                        "max_degree": 2,
                    },
                )
                assert not invariant_res.is_error, invariant_res.content

                store_res = await session.call_tool(
                    "knowledge_store",
                    {
                        "title": "Claude Code MCP verification",
                        "domain": "algebra",
                        "tier": "CANDIDATE_KNOWLEDGE",
                        "verification_status": "CANDIDATE",
                        "statement_text": "(x + 1)^2 = x^2 + 2*x + 1",
                    },
                )
                assert not store_res.is_error, store_res.content
                stored = json.loads(store_res.content[0].text)

                if "knowledge_search" in tools:
                    search_res = await session.call_tool(
                        "knowledge_search", {"query": "(x + 1)^2", "limit": 5}
                    )
                else:
                    search_res = await session.call_tool(
                        "knowledge_query", {"query": "(x + 1)^2", "limit": 5}
                    )
                assert not search_res.is_error, search_res.content
                assert json.loads(search_res.content[0].text)["total"] >= 1

                if "knowledge_dependencies" in tools:
                    deps_res = await session.call_tool(
                        "knowledge_dependencies", {"item_id": stored["id"]}
                    )
                else:
                    deps_res = await session.call_tool(
                        "knowledge_query", {"item_id": stored["id"]}
                    )
                assert not deps_res.is_error, deps_res.content

                bad_store_res = await session.call_tool(
                    "knowledge_store",
                    {
                        "title": "Invalid tier promotion",
                        "domain": "algebra",
                        "tier": "VERIFIED_KNOWLEDGE",
                        "verification_status": "CANDIDATE",
                        "statement_text": "x + y = 10",
                    },
                )
                assert bad_store_res.is_error, "Anti-conflation guard must reject this promotion"

                print(
                    "[claude-code] Verified "
                    f"{len(tools)} MCP tools ({knowledge_surface}), "
                    f"{len(resources)} resources, {len(prompts)} guided prompts; "
                    f"structure={structure['verification_status']}; "
                    f"stored={stored['id']} ({stored['tier']})."
                )


if __name__ == "__main__":
    asyncio.run(verify())
