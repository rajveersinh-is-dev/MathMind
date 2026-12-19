# Generic MCP 2.3.0 Stdio Client Demo

Standalone MCP client using `mcp.ClientSession` and `mcp.client.stdio.stdio_client` to spawn `python -m mathmind.mcp.server --transport stdio`, inspect all exposed tools and resources, read `mathmind://operators/catalog` and `mathmind://knowledge/tiers`, and invoke:

- `discover_invariants`
- `attack_conjecture`
- `verify_lean`
- `orchestrate_reasoning`

## Run

```powershell
uv run python examples/generic_mcp_client/mcp_client_demo.py
```
