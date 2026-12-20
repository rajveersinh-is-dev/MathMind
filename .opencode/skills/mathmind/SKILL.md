---
name: mathmind
description: Use MathMind as a zero-API-key computational mathematics tool in OpenCode - symbolic structure analysis, representation search, invariant discovery, conjecture refutation, abstraction refinement, Lean 4 verification, reasoning-path ranking, and persistent knowledge memory through its MCP server (23 tools on the native Rust server, 18 on the Python fallback; 4 guided prompts, 2 resources).
---

# MathMind - computational mathematics in OpenCode

MathMind is a deterministic reasoning engine exposed over MCP. It is a tool
you call, not a model you imitate: the native Rust server runs the engines in
`rust/`, and the Python fallback uses SymPy, NumPy, SciPy, NetworkX, SQLite or
the Lean 4 kernel. Use it whenever a mathematical claim can be computed,
checked or formalized instead of guessed.

## When to use it

- Exact algebra, canonical forms, fingerprints or equivalence checks.
- Alternative representations of an expression or optimization problem.
- Invariant discovery for recurrences, transitions, matrices or graphs.
- Testing or refuting a conjecture, with a minimal witness.
- Sequence/recurrence identification and generating functions.
- Abstraction, axiom refinement and cross-domain analogy.
- Seeded experiments, Monte Carlo trials or asymptotic scaling fits.
- Lean 4 proof verification and tiered knowledge storage/retrieval.

## Connection

- MCP server name: `mathmind` (stdio).
- This skill lives at `.opencode/skills/mathmind/SKILL.md`; the server config
  lives in the project's OpenCode MCP settings (see
  `examples/opencode/opencode.json`) and launches
  `uv run python scripts/launch_mcp.py --transport stdio`.
- `scripts/launch_mcp.py` prefers the native Rust release binary
  (`rust/target/release/mathmind-mcp[.exe]`, the 23-tool server) when it exists
  and otherwise falls back to `python -m mathmind.mcp.server` (the 18-tool
  server). The shipped configs pass `--no-build`, so a handshake never triggers
  a cold cargo build; build the Rust
  server explicitly with `cargo build --release -p mathmind-mcp` from `rust/`,
  or install a release binary with `scripts/install.ps1` / `scripts/install.sh`.
  `uv run mathmind-mcp --transport stdio` starts the Python server directly.
  The Rust binary implements `stdio` only; the Python server also serves
  `streamable-http` and `sse`. Start the server with `--compact` (or pass
  `verbosity: "minimal"` per call) to trim verbose tool output.
- **Zero external API keys.** MathMind needs no provider credential. Optional
  knobs: `MATHMIND_LOG_LEVEL`, `MATHMIND_DB_PATH`, `MATHMIND_EXECUTION_MODE`.
- Tool names come from the `mathmind` MCP server; OpenCode may display them
  with a server prefix. Use the bare names below in prose.
- Sanity check the connection with:
  `uv run python examples/opencode/verify_opencode.py`

## Non-negotiable rules

1. Read `mathmind://operators/catalog` and `mathmind://knowledge/tiers` before
   the first knowledge call of a session.
2. Compute before asserting. If a tool can answer the question exactly, call
   it instead of reasoning from memory.
3. Preserve `verification_status`, `operation_id`, `reproducibility`, seeds and
   witnesses in your report.
4. `CANDIDATE` is not a proof. Only a passing `verify_lean` artifact supports
   `VERIFIED`.
5. Store results in the tier that matches the evidence; never relabel
   experimental or refuted work as verified.
6. Use `async_mode: true` for heavy jobs, then `get_job_status`; call
   `cancel_job` when abandoning one.

## The MCP tool surface

The surface depends on which backend the launcher starts:

