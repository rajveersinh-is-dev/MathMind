"""FastAPI application factory, lifespan manager, exception handlers, and CLI entrypoint."""

from __future__ import annotations

import argparse
import hmac
import json
import logging
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any, Literal
from urllib.parse import urlsplit

import uvicorn
from fastapi import FastAPI, Request
from fastapi.exceptions import RequestValidationError
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import JSONResponse
from pydantic import ValidationError

from mathmind.api.routes import (
    benchmarks_demos_router,
    experiments_router,
    jobs_router,
    knowledge_router,
    operators_router,
    orchestrator_router,
    system_router,
    verification_router,
)
from mathmind.core.config import (
    Settings,
    enforce_bind_security,
    get_settings,
    is_loopback_host,
)
from mathmind.core.errors import MathMindError
from mathmind.core.registries import (
    BenchmarkServiceProtocol,
    DemoRegistryProtocol,
    ServiceRegistry,
    default_registry,
)
from mathmind.knowledge.db import init_db, reconcile_orphaned_jobs
from mathmind.operators.job_manager import JobManager

ALLOWED_CORS_ORIGINS: list[str] = [
    "http://127.0.0.1:5173",
    "http://localhost:5173",
]

# Hard upper bound for a single HTTP request body (lean_source, bundles, payloads).
MAX_REQUEST_BODY_BYTES: int = 2 * 1024 * 1024

logger = logging.getLogger(__name__)

# Health probes (and CORS preflight) must stay reachable without credentials.
# Only the versioned liveness endpoint is exempt: the root /health probe (which
# reports Lean/Mathlib/DB details), /docs, /openapi.json and /redoc all require
# the bearer token when MATHMIND_API_TOKEN is configured.
_UNAUTHENTICATED_API_PATHS: frozenset[str] = frozenset({"/api/v1/health"})

# Hostnames accepted by the loopback Host/Origin guard. "testserver" is the
# default host of Starlette's TestClient and cannot be resolved on the network.
_LOOPBACK_HOSTNAMES: frozenset[str] = frozenset(
    {"127.0.0.1", "localhost", "::1", "[::1]", "testserver"}
)


def _enforce_remote_bind_security(host: str, settings: Settings) -> None:
    """Refuse to expose the REST API off-loopback without authentication.

    ``MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1`` is the only escape hatch; when
    it is used a prominent warning is logged because every endpoint (Lean code
    execution, operator dispatch, knowledge writes) becomes reachable.
    """
    unauthenticated_override = enforce_bind_security(
        host,
        api_token=settings.api_token,
        allow_unauthenticated_remote=settings.allow_unauthenticated_remote,
        interface="REST API",
    )
    if unauthenticated_override:
        logger.warning(
            "SECURITY WARNING: MathMind API is binding to non-loopback host %r without "
            "authentication because MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1. Every "
            "endpoint, including Lean code execution and knowledge writes, is reachable "
            "by anyone who can reach this port.",
            host,
        )


def _auto_register_optional_services(registry: ServiceRegistry) -> None:
    """Safely auto-register demos/benchmarks if installed, with zero hard dependency."""
    if registry.get_demo_registry() is None:
        try:
            import demos.registry as demos_mod  # type: ignore[import-not-found]

            candidate: Any = None
            if hasattr(demos_mod, "register_demo_registry"):
                demos_mod.register_demo_registry(registry)
            elif hasattr(demos_mod, "get_demo_registry"):
                candidate = demos_mod.get_demo_registry()
            elif hasattr(demos_mod, "DemoRegistry"):
                candidate = demos_mod.DemoRegistry()
            if isinstance(candidate, DemoRegistryProtocol):
                registry.register_demo_registry(candidate)
        except ImportError:
            pass

    if registry.get_benchmark_service() is None:
        try:
            import benchmarks.runner as bench_mod  # type: ignore[import-not-found]

            candidate = None
            if hasattr(bench_mod, "register_benchmark_service"):
                bench_mod.register_benchmark_service(registry)
            elif hasattr(bench_mod, "get_benchmark_service"):
                candidate = bench_mod.get_benchmark_service()
            elif hasattr(bench_mod, "BenchmarkService"):
                candidate = bench_mod.BenchmarkService()
            if isinstance(candidate, BenchmarkServiceProtocol):
                registry.register_benchmark_service(candidate)
        except ImportError:
            pass


def _error_envelope(
    *,
    detail: str,
    error_type: str,
    error_code: str,
    details: dict[str, Any] | None = None,
) -> dict[str, Any]:
    return {
        "detail": detail,
        "message": detail,
        "error_type": error_type,
        "error_code": error_code,
        "details": details or {},
    }


