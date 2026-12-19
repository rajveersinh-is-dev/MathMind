# MathMind MCP Integration Guide

**MathMind** exposes a **Model Context Protocol (MCP 2.3.0)** server implemented in `backend/mathmind/mcp/server.py` using `from mcp.server.mcpserver import MCPServer`. It is a first-class, **zero-API-key** integration for AI agents: no external model provider key is required by the server, the plugin, or any example in this repository.

---

## 1. Zero-API-Key Configuration

The repository-root [`.mcp.json`](.mcp.json) is the canonical stdio configuration:

```json
{
  "mcpServers": {
    "mathmind": {
      "type": "stdio",
      "command": "uv",
      "args": ["run", "mathmind-mcp", "--transport", "stdio"],
      "env": {
        "MATHMIND_LOG_LEVEL": "WARNING"
      }
    }
  }
}
```

- `mathmind-mcp` is the console script declared in `pyproject.toml` (`mathmind.mcp.server:main`).
- The only environment variable shown is optional logging. There is **no** `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GOOGLE_API_KEY`, or other provider credential anywhere in the configuration.
- `MATHMIND_API_TOKEN` exists only to authenticate **network** transports (`streamable-http`, `sse`); stdio is local trust and ignores it.
- Run `uv sync --dev` once in the repository root so `uv run` resolves the project environment.

---

## 2. Transports & CLI Startup

Entrypoint: `mathmind-mcp` (or `python -m mathmind.mcp.server`).

| Transport | Command | Notes |
| :--- | :--- | :--- |
| **`stdio`** (default) | `uv run mathmind-mcp --transport stdio` | Logs go strictly to `stderr` so `stdout` carries clean JSON-RPC frames. |
| **`streamable-http`** | `uv run mathmind-mcp --transport streamable-http --host 127.0.0.1 --port 8001` | Endpoint at `http://127.0.0.1:8001/mcp`. |
| **`sse`** | `uv run mathmind-mcp --transport sse --host 127.0.0.1 --port 8001` | Server-Sent Events transport. |

Optional CLI overrides:
- `--db-path <path>`: override `MATHMIND_DB_PATH` for isolated agent sessions.
- `--execution-mode {subprocess,in_process}`: override `MATHMIND_EXECUTION_MODE`.

> **Implementation Note (`mcp==2.3.0`)**: `MCPServer("mathmind", ...)` does not accept `host`/`port` in `__init__`; `server.run(transport="stdio")` takes no host/port arguments, whereas HTTP/SSE transports pass `host` and `port` directly to `server.run(...)`. On the client side, `mcp==2.3.0` uses snake_case attributes (`init_res.server_info`, `tool_res.is_error`).

---

## 3. Exposed MCP Surface

### 18 Tools

**11 Reasoning Operators** (each also accepts `budget`, `async_mode`, `seed`):

| Tool | Purpose |
| :--- | :--- |
| `analyze_structure` | Canonical AST/DAG, SHA-256 fingerprint, symmetries, equivalence. |
| `search_representations` | Alternative algebraic/optimization/recurrence/matrix/graph forms with tractability scores. |
| `discover_invariants` | Exact linear, polynomial, modular, matrix, graph or algebraic invariants. |
| `transfer_analogy` | Cross-domain structural signatures and transferred-claim validation. |
| `find_recursive_structure` | Linear recurrences, finite differences, generating functions, fixed points. |
| `attack_conjecture` | Boundary cases, seeded trials, bounded search, witness minimization. |
| `abstract_problem` | Lift concrete objects into algebraic/relational structures. |
| `refine_abstraction` | Refine an abstraction from counterexamples or required properties. |
| `experiment` | Seeded symbolic sweeps, numerical evaluation, Monte Carlo, exhaustive search, scaling fits. |
| `generate_intermediate_lemmas` | Topologically ordered sub-lemmas with Lean-4-exportable skeletons. |
| `rank_reasoning_paths` | Deterministic 1-3 step path ranking by accuracy, verification yield, cost or balance. |

**Orchestrator, Knowledge, Verification & Jobs (7):**

