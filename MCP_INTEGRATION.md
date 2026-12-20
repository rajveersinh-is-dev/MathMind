# MathMind MCP Integration Guide

**MathMind** exposes a **Model Context Protocol (MCP 2.3.0)** server in two implementations: the native Rust server at `rust/crates/mathmind-mcp` (preferred by `scripts/launch_mcp.py`; stdio only) and the Python server at `backend/mathmind/mcp/server.py` (fallback, and the only implementation serving `streamable-http`/`sse`) using `from mcp.server.mcpserver import MCPServer`. It is a first-class, **zero-API-key** integration for AI agents: no external model provider key is required by the server, the plugin, or any example in this repository.

---

## 1. Zero-API-Key Configuration

The repository-root [`.mcp.json`](.mcp.json) is the canonical stdio configuration:

```json
{
  "mcpServers": {
    "mathmind": {
      "type": "stdio",
      "command": "uv",
      "args": [
        "run",
        "python",
        "scripts/launch_mcp.py",
        "--no-build",
        "--transport",
        "stdio"
      ],
      "env": {
        "MATHMIND_LOG_LEVEL": "WARNING"
      }
    }
  }
}
```

- `scripts/launch_mcp.py` is the cross-platform launcher used by the shipped configs. It resolves the server in this order:
  1. the native Rust release binary `rust/target/release/mathmind-mcp[.exe]` when it already exists;
  2. the Python server `python -m mathmind.mcp.server`.
  The shipped configs pass `--no-build`, so the launcher never starts a cold cargo build during the MCP handshake (zero cold-start build risk). To use the Rust backend, build it explicitly once: `cargo build --release -p mathmind-mcp` from `rust/` (or run `uv run python scripts/launch_mcp.py --print-command` once with a generous `--build-timeout`).
- The Rust binary is built from the Cargo workspace in `rust/` (see §2) and exposes 23 tools over stdio; the Python server exposes 18 tools and also serves HTTP/SSE.
- `--build-timeout <seconds>` bounds an optional cargo build when one is allowed (default 20). On timeout or build failure the launcher falls back to the Python server. `--no-build` skips the build entirely (used by the shipped configs) and `--print-command` prints the resolved backend and argv as JSON. Unknown arguments (for example `--transport stdio`) are forwarded verbatim to the server.
- When the release binary is absent and cannot be built in time (no cargo, timeout, or build failure), the launcher falls back to the Python server; cargo diagnostics go to stderr, never stdout.
- `mathmind-mcp` is the console script declared in `pyproject.toml` (`mathmind.mcp.server:main`) and remains available for direct Python launches.
- The only environment variable shown is optional logging. There is **no** `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GOOGLE_API_KEY`, or other provider credential anywhere in the configuration.
- `MATHMIND_API_TOKEN` exists only to authenticate **network** transports (`streamable-http`, `sse`); stdio is local trust and ignores it.
- Run `uv sync --dev` once in the repository root so `uv run` resolves the project environment.

---

## 2. Transports & CLI Startup

Entrypoint: `mathmind-mcp` (or `python -m mathmind.mcp.server`); `scripts/launch_mcp.py` wraps both and prefers a native Rust binary when one is available.

| Transport | Command | Notes |
| :--- | :--- | :--- |
| **`stdio`** (default) | `uv run python scripts/launch_mcp.py --no-build --transport stdio` | Launcher: Rust release binary if present, else Python. No cold cargo build (shipped configs pass `--no-build`); build the Rust binary explicitly first if wanted. Logs go strictly to `stderr` so `stdout` carries clean JSON-RPC frames. |
| **`stdio`** (Python only) | `uv run mathmind-mcp --transport stdio` | Bypasses the launcher and always runs the Python server. |
| **`streamable-http`** | `uv run mathmind-mcp --transport streamable-http --host 127.0.0.1 --port 8001` | Endpoint at `http://127.0.0.1:8001/mcp`. |
| **`sse`** | `uv run mathmind-mcp --transport sse --host 127.0.0.1 --port 8001` | Server-Sent Events transport. |

Optional CLI overrides:
- `--db-path <path>`: override `MATHMIND_DB_PATH` for isolated agent sessions.
- `--execution-mode {subprocess,in_process}`: override `MATHMIND_EXECUTION_MODE`.
- `--compact`: make `verbosity: "minimal"` the default for every tool response (see §3).

Prebuilt binaries are also published per release: `scripts/install.ps1` (Windows) and
`scripts/install.sh` (Linux/macOS) download the matching asset, verify it against
`SHA256SUMS.txt`, run `mathmind-mcp health`, and print client snippets. The assets are built by
`.github/workflows/release.yml` for `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`,
`aarch64-apple-darwin` and `x86_64-apple-darwin`.