async def _send_payload_too_large(send: Any, limit_bytes: int) -> None:
    payload = json.dumps(
        _error_envelope(
            detail=f"Request body exceeds the {limit_bytes}-byte limit.",
            error_type="RequestEntityTooLarge",
            error_code="PAYLOAD_TOO_LARGE",
        )
    ).encode("utf-8")
    await send(
        {
            "type": "http.response.start",
            "status": 413,
            "headers": [
                (b"content-type", b"application/json"),
                (b"content-length", str(len(payload)).encode("ascii")),
            ],
        }
    )
    await send({"type": "http.response.body", "body": payload})


async def _send_unauthorized(send: Any) -> None:
    payload = json.dumps(
        _error_envelope(
            detail="Authentication required: send 'Authorization: Bearer <token>'.",
            error_type="AuthenticationError",
            error_code="UNAUTHORIZED",
        )
    ).encode("utf-8")
    await send(
        {
            "type": "http.response.start",
            "status": 401,
            "headers": [
                (b"content-type", b"application/json"),
                (b"content-length", str(len(payload)).encode("ascii")),
                (b"www-authenticate", b"Bearer"),
            ],
        }
    )
    await send({"type": "http.response.body", "body": payload})


async def _send_json_error(
    send: Any,
    *,
    status_code: int,
    detail: str,
    error_type: str,
    error_code: str,
) -> None:
    payload = json.dumps(
        _error_envelope(detail=detail, error_type=error_type, error_code=error_code)
    ).encode("utf-8")
    await send(
        {
            "type": "http.response.start",
            "status": status_code,
            "headers": [
                (b"content-type", b"application/json"),
                (b"content-length", str(len(payload)).encode("ascii")),
            ],
        }
    )
    await send({"type": "http.response.body", "body": payload})


def _extract_bearer_token(header_value: bytes | None) -> bytes | None:
    """Return the credentials of an ``Authorization: Bearer`` header, if well formed."""
    if not header_value:
        return None
    scheme, separator, credentials = header_value.partition(b" ")
    if not separator or scheme.strip().lower() != b"bearer":
        return None
    token = credentials.strip()
    return token or None


class BearerTokenAuthMiddleware:
    """Require ``Authorization: Bearer <token>`` on every path when a token is configured.

    Only ``/api/v1/health`` (minimal liveness) and CORS preflight (``OPTIONS``)
    stay unauthenticated; the root ``/health`` probe and the generated
    ``/docs``, ``/openapi.json`` and ``/redoc`` pages are protected as well.
    Token comparison uses :func:`hmac.compare_digest` to avoid timing leaks.
    """

    def __init__(self, app: Any, token: str) -> None:
        self.app = app
        self._expected_token = token.encode("utf-8")

    async def __call__(self, scope: dict[str, Any], receive: Any, send: Any) -> None:
        if scope.get("type") != "http" or not self._requires_auth(scope):
            await self.app(scope, receive, send)
            return

        headers = {key.lower(): value for key, value in scope.get("headers") or []}
        presented = _extract_bearer_token(headers.get(b"authorization"))
        if presented is None or not hmac.compare_digest(presented, self._expected_token):
            await _send_unauthorized(send)
            return
        await self.app(scope, receive, send)

    @staticmethod
    def _requires_auth(scope: dict[str, Any]) -> bool:
        if str(scope.get("method", "")).upper() == "OPTIONS":
            return False
        path = str(scope.get("path", ""))
        if path in _UNAUTHENTICATED_API_PATHS or any(
            path.startswith(f"{allowed}/") for allowed in _UNAUTHENTICATED_API_PATHS
        ):
            return False
        # Everything else - /api/v1/*, root /health, /docs, /openapi.json, /redoc -
        # needs the bearer token once MATHMIND_API_TOKEN is configured.
        return True


def _split_host_header(value: str) -> str:
    """Return the hostname of a ``Host`` header, dropping any port (IPv6 keeps brackets)."""
    host = value.strip().lower()
    if host.startswith("["):
        end = host.find("]")
        return host[: end + 1] if end != -1 else host
    if host.count(":") == 1:
        return host.rsplit(":", 1)[0]
    return host