| Tool | Purpose |
| :--- | :--- |
| `orchestrate_reasoning` | Adaptive multi-step orchestrator with UCB1 learning telemetry. |
| `knowledge_search` | Hybrid fingerprint + feature cosine + AST Jaccard + text retrieval. |
| `knowledge_store` | Persist an item with strict anti-conflation tiers, dedupe and dependency edges. |
| `knowledge_dependencies` | Ancestor/descendant dependency DAG for an item. |
| `verify_lean` | 4-stage Lean 4 audit (comment scan, kernel, axioms, elaborated statement match). |
| `get_job_status` | Status, progress, result or error of an async job. |
| `cancel_job` | Cancel a pending/running job and terminate its worker subprocess. |

### 4 Guided Prompts

Prompts are server-provided workflow templates. Fetch them with `get_prompt` (or the client's prompt menu) and pass the arguments:

| Prompt | Arguments | Workflow |
| :--- | :--- | :--- |
| `investigate_problem` | `problem` (required), `domain="auto"`, `depth=2` | Structure analysis, representation search, prior-knowledge retrieval, invariant discovery, seeded experiments, lemma generation, Lean check. |
| `discover_and_verify_invariant` | `system_description` (required), `system_type="transition"`, `max_degree=2` | Invariant discovery, stress-testing, conjecture attack, abstraction refinement, Lean verification, tiered storage. |
| `refute_or_repair_conjecture` | `conjecture` (required), `domain="integers"`, `variables=""` | Conjecture attack, witness minimization, statement repair, re-testing, evidence storage. |
| `formalize_and_verify_lean4` | `statement` (required), `theorem_name="main_theorem"` | Lemma decomposition, Lean 4 source drafting, 4-stage kernel audit, verified-only storage. |

### 2 Read-Only Resources

1. `mathmind://operators/catalog` (`application/json`) - catalog of all 11 reasoning operators and their frozen JSON input schemas.
2. `mathmind://knowledge/tiers` (`application/json`) - epistemic storage tiers, permitted `VerificationStatus` mappings, and the anti-conflation policy.

---

## 4. Claude Code (plugin + MCP)

The repository is itself a Claude Code plugin:

| Path | Role |
| :--- | :--- |
| `.claude-plugin/plugin.json` | Plugin manifest (`name: mathmind`, metadata, `mcpServers: ./.mcp.json`). |
| `.claude-plugin/skills/mathmind/SKILL.md` | Skill teaching Claude Code agents the 18 tools, 4 prompts, 2 resources, tier rules and reporting contract. |
| `.mcp.json` | Zero-key stdio MCP server declaration. |
| `examples/claude_code/` | Example config, README and live verification script. |

Setup:

1. From the MathMind repository root, run `uv sync --dev`.
2. Start Claude Code in the repository root. It reads the project `.mcp.json`; approve the `mathmind` server when prompted (or manage it with `/mcp`).
3. Or load the plugin explicitly for a session:

```powershell
claude --plugin-dir .
```

4. Verify the whole path end-to-end:

```powershell
uv run python examples/claude_code/verify_claude_code.py
```

The verifier reads `.mcp.json`, rejects credential-shaped environment variables, spawns `mathmind.mcp.server` over stdio with a temporary database, asserts all 18 tools, 2 resources and 4 prompts, invokes every prompt template, runs operators, round-trips a knowledge item, and confirms the anti-conflation guard rejects an invalid `VERIFIED_KNOWLEDGE` promotion.

---

## 5. OpenCode

OpenCode uses the same stdio server plus a project skill at `.opencode/skills/mathmind/SKILL.md`.

1. Merge the `mcp` block from `examples/opencode/opencode.json` into your OpenCode config (project `opencode.json` or `~/.config/opencode/opencode.json`):

```json
{
  "mcp": {
    "mathmind": {
      "type": "local",
      "command": ["uv", "run", "python", "-m", "mathmind.mcp.server", "--transport", "stdio"],
      "enabled": true,
      "environment": { "MATHMIND_LOG_LEVEL": "WARNING" }
    }
  }
}
```

2. Keep the skill at `.opencode/skills/mathmind/SKILL.md` so OpenCode agents load it automatically.
3. Verify:

```powershell
uv run python examples/opencode/verify_opencode.py
```

Newer OpenCode releases may nest local servers under `"mcp": { "servers": { ... } }`; use the shape your installed version expects. The server entry itself (`command`, `environment`, no API key) is unchanged.

---

## 6. Antigravity

1. Merge `examples/antigravity/mcp_config.json` into `~/.gemini/antigravity/mcp_config.json` (or run Antigravity with the MathMind repository as its workspace):

```json
{
  "mcpServers": {
    "mathmind": {
      "command": "uv",
      "args": ["run", "python", "-m", "mathmind.mcp.server", "--transport", "stdio"],
      "env": { "MATHMIND_LOG_LEVEL": "WARNING" }
    }
  }
}
```

2. Verify:

```powershell
uv run python examples/antigravity/verify_antigravity.py
```

---

## 7. Python Agents

Two patterns are available:

- **REST agent** (`examples/python_agent/agent_workflow.py`): uses `httpx`/`FastAPI TestClient` against the API for structure analysis, invariants, conjecture attack, Lean verification and knowledge storage.
- **MCP agent** (`examples/generic_mcp_client/mcp_client_demo.py`): a standalone `mcp.ClientSession` + `stdio_client` demo that lists all 18 tools and 2 resources, reads both resources, and invokes operators plus Lean verification.

```powershell
uv run python examples/python_agent/agent_workflow.py
uv run python examples/generic_mcp_client/mcp_client_demo.py
```

### Minimal `mcp.ClientSession` (`stdio`) Example

```python
import asyncio
import json
import sys

from mcp.client.stdio import StdioServerParameters, stdio_client

from mcp import ClientSession


async def main() -> None:
    params = StdioServerParameters(
        command=sys.executable,
        args=["-m", "mathmind.mcp.server", "--transport", "stdio"],
        env={"MATHMIND_LOG_LEVEL": "WARNING"},
    )
    async with stdio_client(params) as (read_stream, write_stream):
        async with ClientSession(read_stream, write_stream) as session:
            await session.initialize()

            tools = await session.list_tools()          # 18 tools
            prompts = await session.list_prompts()      # 4 guided prompts
            resources = await session.list_resources()  # 2 read-only resources

            prompt = await session.get_prompt(
                "refute_or_repair_conjecture",
                {"conjecture": "n^2 - n + 41 is prime", "domain": "naturals"},
            )
            print(prompt.messages[0].content.text)

            res = await session.call_tool(
                "attack_conjecture",
                {"conjecture": "n^2 - n + 41 is prime", "domain": "naturals", "search_bound": 45},
            )
            print(json.loads(res.content[0].text)["verification_status"])  # REFUTED


asyncio.run(main())
```

---

## 8. Cursor (same `.mcp.json` shape)

Cursor reads `mcpServers` from `.cursor/mcp.json`. Copy the `mathmind` entry from the root `.mcp.json` unchanged; stdio needs no URL, header or API key.

---

## 9. Ready-to-Run Agent Examples (`examples/`)

| Client | Config / Script | Verification Command |
| :--- | :--- | :--- |
| **Claude Code** | `.mcp.json`, `.claude-plugin/plugin.json`, `examples/claude_code/.mcp.json` | `uv run python examples/claude_code/verify_claude_code.py` |
| **OpenCode** | `examples/opencode/opencode.json`, `examples/opencode/verify_opencode.py` | `uv run python examples/opencode/verify_opencode.py` |
| **Antigravity** | `examples/antigravity/mcp_config.json`, `examples/antigravity/verify_antigravity.py` | `uv run python examples/antigravity/verify_antigravity.py` |
| **Python Agent** | `examples/python_agent/agent_workflow.py` | `uv run python examples/python_agent/agent_workflow.py` |
| **Generic MCP Client** | `examples/generic_mcp_client/mcp_client_demo.py` | `uv run python examples/generic_mcp_client/mcp_client_demo.py` |

---

## 10. Trust & Evidence Rules

- `VERIFIED_KNOWLEDGE` requires `VerificationStatus.VERIFIED` **and** a non-null `verification_artifact_id` from a passing `verify_lean` run (`exit_code=0`, `has_sorry=False`, `unintended_axioms=[]`, `forbidden_constructs=[]`, `statement_matched=True`).
- `CANDIDATE_KNOWLEDGE` is unverified work; `EXPERIMENTAL_EVIDENCE` is computational evidence only; `REJECTED_OR_INVALID_RESULTS` holds refutations and errors.
- `knowledge_store` raises a structured `ToolError` (`TIER_PROMOTION_ERROR`, HTTP 422) on tier/status mismatch. Agents must fix the tier or run `verify_lean`, never bypass the guard.
- Always report `verification_status`, seed, bounds and witnesses with any result.
