# Python Agent Workflow Example

End-to-end Python agent workflow using MathMind's REST API (`httpx`) across:

1. Health check (`GET /api/v1/health`)
2. Structure analysis (`POST /api/v1/operators/analyze_structure`)
3. Invariant discovery (`POST /api/v1/operators/discover_invariants`)
4. Conjecture attack & counterexample minimization (`POST /api/v1/operators/attack_conjecture`)
5. Formal Lean 4 kernel verification (`POST /api/v1/verify/lean`)
6. Anti-conflation check + tiered knowledge persistence (`POST /api/v1/knowledge`)
7. Hybrid knowledge retrieval (`POST /api/v1/knowledge/search`)

## Usage

Run standalone (uses an isolated temporary SQLite DB and embedded FastAPI ASGI `TestClient` backed by `httpx`):

```powershell
uv run python examples/python_agent/agent_workflow.py
```

Or point at a running MathMind API server:

```powershell
uv run python examples/python_agent/agent_workflow.py --base-url http://127.0.0.1:8000
```