class HostOriginValidationMiddleware:
    """Reject cross-site requests while the API is bound to a loopback interface.

    Loopback binds are protected against DNS-rebinding and cross-site request
    forgery: the ``Host`` header must name a loopback host (or the in-process
    test client), and an ``Origin`` header, when present, must be a loopback
    origin or one of the explicitly allowed CORS origins. Non-loopback binds
    are governed by the bearer-token policy and skip this check.
    """

    def __init__(self, app: Any, *, allowed_origins: list[str] | None = None) -> None:
        self.app = app
        self._allowed_origins = frozenset(
            origin.strip().rstrip("/").lower() for origin in (allowed_origins or [])
        )

    async def __call__(self, scope: dict[str, Any], receive: Any, send: Any) -> None:
        if scope.get("type") != "http":
            await self.app(scope, receive, send)
            return

        headers = {key.lower(): value for key, value in scope.get("headers") or []}
        raw_host = headers.get(b"host")
        if raw_host is not None:
            host = _split_host_header(raw_host.decode("latin-1"))
            if host not in _LOOPBACK_HOSTNAMES:
                await _send_json_error(
                    send,
                    status_code=400,
                    detail=(
                        f"Invalid Host header {host!r}: the loopback-bound server only "
                        "accepts loopback hosts."
                    ),
                    error_type="HostValidationError",
                    error_code="INVALID_HOST",
                )
                return

        raw_origin = headers.get(b"origin")
        if raw_origin is not None:
            origin = raw_origin.decode("latin-1")
            if not self._origin_allowed(origin):
                await _send_json_error(
                    send,
                    status_code=403,
                    detail=(
                        f"Origin {origin!r} is not allowed by the loopback-bound server "
                        "(cross-origin request rejected)."
                    ),
                    error_type="OriginValidationError",
                    error_code="INVALID_ORIGIN",
                )
                return

        await self.app(scope, receive, send)

    def _origin_allowed(self, origin: str) -> bool:
        candidate = origin.strip().rstrip("/").lower()
        if not candidate or candidate == "null":
            # Opaque ("null") origins come from file:// or sandboxed documents.
            return False
        if candidate in self._allowed_origins:
            return True
        parsed = urlsplit(candidate)
        if parsed.scheme not in ("http", "https"):
            return False
        return (parsed.hostname or "") in _LOOPBACK_HOSTNAMES


class RequestBodySizeLimitMiddleware:
    """ASGI middleware that buffers a request body only up to a hard byte cap.

    Oversized or malformed ``Content-Length`` requests are rejected with 413
    before the application parses them; chunked bodies are counted while read.
    """

    def __init__(self, app: Any, max_body_bytes: int = MAX_REQUEST_BODY_BYTES) -> None:
        self.app = app
        self.max_body_bytes = max_body_bytes

    async def __call__(self, scope: dict[str, Any], receive: Any, send: Any) -> None:
        if scope.get("type") != "http":
            await self.app(scope, receive, send)
            return

        headers = {key.lower(): value for key, value in scope.get("headers") or []}
        raw_length = headers.get(b"content-length")
        if raw_length is not None:
            try:
                declared = int(raw_length)
            except ValueError:
                await _send_payload_too_large(send, self.max_body_bytes)
                return
            if declared < 0 or declared > self.max_body_bytes:
                await _send_payload_too_large(send, self.max_body_bytes)
                return

        body = bytearray()
        while True:
            message = await receive()
            if message.get("type") == "http.disconnect":
                return
            body.extend(message.get("body", b""))
            if len(body) > self.max_body_bytes:
                await _send_payload_too_large(send, self.max_body_bytes)
                return
            if not message.get("more_body", False):
                break

        replayed = False

        async def replay_receive() -> dict[str, Any]:
            nonlocal replayed
            if not replayed:
                replayed = True
                return {"type": "http.request", "body": bytes(body), "more_body": False}
            return {"type": "http.disconnect"}

        await self.app(scope, replay_receive, send)


def _safe_validation_errors(errors: list[Any], *, limit: int = 10) -> list[dict[str, str]]:
    """Strip echoed input/context values from Pydantic errors and cap the list."""
    safe: list[dict[str, str]] = []
    for err in errors[:limit]:
        entry = err if isinstance(err, dict) else {}
        safe.append(
            {
                "loc": ".".join(str(part) for part in entry.get("loc", [])),
                "msg": str(entry.get("msg", "invalid"))[:200],
                "type": str(entry.get("type", "value_error")),
            }
        )
    return safe


