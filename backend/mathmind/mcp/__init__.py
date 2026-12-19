"""MCP 2.3.0 server package for MathMind."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from mathmind.mcp.server import create_mcp_server, main, mcp_server

__all__ = ["create_mcp_server", "main", "mcp_server"]


def __getattr__(name: str) -> Any:
    if name in __all__:
        from mathmind.mcp import server

        return getattr(server, name)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