- **Native Rust server** (`rust/crates/mathmind-mcp`, preferred): **23 MCP tools** - 11 reasoning operators, 9 service tools and 3 composites (`batch_investigate`, `verify_and_store`, `batch_verify_lean`).
- **Python fallback** (`python -m mathmind.mcp.server`): **18 MCP tools** - 11 reasoning operators and 7 service tools. It has no `knowledge_query`, `system_health`, `batch_investigate`, `verify_and_store` or `batch_verify_lean`; use `knowledge_search` and `knowledge_dependencies` for knowledge retrieval.

Both expose the same 4 guided prompts and 2 read-only resources. All 11
operator tools also accept `budget` (`ResourceBudget`), `async_mode` (`bool`)
and `seed` (`int`, default `20261215`).

Every tool additionally accepts `verbosity`: `full` (default) or `minimal`.
Minimal output keeps the status, ids, evidence/witness and suggested next
operations and drops the verbose explanation arrays; the server flag
`--compact` makes it the session default.

| Tool | Purpose | Main inputs |
| :--- | :--- | :--- |
| `analyze_structure` | Canonical AST/DAG, SHA-256 fingerprint, symmetries, equivalence | `expression`, `domain`, `payload`, `compare_with` |
| `search_representations` | Alternative forms with tractability scoring | `expression`, `target_forms`, `max_depth` |
| `discover_invariants` | Exact linear/polynomial/modular/matrix/graph invariants | `system_type`, `transitions`, `initial_state`, `matrix`, `edges`, `max_degree` |
| `transfer_analogy` | Cross-domain structural signatures and transferred claims | `source`, `target`, `source_claim` |
| `find_recursive_structure` | Recurrences, finite differences, generating functions, fixed points | `sequence`, `expression`, `matrix`, `max_order` |
| `attack_conjecture` | Boundary cases, seeded trials, bounded search, witness minimization | `conjecture`, `domain`, `variables`, `assumptions`, `search_bound`, `trials` |
| `abstract_problem` | Lift concrete objects into algebraic/relational structures | `problem`, `target_structures` |
| `refine_abstraction` | Refine an abstraction from counterexamples or required properties | `problem`, `current_abstraction`, `counterexample`, `required_properties` |
| `experiment` | Symbolic sweeps, numerical eval, Monte Carlo, exhaustive search, scaling fits | `expression`, `experiment_type`, `parameters`, `predicate`, `trials` |
| `generate_intermediate_lemmas` | Topologically ordered sub-lemmas with Lean skeletons | `target_statement`, `domain`, `assumptions`, `max_lemmas` |
| `rank_reasoning_paths` | Rank 1-3 step paths by accuracy/verification yield/cost | `problem`, `candidate_paths`, `objective`, `max_paths` |
| `orchestrate_reasoning` | Adaptive multi-step UCB1 orchestration | `problem`, `goal`, `max_steps`, `budget`, `seed`, `async_mode` |
| `knowledge_query` | Rust server: hybrid retrieval, or one item plus its dependency DAG when `item_id` is set | `query`, `item_id`, `domain`, `tier`, `verification_status`, `structural_fingerprint`, `features`, `ast_tokens`, `limit` |
| `knowledge_search` | Hybrid retrieval (Python fallback; Python-era alias also on Rust) | `query`, `domain`, `tier`, `verification_status`, `structural_fingerprint`, `features`, `ast_tokens`, `limit` |
| `knowledge_dependencies` | Ancestor/descendant dependency DAG (Python fallback; alias also on Rust) | `item_id` |
| `knowledge_store` | Persist with anti-conflation, dedupe and dependency edges | `title`, `domain`, `tier`, `verification_status`, `statement_text`, `verification_artifact_id`, `dependencies`, `on_duplicate` |
| `verify_lean` | 4-stage Lean 4 audit (comments, kernel, axioms, statement match) | `lean_source`, `theorem_name`, `expected_statement`, `knowledge_item_id`, `timeout_s` |
| `system_health` | Rust server: version, transport, tool/job/knowledge counts and Lean availability | none |
| `batch_investigate` | Rust server: bounded structure -> representations -> knowledge -> invariants -> conjecture -> lemmas pipeline | `problem`, `depth`, `include_knowledge`, `budget`, `seed` |
| `verify_and_store` | Rust server: 4-stage Lean audit, then store only when it fully passes | `lean_source`, `theorem_name`, `expected_statement`, `title`, `domain`, `knowledge_item_id`, `timeout_s` |
| `batch_verify_lean` | Rust server: verify several Lean 4 snippets in one bounded call, one 4-stage artifact per item | Lean verify requests (see `mathmind-mcp schema`), `timeout_s` |
| `get_job_status` | Async job status, progress, result or error | `job_id` |
| `cancel_job` | Cancel a job and terminate its worker | `job_id` |