def create_app(
    *,
    db_path: Path | str | None = None,
    execution_mode: Literal["subprocess", "in_process"] | None = None,
    service_registry: ServiceRegistry | None = None,
    settings: Settings | None = None,
    auto_register_services: bool = True,
) -> FastAPI:
    """Create and configure the MathMind FastAPI application."""
    active_registry = service_registry or default_registry
    bootstrap_settings = settings or get_settings()
    api_token = bootstrap_settings.api_token
    _enforce_remote_bind_security(bootstrap_settings.host, bootstrap_settings)

    @asynccontextmanager
    async def lifespan(fastapi_app: FastAPI) -> AsyncIterator[None]:
        eff_settings = settings or get_settings()
        eff_db_path = Path(db_path) if db_path is not None else eff_settings.db_path
        eff_exec_mode = execution_mode or eff_settings.execution_mode

        engine, session_factory = init_db(eff_db_path)
        with session_factory() as session:
            reconcile_orphaned_jobs(session)

        job_manager = JobManager(
            session_factory=session_factory,
            execution_mode=eff_exec_mode,
        )

        fastapi_app.state.settings = eff_settings
        fastapi_app.state.execution_mode = eff_exec_mode
        fastapi_app.state.engine = engine
        fastapi_app.state.session_factory = session_factory
        fastapi_app.state.job_manager = job_manager
        fastapi_app.state.service_registry = active_registry

        if auto_register_services:
            _auto_register_optional_services(active_registry)

        try:
            yield
        finally:
            await job_manager.shutdown()
            engine.dispose()

    fastapi_app = FastAPI(
        title="MathMind API",
        version="0.1.0",
        description=(
            "Algorithmic Mathematical Reasoning Augmentation Engine with "
            "Persistent Knowledge Memory and Lean 4 Verification."
        ),
        lifespan=lifespan,
    )

    fastapi_app.add_middleware(RequestBodySizeLimitMiddleware, max_body_bytes=MAX_REQUEST_BODY_BYTES)
    if api_token:
        fastapi_app.add_middleware(BearerTokenAuthMiddleware, token=api_token)
    fastapi_app.add_middleware(
        CORSMiddleware,
        allow_origins=ALLOWED_CORS_ORIGINS,
        allow_credentials=True,
        allow_methods=["*"],
        allow_headers=["*"],
    )
    if is_loopback_host(bootstrap_settings.host):
        # Added last so it runs first: reject rebinding/cross-site requests before
        # any body is read or any route executes.
        fastapi_app.add_middleware(
            HostOriginValidationMiddleware,
            allowed_origins=ALLOWED_CORS_ORIGINS,
        )

    @fastapi_app.exception_handler(MathMindError)
    async def mathmind_error_handler(_request: Request, exc: MathMindError) -> JSONResponse:
        return JSONResponse(
            status_code=exc.http_status,
            content=_error_envelope(
                detail=exc.message,
                error_type=type(exc).__name__,
                error_code=exc.error_code,
                details=exc.details,
            ),
        )

    @fastapi_app.exception_handler(RequestValidationError)
    async def request_validation_error_handler(
        _request: Request, exc: RequestValidationError
    ) -> JSONResponse:
        errors = _safe_validation_errors(exc.errors())
        summary = "; ".join(f"{err['loc']}: {err['msg']}" for err in errors[:5])
        return JSONResponse(
            status_code=422,
            content=_error_envelope(
                detail=summary or "Request validation failed",
                error_type="RequestValidationError",
                error_code="VALIDATION_ERROR",
                details={"errors": errors},
            ),
        )

    @fastapi_app.exception_handler(ValidationError)
    async def pydantic_validation_error_handler(
        _request: Request, exc: ValidationError
    ) -> JSONResponse:
        errors = _safe_validation_errors(exc.errors())
        summary = "; ".join(f"{err['loc']}: {err['msg']}" for err in errors[:5])
        return JSONResponse(
            status_code=422,
            content=_error_envelope(
                detail=summary or "Input schema validation failed",
                error_type="ValidationError",
                error_code="VALIDATION_ERROR",
                details={"errors": errors},
            ),
        )

    fastapi_app.include_router(system_router)
    fastapi_app.include_router(operators_router)
    fastapi_app.include_router(orchestrator_router)
    fastapi_app.include_router(jobs_router)
    fastapi_app.include_router(knowledge_router)
    fastapi_app.include_router(verification_router)
    fastapi_app.include_router(experiments_router)
    fastapi_app.include_router(benchmarks_demos_router)

    return fastapi_app


app = create_app()


def main(argv: list[str] | None = None) -> None:
    """CLI entrypoint for launching the MathMind REST API server via Uvicorn."""
    settings = get_settings()
    parser = argparse.ArgumentParser(description="Run the MathMind FastAPI REST API server.")
    parser.add_argument("--host", default=settings.host, help="Bind host (default: 127.0.0.1)")
    parser.add_argument("--port", type=int, default=settings.port, help="Bind port (default: 8000)")
    parser.add_argument(
        "--log-level",
        default=settings.log_level.lower(),
        help="Uvicorn log level (default: info)",
    )
    args = parser.parse_args(argv)
    if args.host != settings.host:
        # create_app() already enforced the configured host; enforce CLI overrides too.
        _enforce_remote_bind_security(args.host, settings)
    uvicorn.run("mathmind.api.app:app", host=args.host, port=args.port, log_level=args.log_level)


if __name__ == "__main__":
    main()