The native binary also exposes one-shot subcommands:

| Command | Purpose |
| :--- | :--- |
| `mathmind-mcp health` | Compact JSON health snapshot (version, transport, tool/job/knowledge counts, Lean availability). |
| `mathmind-mcp schema` | One compact JSON document describing every tool (input **and** output schemas), every guided prompt and every resource - the machine-readable contract of the whole surface. |
| `mathmind-mcp verify --file proof.lean --theorem main --expected "1 = 1"` | Run the 4-stage Lean audit directly (also accepts a JSON `LeanVerifyRequest`, `--workspace` and `--timeout-s`) and print the artifact as compact JSON; exits 1 when the artifact is not verified. |
| `mathmind-mcp bench --scale 1` | Run the native Rust benchmark suite. |

> **Implementation Note (`mcp==2.3.0`)**: `MCPServer("mathmind", ...)` does not accept `host`/`port` in `__init__`; `server.run(transport="stdio")` takes no host/port arguments, whereas HTTP/SSE transports pass `host` and `port` directly to `server.run(...)`. On the client side, `mcp==2.3.0` uses snake_case attributes (`init_res.server_info`, `tool_res.is_error`).

The native Rust binary implements `stdio` only (`--transport` accepts just `stdio`); `streamable-http` and `sse` are served by the Python server.

### Native Rust workspace (`rust/`)

`rust/` is a Cargo workspace (`resolver = "2"`, edition 2024, `rust-version = "1.85"`) whose `mathmind-mcp` crate implements the MCP server natively:

| Crate | Responsibility |
| :--- | :--- |
| `mathmind-core` | Domain enums, errors, DTOs and the sandboxed exact expression engine. |
| `mathmind-engines` | Native ports of Modules A–H (structure, representations, invariants, analogy, recursion, counterexamples, abstraction, experiments). |
| `mathmind-orchestrator` | Problem classifier, 11 operators, UCB1 learning layer and adaptive orchestration. |
| `mathmind-knowledge` | SQLite tiered knowledge memory, hybrid similarity search and dependency DAG. |
| `mathmind-lean` | 4-stage Lean 4 audit: scanner, statement matching and bounded process execution. |
| `mathmind-mcp` | MCP stdio JSON-RPC server, tool/prompt/resource registries, jobs and CLI. |

