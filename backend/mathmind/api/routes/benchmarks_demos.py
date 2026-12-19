"""Lazy protocol-backed benchmark and demo endpoints."""

from __future__ import annotations

import asyncio

from fastapi import APIRouter, Depends
from fastapi.responses import JSONResponse

from mathmind.api.dependencies import get_service_registry
from mathmind.core.errors import KnowledgeNotFoundError
from mathmind.core.registries import (
    BenchmarkServiceProtocol,
    DemoRegistryProtocol,
    ServiceRegistry,
)
from mathmind.core.schemas import (
    BenchmarkDatasetSummary,
    BenchmarkReportDTO,
    BenchmarkRunRequest,
    DemoDescriptor,
    DemoRunResultDTO,
)

router = APIRouter(tags=["benchmarks-demos"])


def _service_unavailable(service_name: str) -> JSONResponse:
    msg = f"{service_name} service is not mounted in this runtime."
    return JSONResponse(
        status_code=503,
        content={
            "detail": msg,
            "message": msg,
            "error_type": "ServiceUnavailable",
            "error_code": "SERVICE_UNAVAILABLE",
            "details": {"service": service_name.lower()},
        },
    )


def _require_benchmark_service(registry: ServiceRegistry) -> BenchmarkServiceProtocol | None:
    return registry.get_benchmark_service()


def _require_demo_registry(registry: ServiceRegistry) -> DemoRegistryProtocol | None:
    return registry.get_demo_registry()


def _not_found_from_key_error(exc: KeyError) -> KnowledgeNotFoundError:
    """Translate a dataset/demo lookup ``KeyError`` into an HTTP 404 domain error."""
    detail = exc.args[0] if exc.args else str(exc)
    return KnowledgeNotFoundError(str(detail))


@router.get("/api/v1/benchmarks/datasets", response_model=list[BenchmarkDatasetSummary])
def list_benchmark_datasets(
    registry: ServiceRegistry = Depends(get_service_registry),
) -> list[BenchmarkDatasetSummary] | JSONResponse:
    """List available benchmark datasets via BenchmarkServiceProtocol."""
    svc = _require_benchmark_service(registry)
    if svc is None:
        return _service_unavailable("Benchmarks")
    return svc.list_datasets()


@router.post("/api/v1/benchmarks/run", response_model=BenchmarkReportDTO)
async def run_benchmarks(
    request: BenchmarkRunRequest,
    registry: ServiceRegistry = Depends(get_service_registry),
) -> BenchmarkReportDTO | JSONResponse:
    """Execute reproducible benchmark configurations via BenchmarkServiceProtocol."""
    svc = _require_benchmark_service(registry)
    if svc is None:
        return _service_unavailable("Benchmarks")
    try:
        return await asyncio.to_thread(svc.run_benchmark, request)
    except KeyError as exc:
        # Unknown dataset_id: surface a 404 instead of an opaque HTTP 500.
        raise _not_found_from_key_error(exc) from exc


@router.get("/api/v1/benchmarks/results", response_model=list[BenchmarkReportDTO])
def list_benchmark_results(
    registry: ServiceRegistry = Depends(get_service_registry),
) -> list[BenchmarkReportDTO] | JSONResponse:
    """List persisted benchmark reports via BenchmarkServiceProtocol."""
    svc = _require_benchmark_service(registry)
    if svc is None:
        return _service_unavailable("Benchmarks")
    return svc.list_reports()


@router.get("/api/v1/demos", response_model=list[DemoDescriptor])
def list_demos(
    registry: ServiceRegistry = Depends(get_service_registry),
) -> list[DemoDescriptor] | JSONResponse:
    """List available live mathematical demos via DemoRegistryProtocol."""
    demo_reg = _require_demo_registry(registry)
    if demo_reg is None:
        return _service_unavailable("Demos")
    return demo_reg.list_demos()


@router.post("/api/v1/demos/{demo_id}/run", response_model=DemoRunResultDTO)
async def run_demo(
    demo_id: str,
    registry: ServiceRegistry = Depends(get_service_registry),
) -> DemoRunResultDTO | JSONResponse:
    """Execute a live demo by ID via DemoRegistryProtocol."""
    demo_reg = _require_demo_registry(registry)
    if demo_reg is None:
        return _service_unavailable("Demos")
    try:
        return await asyncio.to_thread(demo_reg.run_demo, demo_id)
    except KeyError as exc:
        raise KnowledgeNotFoundError(f"Demo {demo_id!r} not found.") from exc
