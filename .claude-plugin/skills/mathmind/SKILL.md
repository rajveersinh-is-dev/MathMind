---
name: mathmind
description: Use when a task needs rigorous computation instead of prose guessing - symbolic structure analysis, representation search, invariant discovery, conjecture testing, abstraction refinement, Lean 4 verification, reasoning-path ranking, or persistent mathematical knowledge memory. Connects to the zero-API-key MathMind MCP server (23 tools on the native Rust server, 18 on the Python fallback; 4 guided prompts, 2 resources).
version: 0.1.0
---

# MathMind - computational mathematics for Claude Code

MathMind is a deterministic mathematical reasoning engine exposed as an MCP
server. It is a **tool**, not another model: the native Rust server runs the
engines in `rust/`, while the Python fallback uses SymPy, NumPy, SciPy,
NetworkX, SQLite and the Lean 4 kernel. Never invent a MathMind result - call a
tool and quote its JSON.

## Connection

- MCP server name: `mathmind` (stdio, configured by the plugin's `.mcp.json`).
- Launch command: `uv run python scripts/launch_mcp.py --no-build --transport stdio` from
  the MathMind repository root. The launcher uses
  `rust/target/release/mathmind-mcp[.exe]` (the 23-tool Rust server) when it already
  exists and otherwise falls back to `python -m mathmind.mcp.server` (the 18-tool
  Python server). The shipped configs pass `--no-build`, which guarantees no
  cold cargo build during the handshake, so build the Rust server explicitly first with
  `cargo build --release -p mathmind-mcp` from `rust/` (or install a release binary
  with `scripts/install.ps1` / `scripts/install.sh`).
  `uv run mathmind-mcp --transport stdio` starts the Python server directly.
  The Rust binary implements `stdio` only; use the Python server for
  `streamable-http` or `sse`.
- **Zero external API keys.** No `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, or other
  provider credential is read. `MATHMIND_LOG_LEVEL=WARNING` is optional.
- Claude Code namespaces the tools as `mcp__mathmind__<tool_name>` (for
  example `mcp__mathmind__attack_conjecture`). Use the bare name when a client
  shows tools without a prefix.
- If the server is not connected, tell the user to approve the `mathmind`
  server from `.mcp.json` (for example with `/mcp`) before continuing.

## Operating rules

1. **Read before writing.** Read `mathmind://operators/catalog` and
   `mathmind://knowledge/tiers` once per session before calling knowledge
   tools. The catalog carries the frozen JSON input schemas.
2. **Compute, do not guess.** For any exact algebra, sequence, invariant,
   matrix, graph or counterexample question, call the matching operator before
   asserting an answer.
3. **Respect the status vocabulary.** Every operator output has
   `verification_status` in `VERIFIED`, `CANDIDATE`, `EXPERIMENTAL`, `REFUTED`,
   `INCONCLUSIVE`, `ERROR`. Only a passing `verify_lean` artifact may be called
   a proof.
4. **Keep provenance.** Return `operation_id`, `reproducibility`, seed and any
   witness/counterexample verbatim when reporting a result.
5. **Use the right tier.** Store work in the tier that matches its evidence
   (see the tier table below). Attempting to conflate tiers raises a structured
   `ToolError`.
6. **Prefer async for heavy runs.** Every operator accepts `async_mode: true`
   plus `budget`, `seed`. It then returns a job id; poll `get_job_status` and
   use `cancel_job` if the user abandons the work.

## The MCP tool surface

The surface depends on which backend the launcher starts:

- **Native Rust server** (`rust/crates/mathmind-mcp`, preferred): **23 MCP tools** - 11 reasoning operators, 9 service tools and 3 composites (`batch_investigate`, `verify_and_store`, `batch_verify_lean`).
- **Python fallback** (`python -m mathmind.mcp.server`): **18 MCP tools** - 11 reasoning operators and 7 service tools. It has no `knowledge_query`, `system_health`, `batch_investigate`, `verify_and_store` or `batch_verify_lean`; use `knowledge_search` and `knowledge_dependencies` for knowledge retrieval.

Both expose the same 4 guided prompts and 2 read-only resources. All 11
operator tools accept optional `budget` (`ResourceBudget`), `async_mode`
(`bool`) and `seed` (`int`, default `20261215`).

Every tool also accepts an optional `verbosity` field: `full` (default) keeps
the complete JSON payload, while `verbosity: "minimal"` trims it to the
decision-relevant fields (status, ids, evidence/witness, suggested next
operations). Start the server with `--compact` to make `minimal` the default
for the session - useful in long agent loops where explanation arrays dominate
the context.

| Tool | Use it for | Important inputs |
| :--- | :--- | :--- |
| `analyze_structure` | Canonical AST/DAG, SHA-256 fingerprint, symmetries, equivalence | `expression`, `domain`, `payload`, `compare_with` |
| `search_representations` | Alternative algebraic/optimization/recurrence/matrix/graph forms with tractability scores | `expression`, `target_forms`, `max_depth` |
| `discover_invariants` | Exact linear, polynomial, modular, matrix, graph or algebraic invariants | `system_type`, `transitions`, `initial_state`, `matrix`, `edges`, `max_degree` |
| `transfer_analogy` | Structural signatures across domains and transferred-claim tests | `source`, `target`, `source_claim` |
| `find_recursive_structure` | Linear recurrences, finite differences, generating functions, fixed points | `sequence`, `expression`, `matrix`, `max_order` |
| `attack_conjecture` | Boundary cases, seeded trials, bounded search, witness minimization | `conjecture`, `domain`, `variables`, `assumptions`, `search_bound`, `trials` |
| `abstract_problem` | Lift objects into algebraic/relational structures, preserving or losing properties | `problem`, `target_structures` |
| `refine_abstraction` | Refine an abstraction from counterexamples or required properties | `problem`, `current_abstraction`, `counterexample`, `required_properties` |
| `experiment` | Seeded symbolic sweeps, numerical evaluation, Monte Carlo, exhaustive search, scaling fits | `expression`, `experiment_type`, `parameters`, `predicate`, `trials` |
| `generate_intermediate_lemmas` | Topologically ordered sub-lemmas with Lean-4-exportable skeletons | `target_statement`, `domain`, `assumptions`, `max_lemmas` |
| `rank_reasoning_paths` | Rank 1-3 step reasoning paths by accuracy, verification yield, cost or balance | `problem`, `candidate_paths`, `objective`, `max_paths` |
| `orchestrate_reasoning` | Adaptive multi-step UCB1 orchestration with learning telemetry | `problem`, `goal`, `max_steps`, `budget`, `seed`, `async_mode` |
| `knowledge_query` | Rust server: hybrid retrieval, or one item plus its dependency DAG when `item_id` is set | `query`, `item_id`, `domain`, `tier`, `verification_status`, `structural_fingerprint`, `features`, `ast_tokens`, `limit` |
| `knowledge_search` | Hybrid fingerprint/feature/AST/text retrieval (Python fallback; Python-era alias also on Rust) | `query`, `domain`, `tier`, `verification_status`, `structural_fingerprint`, `features`, `ast_tokens`, `limit` |
| `knowledge_dependencies` | Ancestor and descendant dependency DAG for an item (Python fallback; alias also on Rust) | `item_id` |
| `knowledge_store` | Persist an item with strict anti-conflation, dedupe and dependency edges | `title`, `domain`, `tier`, `verification_status`, `statement_text`, `verification_artifact_id`, `dependencies`, `on_duplicate` |
| `verify_lean` | 4-stage Lean 4 audit: comment scan, kernel check, axiom audit, elaborated statement match | `lean_source`, `theorem_name`, `expected_statement`, `knowledge_item_id`, `timeout_s` |
| `system_health` | Rust server: version, transport, tool/job/knowledge counts and Lean availability | none |
| `batch_investigate` | Rust server: bounded structure -> representations -> knowledge -> invariants -> conjecture -> lemmas pipeline | `problem`, `depth`, `include_knowledge`, `budget`, `seed` |
| `verify_and_store` | Rust server: 4-stage Lean audit, then store only when it fully passes | `lean_source`, `theorem_name`, `expected_statement`, `title`, `domain`, `knowledge_item_id`, `timeout_s` |
| `batch_verify_lean` | Rust server: verify several Lean 4 snippets in one bounded call, returning one 4-stage artifact per item | Lean verify requests (see `mathmind-mcp schema`), `timeout_s` |
| `get_job_status` | Status, progress, result or error of an async job | `job_id` |
| `cancel_job` | Cancel a pending/running job and terminate its worker | `job_id` |

## The 4 MCP prompts

The server publishes four guided prompts. Invoke them through your client's
prompt menu (Claude Code shows MCP prompts when the client supports them) or by
asking the agent to run the prompt by name with its arguments.

| Prompt | Arguments | What it drives |
| :--- | :--- | :--- |
| `investigate_problem` | `problem` (required), `domain="auto"`, `depth=2` | `analyze_structure` -> `search_representations` -> `knowledge_search` -> `discover_invariants` -> `experiment` -> `generate_intermediate_lemmas` -> `verify_lean` |
| `discover_and_verify_invariant` | `system_description` (required), `system_type="transition"`, `max_degree=2` | `discover_invariants` -> `experiment` -> `attack_conjecture` -> `refine_abstraction` -> `generate_intermediate_lemmas` -> `verify_lean` -> `knowledge_store` |
| `refute_or_repair_conjecture` | `conjecture` (required), `domain="integers"`, `variables=""` | `attack_conjecture` -> minimize the witness -> repair the statement -> `attack_conjecture` again -> `experiment` -> `generate_intermediate_lemmas` -> `knowledge_store` |
| `formalize_and_verify_lean4` | `statement` (required), `theorem_name="main_theorem"` | `generate_intermediate_lemmas` -> write Lean 4 source -> `verify_lean` -> `knowledge_store` (only on success) |

Rules for all four prompts:

- Follow the prompt text returned by the server; it is the authoritative
  workflow for that run.
- Keep every intermediate conclusion attributable: cite the tool, its
  `operation_id`, the seed and the bounds.
- A prompt ends with an evidence-graded summary. `CANDIDATE` and
  `EXPERIMENTAL` are not proofs, and a repaired conjecture is still unproved.
- If the client cannot display MCP prompts, perform the same tool sequence
  manually from the tables above.

## The 2 MCP resources

| URI | Contents |
| :--- | :--- |
| `mathmind://operators/catalog` | All 11 operators and their frozen JSON input schemas. |
| `mathmind://knowledge/tiers` | The four epistemic tiers, allowed verification statuses and the anti-conflation policy. |

## Epistemic tiers

| Tier | Allowed statuses | Meaning |
| :--- | :--- | :--- |
| `VERIFIED_KNOWLEDGE` | `VERIFIED` | Machine-checked Lean 4 artifact only. |
| `CANDIDATE_KNOWLEDGE` | `CANDIDATE` | Plausible, unverified result. |
| `EXPERIMENTAL_EVIDENCE` | `EXPERIMENTAL`, `INCONCLUSIVE` | Numerical or symbolic evidence, not proof. |
| `REJECTED_OR_INVALID_RESULTS` | `REFUTED`, `ERROR` | Counterexample, failed run or invalid input. |

Anti-conflation is enforced by `knowledge_store`: a `VERIFIED_KNOWLEDGE`
entry without a passing Lean artifact is rejected. Do not try to work around
the rejection - lower the tier or run `verify_lean`.

## Reporting results

When you summarize a MathMind call for the user, include:

- the tool name and `operation_id` (or knowledge item id / job id),
- `verification_status` in its exact spelling,
- the seed, and any witness, counterexample or invariant expression,
- the caveat implied by the status (`CANDIDATE` is not a proof, and
  `EXPERIMENTAL` is evidence only).

## Troubleshooting

- **Tool missing**: confirm the `mathmind` MCP server is approved and running;
  it is stdio, so there is no URL or port to configure. The Python fallback has
  no `knowledge_query`, `system_health`, `batch_investigate`, `verify_and_store`
  or `batch_verify_lean`; use `knowledge_search`/`knowledge_dependencies`, or
  build the Rust server.
- **Structured `ToolError`**: the JSON payload contains `error_type`,
  `error_code`, `http_status`, `detail` and `details`. Fix the input rather
  than retrying unchanged.
- **Timeout**: raise `budget.max_wall_time_s` (max 120) or use `async_mode`.
- **Lean unavailable**: `verify_lean` may report an environment error; that is
  not a proof failure. Report it and fall back to `CANDIDATE_KNOWLEDGE`.
