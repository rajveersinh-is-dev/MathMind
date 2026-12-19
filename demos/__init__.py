"""Live executable MathMind demonstrations package (M7b)."""

from __future__ import annotations

from demos.registry import DemoRegistry, get_demo_registry, register_demo_registry
from demos.run_all_demos import run_all_demos

__all__ = [
    "DemoRegistry",
    "get_demo_registry",
    "register_demo_registry",
    "run_all_demos",
]
