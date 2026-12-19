"""Demo registry implementing DemoRegistryProtocol for API & CLI discovery."""

from __future__ import annotations

from collections.abc import Callable
from typing import Any

from demos import (
    demo_01_invariant_discovery,
    demo_02_representation_discovery,
    demo_03_cross_domain_analogy,
    demo_04_false_conjecture_refutation,
    demo_05_multi_operator_lean_verification,
)
from mathmind.core.registries import DemoRegistryProtocol, ServiceRegistry, default_registry
from mathmind.core.schemas import DemoDescriptor, DemoRunResultDTO


class DemoRegistry:
    """Registry exposing all 5 live executable MathMind demonstrations."""

    def __init__(self) -> None:
        self._entries: dict[str, tuple[DemoDescriptor, Callable[[], DemoRunResultDTO]]] = {
            demo_01_invariant_discovery.DEMO_ID: (
                demo_01_invariant_discovery.DEMO_DESCRIPTOR,
                demo_01_invariant_discovery.run_demo,
            ),
            demo_02_representation_discovery.DEMO_ID: (
                demo_02_representation_discovery.DEMO_DESCRIPTOR,
                demo_02_representation_discovery.run_demo,
            ),
            demo_03_cross_domain_analogy.DEMO_ID: (
                demo_03_cross_domain_analogy.DEMO_DESCRIPTOR,
                demo_03_cross_domain_analogy.run_demo,
            ),
            demo_04_false_conjecture_refutation.DEMO_ID: (
                demo_04_false_conjecture_refutation.DEMO_DESCRIPTOR,
                demo_04_false_conjecture_refutation.run_demo,
            ),
            demo_05_multi_operator_lean_verification.DEMO_ID: (
                demo_05_multi_operator_lean_verification.DEMO_DESCRIPTOR,
                demo_05_multi_operator_lean_verification.run_demo,
            ),
        }

    def list_demos(self) -> list[DemoDescriptor]:
        """Return descriptors for all registered live demos."""
        return [desc for desc, _runner in self._entries.values()]

    def run_demo(self, demo_id: str) -> DemoRunResultDTO:
        """Execute a single live demo by ID, raising KeyError if unknown."""
        entry = self._entries.get(demo_id)
        if entry is None:
            raise KeyError(f"Unknown demo_id: {demo_id!r}")
        _desc, runner = entry
        return runner()


_default_demo_registry = DemoRegistry()


def get_demo_registry() -> DemoRegistry:
    """Return the singleton DemoRegistry instance."""
    return _default_demo_registry


def register_demo_registry(registry: Any = None) -> DemoRegistry:
    """Register DemoRegistry on the provided ServiceRegistry (or default_registry)."""
    demo_reg = get_demo_registry()
    if isinstance(registry, ServiceRegistry):
        registry.register_demo_registry(demo_reg)
    elif registry is None:
        default_registry.register_demo_registry(demo_reg)
    elif hasattr(registry, "register_demo_registry"):
        registry.register_demo_registry(demo_reg)
    elif isinstance(registry, DemoRegistryProtocol):
        default_registry.register_demo_registry(registry)
    return demo_reg