Build with `cargo build --release -p mathmind-mcp` from `rust/`. The shipped MCP configs pass `--no-build`, so this explicit build (or a release binary from the GitHub Release installers in `scripts/install.sh` / `scripts/install.ps1`) is what enables the Rust backend; without it the launcher uses the Python server. CI runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` in the `rust-checks` job; the `lean-verification` job additionally runs `cargo test -p mathmind-lean --tests` with a real Lean toolchain on `PATH`, so the Lean-backed Rust tests execute instead of skipping.

---

## 3. Exposed MCP Surface

### Tools: 23 on the Rust server, 18 on the Python server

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

**Orchestrator, Knowledge, Verification, Jobs & Composites (11 on Rust / 7 on Python):**

| Tool | Purpose |
| :--- | :--- |
| `orchestrate_reasoning` | Adaptive multi-step orchestrator with UCB1 learning telemetry. |
| `verify_lean` | 4-stage Lean 4 audit (comment scan, kernel, axioms, elaborated statement match). |
| `knowledge_query` | *Rust only:* hybrid retrieval (SQLite FTS5 text pushdown when available), or one item plus its dependency DAG when `item_id` is set. |
| `knowledge_search` | Hybrid fingerprint + feature cosine + AST Jaccard + text retrieval (Python server; Python-era alias on Rust). |
| `knowledge_dependencies` | Ancestor/descendant dependency DAG for an item (Python server; alias on Rust). |
| `knowledge_store` | Persist an item with strict anti-conflation tiers, dedupe and dependency edges. |
| `system_health` | *Rust only:* version, transport, tool/job/knowledge counts and Lean availability. |
| `batch_investigate` | *Rust only:* bounded structure -> representations -> knowledge -> invariants -> conjecture -> lemmas pipeline. |
| `verify_and_store` | *Rust only:* 4-stage Lean audit, then verified-only storage tied to the artifact id. |
| `batch_verify_lean` | *Rust only:* verify several Lean 4 snippets in one bounded call, returning one 4-stage artifact per item. |
| `get_job_status` | Status, progress, result or error of an async job. |
| `cancel_job` | Cancel a pending/running job and terminate its worker subprocess. |

The Python server exposes the 11 operators plus 7 service tools (`orchestrate_reasoning`, `verify_lean`, `knowledge_search`, `knowledge_dependencies`, `knowledge_store`, `get_job_status`, `cancel_job`) = **18 tools**. The Rust server adds `knowledge_query`, `system_health`, `batch_investigate`, `verify_and_store` and `batch_verify_lean` (9 service tools + 3 composites) = **23 tools**. Both publish the same 4 prompts and 2 resources.

Every tool also accepts `verbosity`: `full` (default) or `minimal`. Minimal responses keep the
status, ids, evidence/witness and suggested next operations while dropping verbose explanation
arrays; `--compact` on `serve` makes it the session default.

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

### Protocol behaviour of the native Rust server

- **Concurrent stdio dispatch.** stdio is newline-delimited JSON-RPC. The reader thread keeps accepting frames while a bounded worker pool (default 4, hard cap 16, pending queue 64) executes ordinary requests, and every response is written through one mutex-protected writer so frames never interleave. Control traffic (`ping`, `get_job_status`, `cancel_job`) and `notifications/cancelled` are handled on the reader thread, so they stay responsive while a long synchronous `tools/call` is running.
- **Cancellation (`notifications/cancelled`).** In-flight request ids are tracked in a cancellation registry; a `notifications/cancelled` notification flips that request's `CancellationToken`, tools check it at their boundaries, and the response of a cancelled request is suppressed, as the MCP specification requires. A request cancelled while still queued never executes.
- **Structured output (`outputSchema`).** Every tool advertises an `outputSchema` and returns `structuredContent` matching it alongside the human-readable text content. Failures return `isError: true` with a structured payload (`error_code`, `message`, `detail`), so clients can branch on the error code without parsing prose.
- **Output verbosity.** Tools accept `verbosity: "minimal"` to trim verbose fields, and `serve --compact` makes that the default. The full payload remains available per call with `verbosity: "full"`.
- **JSON-RPC error codes.** Besides the standard `-32700` (parse), `-32600` (invalid request), `-32601` (method not found), `-32602` (invalid params) and `-32603` (internal), a `resources/read` of an unknown URI returns **`-32002`** (`RESOURCE_NOT_FOUND`, the MCP code) with `data: {"uri": ...}`.

---

## 4. Claude Code (plugin + MCP)

The repository is itself a Claude Code plugin:

| Path | Role |
| :--- | :--- |
| `.claude-plugin/plugin.json` | Plugin manifest (`name: mathmind`, metadata, `mcpServers: ./.mcp.json`). |
| `.claude-plugin/skills/mathmind/SKILL.md` | Skill teaching Claude Code agents the MCP tool surface (23 on the Rust server, 18 on the Python fallback), 4 prompts, 2 resources, tier rules and reporting contract. |
| `.mcp.json` | Zero-key stdio MCP server declaration (launches `scripts/launch_mcp.py`). |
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

The verifier reads `.mcp.json`, rejects credential-shaped environment variables, spawns the configured `scripts/launch_mcp.py` over stdio (Rust binary when available, otherwise the Python server) with a temporary database and `--no-build`, asserts the **exact** tool count selected by `initialize.server_info.name` (23 for the Rust `mathmind-mcp`, 18 for the Python `mathmind`), asserts 2 resources and 4 prompts, invokes every prompt template, runs operators, round-trips a knowledge item, and confirms the anti-conflation guard rejects an invalid `VERIFIED_KNOWLEDGE` promotion.

---

## 5. OpenCode

OpenCode uses the same stdio server plus a project skill at `.opencode/skills/mathmind/SKILL.md`.

1. Merge the `mcp` block from `examples/opencode/opencode.json` into your OpenCode config (project `opencode.json` or `~/.config/opencode/opencode.json`):

```json
{
  "mcp": {
    "mathmind": {
      "type": "local",
      "command": ["uv", "run", "python", "scripts/launch_mcp.py", "--transport", "stdio"],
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
- **MCP agent** (`examples/generic_mcp_client/mcp_client_demo.py`): a standalone `mcp.ClientSession` + `stdio_client` demo that lists the tools (23 on the Rust server, 18 on the Python fallback) and 2 resources, reads both resources, and invokes operators plus Lean verification.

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

            tools = await session.list_tools()          # exact: 23 (Rust) / 18 (Python)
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
- Knowledge bundles carry a `checksum_sha256` for integrity, and may additionally carry an HMAC-SHA256 `signature_hmac_sha256`; `import_bundle_verified` checks that signature in constant time before writing (an empty signing key is rejected). Without a key, a checksum is corruption detection, not authenticity.
- Always report `verification_status`, seed, bounds and witnesses with any result.
