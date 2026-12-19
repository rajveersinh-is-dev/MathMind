# MathMind MCP Integration Guide

**MathMind** exposes a **Model Context Protocol (MCP 2.3.0)** server implemented in `backend/mathmind/mcp/server.py` using `from mcp.server.mcpserver import MCPServer`.

---

## 1. Transports & CLI Startup

Entrypoint: `mathmind-mcp` (or `python -m mathmind.mcp.server`).

| Transport | Command | Notes |
| :--- | :--- | :--- |
| **`stdio`** (default) | `uv run mathmind-mcp --transport stdio` | Logs are directed strictly to `stderr` so `stdout` carries clean JSON-RPC frames. |
| **`streamable-http`** | `uv run mathmind-mcp --transport streamable-http --host 127.0.0.1 --port 8001` | Endpoint at `http://127.0.0.1:8001/mcp`. |
| **`sse`** | `uv run mathmind-mcp --transport sse --host 127.0.0.1 --port 8001` | Server-Sent Events transport. |

Optional CLI overrides:
- `--db-path <path>`: Override `MATHMIND_DB_PATH` for isolated agent sessions.
- `--execution-mode {subprocess,in_process}`: Override `MATHMIND_EXECUTION_MODE`.

> **Implementation Note (`mcp==2.3.0`)**: `MCPServer("mathmind", ...)` does not accept `host`/`port` in `__init__`; `server.run(transport="stdio")` takes no host/port arguments, whereas HTTP/SSE transports pass `host` and `port` directly to `server.run(...)`. On the client side, `mcp==2.3.0` uses snake_case attributes (`init_res.server_info`, `tool_res.is_error`).

---

## 2. Exposed MCP Tools (18) & Resources (2)

### Read-Only Resources
1. `mathmind://operators/catalog` (`application/json`) — Catalog of all 11 standardized reasoning operators and their frozen JSON input schemas.
2. `mathmind://knowledge/tiers` (`application/json`) — Epistemic storage tiers, permitted `VerificationStatus` mappings, and anti-conflation policy.

### Reasoning Operator Tools (11)
1. `analyze_structure`
2. `search_representations`
3. `discover_invariants`
4. `transfer_analogy`
5. `find_recursive_structure`
6. `attack_conjecture`
7. `abstract_problem`
8. `refine_abstraction`
9. `experiment`
10. `generate_intermediate_lemmas`
11. `rank_reasoning_paths`

All 11 operator tools accept optional `budget` (`ResourceBudget`), `async_mode` (`bool`, returning `JobSubmittedResponse` when `true`), and `seed` (`int | None = 20261215`).

### Orchestrator, Knowledge, Verification & Job Tools (7)
12. `orchestrate_reasoning` — Run the adaptive multi-step orchestrator (`problem`, `goal`, `max_steps`, `budget`, `seed`, `async_mode`).
13. `knowledge_search` — Hybrid retrieval (`query`, `domain`, `tier`, `verification_status`, `structural_fingerprint`, `features`, `ast_tokens`, `limit`).
14. `knowledge_store` — Store a knowledge item with strict anti-conflation enforcement (`TierPromotionError` raised as structured JSON `ToolError`).
15. `knowledge_dependencies` — Retrieve ancestor and descendant dependency DAG for `item_id`.
16. `verify_lean` — Run the 4-stage Lean 4 formal verification audit (`lean_source`, `theorem_name`, `expected_statement`, `knowledge_item_id`, `timeout_s`).
17. `get_job_status` — Query async job status and output/error (`job_id`).
18. `cancel_job` — Cancel a pending/running async job and terminate its worker subprocess (`job_id`).

---

## 3. Ready-to-Run Agent Examples (`examples/`)

| Client | Config / Script | Verification Command |
| :--- | :--- | :--- |
| **OpenCode** | `examples/opencode/opencode.json`, `examples/opencode/verify_opencode.py` | `uv run python examples/opencode/verify_opencode.py` |
| **Antigravity** | `examples/antigravity/mcp_config.json`, `examples/antigravity/verify_antigravity.py` | `uv run python examples/antigravity/verify_antigravity.py` |
| **Python Agent** | `examples/python_agent/agent_workflow.py` | `uv run python examples/python_agent/agent_workflow.py` |
| **Generic MCP Client** | `examples/generic_mcp_client/mcp_client_demo.py` | `uv run python examples/generic_mcp_client/mcp_client_demo.py` |

### Minimal `mcp.ClientSession` (`stdio`) Example

```python
import asyncio
import json
import sys
from mcp import ClientSession
from mcp.client.stdio import StdioServerParameters, stdio_client

async def main() -> None:
    params = StdioServerParameters(
        command=sys.executable,
        args=["-m", "mathmind.mcp.server", "--transport", "stdio"],
        env={"MATHMIND_LOG_LEVEL": "WARNING"},
    )
    async with stdio_client(params) as (read_stream, write_stream):
        async with ClientSession(read_stream, write_stream) as session:
            await session.initialize()
            res = await session.call_tool(
                "attack_conjecture",
                {"conjecture": "n^2 - n + 41 is prime", "domain": "naturals", "search_bound": 45},
            )
            print(json.loads(res.content[0].text)["verification_status"])  # REFUTED

asyncio.run(main())
```
