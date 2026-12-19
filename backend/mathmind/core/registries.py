"""Lightweight protocol registries decoupling api/** from benchmarks/** and demos/**."""

from __future__ import annotations

from threading import RLock
from typing import Protocol, runtime_checkable

from mathmind.core.schemas import (
    BenchmarkDatasetSummary,
    BenchmarkReportDTO,
    BenchmarkRunRequest,
    DemoDescriptor,
    DemoRunResultDTO,
)


@runtime_checkable
class DemoRegistryProtocol(Protocol):
    """Protocol implemented by demos/ registry and consumed lazily by api/**."""

    def list_demos(self) -> list[DemoDescriptor]:
        """Return all available live demo descriptors."""
        ...

    def run_demo(self, demo_id: str) -> DemoRunResultDTO:
        """Execute a single live demo by ID and return structured results."""
        ...


@runtime_checkable
class BenchmarkServiceProtocol(Protocol):
    """Protocol implemented by benchmarks/ runner and consumed lazily by api/**."""

    def list_datasets(self) -> list[BenchmarkDatasetSummary]:
        """Return summaries of available benchmark datasets."""
        ...

    def run_benchmark(self, request: BenchmarkRunRequest) -> BenchmarkReportDTO:
        """Execute a reproducible benchmark suite and return the report."""
        ...

    def list_reports(self) -> list[BenchmarkReportDTO]:
        """Return previously persisted benchmark reports."""
        ...


class ServiceRegistry:
    """Thread-safe container holding optional runtime service implementations."""

    def __init__(self) -> None:
        self._lock = RLock()
        self._demo_registry: DemoRegistryProtocol | None = None
        self._benchmark_service: BenchmarkServiceProtocol | None = None

    def register_demo_registry(self, registry: DemoRegistryProtocol) -> None:
        with self._lock:
            self._demo_registry = registry

    def get_demo_registry(self) -> DemoRegistryProtocol | None:
        with self._lock:
            return self._demo_registry

    def register_benchmark_service(self, service: BenchmarkServiceProtocol) -> None:
        with self._lock:
            self._benchmark_service = service

    def get_benchmark_service(self) -> BenchmarkServiceProtocol | None:
        with self._lock:
            return self._benchmark_service

    def clear(self) -> None:
        with self._lock:
            self._demo_registry = None
            self._benchmark_service = None


default_registry = ServiceRegistry()