## The 2 MCP resources

- `mathmind://operators/catalog` - all 11 operators and their frozen input
  schemas (read this before composing operator calls).
- `mathmind://knowledge/tiers` - the four tiers, allowed statuses and the
  anti-conflation policy (read this before storing anything).

## The 4 MCP prompts

The server publishes four guided prompts. If your OpenCode version surfaces MCP
prompts, invoke one by name with arguments; otherwise follow the same sequence
manually.

| Prompt | Arguments | Workflow it drives |
| :--- | :--- | :--- |
| `investigate_problem` | `problem` (required), `domain="auto"`, `depth=2` | `analyze_structure` -> `search_representations` -> `knowledge_search` -> `discover_invariants` -> `experiment` -> `generate_intermediate_lemmas` -> `verify_lean` |
| `discover_and_verify_invariant` | `system_description` (required), `system_type="transition"`, `max_degree=2` | `discover_invariants` -> `experiment` -> `attack_conjecture` -> `refine_abstraction` -> `generate_intermediate_lemmas` -> `verify_lean` -> `knowledge_store` |
| `refute_or_repair_conjecture` | `conjecture` (required), `domain="integers"`, `variables=""` | `attack_conjecture` -> minimize witness -> repair statement -> `attack_conjecture` again -> `experiment` -> `generate_intermediate_lemmas` -> `knowledge_store` |
| `formalize_and_verify_lean4` | `statement` (required), `theorem_name="main_theorem"` | `generate_intermediate_lemmas` -> write Lean 4 source -> `verify_lean` -> `knowledge_store` (only on success) |

Keep every conclusion attributable: cite the tool, `operation_id`, seed and
bounds. A prompt's final summary grades the evidence - `CANDIDATE` and
`EXPERIMENTAL` are not proofs. For long runs use `async_mode` plus
`get_job_status` / `cancel_job`.

## Epistemic tiers

| Tier | Allowed statuses | Meaning |
| :--- | :--- | :--- |
| `VERIFIED_KNOWLEDGE` | `VERIFIED` | Passing Lean 4 artifact only. |
| `CANDIDATE_KNOWLEDGE` | `CANDIDATE` | Plausible, unverified. |
| `EXPERIMENTAL_EVIDENCE` | `EXPERIMENTAL`, `INCONCLUSIVE` | Computed evidence, not proof. |
| `REJECTED_OR_INVALID_RESULTS` | `REFUTED`, `ERROR` | Counterexample, failed run, invalid input. |

`knowledge_store` rejects tier/status mismatches with a structured
`ToolError`. Fix the tier or run `verify_lean`; do not bypass it.

## Handling responses

- Operator tools return the standardized `OperatorOutput`: `operation_id`,
  `candidates`, `mathematical_explanations`, `verification_status`,
  `evidence`, `computational_cost`, `known_limitations`, `reproducibility`,
  `suggested_next_operations`.
- `async_mode: true` returns a submitted job with an id; poll
  `get_job_status`.
- Errors are JSON `ToolError` payloads with `error_type`, `error_code`,
  `http_status`, `detail` and `details`.
- Quote results exactly; do not round a witness or drop a `known_limitations`
  entry.
