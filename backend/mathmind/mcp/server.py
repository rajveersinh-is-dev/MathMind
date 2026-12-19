"""MathMind MCP 2.3.0 server exposing all 11 reasoning operators, orchestrator, knowledge, Lean 4 verification, and async jobs.

Transport trust model
---------------------
* ``stdio`` is a **local-trust** transport: the server runs as a child of the
  client process with the same OS user and no network listener, so it needs no
  bearer token. Anyone who can already run processes as that user has the same
  capabilities directly.
* ``streamable-http`` and ``sse`` are **network-exposed**. When
  ``MATHMIND_API_TOKEN`` is set, every request must carry
  ``Authorization: Bearer <token>``. Binding to a non-loopback host without a
  token is refused at startup unless ``MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1``
  is explicitly set (a deliberate, logged opt-out for trusted networks).
"""

from __future__ import annotations

import argparse
import asyncio
import hmac
import json
import logging
import sys
import threading
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any, Literal

from mcp.server.auth.provider import AccessToken
from mcp.server.auth.settings import AuthSettings
from mcp.server.mcpserver import MCPServer
from mcp.server.mcpserver.exceptions import ToolError
from pydantic import AnyHttpUrl, ValidationError
from sqlalchemy import Engine
from sqlalchemy.orm import Session, sessionmaker

from mathmind.core.cancellation import CancellationToken
from mathmind.core.config import Settings, enforce_bind_security, get_settings
from mathmind.core.enums import (
    TIER_ALLOWED_STATUSES,
    KnowledgeTier,
    VerificationStatus,
)
from mathmind.core.errors import MathMindError
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.schemas import (
    DependencyEdgeInput,
    KnowledgeCreateRequest,
    KnowledgeSearchRequest,
    LeanVerifyRequest,
    OperatorInvokeRequest,
    OrchestrateRequest,
    ReproducibilityMetadata,
    ResourceBudget,
)
from mathmind.knowledge.db import init_db, reconcile_orphaned_jobs
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.operators.job_manager import JobManager
from mathmind.operators.registry import invoke_operator, list_operators
from mathmind.orchestrator.engine import orchestrate_reasoning
from mathmind.verification.lean_backend import verify_lean_code

logger = logging.getLogger(__name__)

# Hard upper bound for the JSON arguments of a single MCP tool call, matching
# the REST API's request-body cap. Applied at the tool boundary (all transports)
# and to the HTTP/SSE transport body itself.
MAX_MCP_ARGUMENT_BYTES: int = 2 * 1024 * 1024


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


def _enforce_argument_size(arguments: dict[str, Any]) -> None:
    """Reject a tool call whose JSON arguments exceed :data:`MAX_MCP_ARGUMENT_BYTES`."""
    try:
        encoded = json.dumps(arguments, default=str, ensure_ascii=False).encode("utf-8")
    except (TypeError, ValueError):
        encoded = repr(arguments).encode("utf-8", errors="replace")
    if len(encoded) > MAX_MCP_ARGUMENT_BYTES:
        payload = {
            "error_type": "PayloadTooLarge",
            "error_code": "PAYLOAD_TOO_LARGE",
            "http_status": 413,
            "detail": (
                f"MCP tool arguments exceed the {MAX_MCP_ARGUMENT_BYTES}-byte limit."
            ),
            "details": {
                "limit_bytes": MAX_MCP_ARGUMENT_BYTES,
                "observed_bytes": len(encoded),
            },
        }
        raise ToolError(json.dumps(payload))


class _StaticBearerTokenVerifier:
    """Accept exactly one shared bearer token using constant-time comparison."""

    def __init__(self, token: str) -> None:
        self._expected = token.encode("utf-8")

    async def verify_token(self, token: str) -> AccessToken | None:
        if not token:
            return None
        if hmac.compare_digest(token.encode("utf-8"), self._expected):
            return AccessToken(
                token=token,
                client_id="mathmind-shared-token",
                scopes=[],
            )
        return None


def _http_resource_url(host: str, port: int) -> str:
    """Build an http URL for *host*/*port*, bracketing IPv6 literals."""
    display_host = host.strip()
    if ":" in display_host and not display_host.startswith("["):
        display_host = f"[{display_host}]"
    return f"http://{display_host}:{port}"


def _enforce_transport_security(transport: str, host: str, settings: Settings) -> None:
    """Fail closed when an HTTP/SSE MCP transport would bind off-loopback unauthenticated.

    ``stdio`` is local trust and never reaches this check. For HTTP transports the
    same policy as the REST API applies: loopback is the trust boundary, a bearer
    token permits remote binds, and ``MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1`` is
    an explicit, logged override.
    """
    if transport == "stdio":
        return
    unauthenticated_override = enforce_bind_security(
        host,
        api_token=settings.api_token,
        allow_unauthenticated_remote=settings.allow_unauthenticated_remote,
        interface=f"MCP {transport} server",
    )
    if unauthenticated_override:
        logger.warning(
            "SECURITY WARNING: MCP %s server is binding to non-loopback host %r "
            "without authentication because MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1. "
            "Every tool, including Lean execution and knowledge writes, is reachable "
            "by anyone who can reach this port.",
            transport,
            host,
        )


class _MCPRuntime:
    """Lazy, thread-safe DB + JobManager runtime bound to an MCPServer instance."""

    def __init__(
        self,
        *,
        db_path: Path | str | None = None,
        execution_mode: Literal["subprocess", "in_process"] | None = None,
    ) -> None:
        self._db_path = Path(db_path) if db_path is not None else None
        self._execution_mode_override = execution_mode
        self._lock = threading.Lock()
        self._initialized = False
        self._engine: Engine | None = None
        self._session_factory: sessionmaker[Session] | None = None
        self._job_manager: JobManager | None = None
        self.execution_mode: Literal["subprocess", "in_process"] = "subprocess"

    def ensure_initialized(self) -> None:
        if self._initialized:
            return
        with self._lock:
            if self._initialized:
                return
            settings = get_settings()
            eff_db = self._db_path if self._db_path is not None else settings.db_path
            self.execution_mode = self._execution_mode_override or settings.execution_mode
            self._engine, self._session_factory = init_db(eff_db)
            with self._session_factory() as session:
                reconcile_orphaned_jobs(session)
            self._job_manager = JobManager(
                session_factory=self._session_factory,
                execution_mode=self.execution_mode,
            )
            self._initialized = True

    @property
    def session_factory(self) -> sessionmaker[Session]:
        self.ensure_initialized()
        assert self._session_factory is not None
        return self._session_factory

    @property
    def job_manager(self) -> JobManager:
        self.ensure_initialized()
        assert self._job_manager is not None
        return self._job_manager

    def get_session(self) -> Session:
        return self.session_factory()

    async def shutdown(self) -> None:
        if not self._initialized:
            return
        if self._job_manager is not None:
            await self._job_manager.shutdown()
        if self._engine is not None:
            self._engine.dispose()
        self._initialized = False


def _raise_structured_tool_error(exc: Exception) -> None:
    """Convert domain, validation, or runtime errors into structured JSON ToolError."""
    if isinstance(exc, ToolError):
        raise exc
    if isinstance(exc, MathMindError):
        payload = {
            "error_type": type(exc).__name__,
            "error_code": exc.error_code,
            "http_status": exc.http_status,
            "detail": exc.message,
            "details": exc.details,
        }
        raise ToolError(json.dumps(payload)) from exc
    if isinstance(exc, ValidationError):
        payload = {
            "error_type": "ValidationError",
            "error_code": "VALIDATION_ERROR",
            "http_status": 422,
            "detail": "Input validation failed",
            # Never echo the rejected input back: only location/type/message.
            "details": {"errors": _safe_validation_errors(exc.errors())},
        }
        raise ToolError(json.dumps(payload)) from exc
    payload = {
        "error_type": type(exc).__name__,
        "error_code": "INTERNAL_ERROR",
        "http_status": 500,
        "detail": str(exc),
        "details": {},
    }
    raise ToolError(json.dumps(payload)) from exc


async def _run_operator_tool(
    runtime: _MCPRuntime,
    operator_name: str,
    input_payload: dict[str, Any],
    *,
    budget: ResourceBudget | None = None,
    async_mode: bool = False,
    seed: int | None = 20261215,
) -> dict[str, Any]:
    try:
        _enforce_argument_size(
            {
                "operator": operator_name,
                "input": input_payload,
                "budget": budget.model_dump(mode="json") if budget is not None else None,
                "async_mode": async_mode,
                "seed": seed,
            }
        )
        runtime.ensure_initialized()
        eff_budget = budget or ResourceBudget()
        if async_mode:
            req = OperatorInvokeRequest(
                input=input_payload,
                budget=eff_budget,
                async_mode=True,
                seed=seed,
            )
            submitted = await runtime.job_manager.submit_operator_job(
                operator_name,
                req,
                poll_url_prefix="/api/v1/jobs",
            )
            return submitted.model_dump(mode="json")

        def _exec() -> dict[str, Any]:
            session_factory: sessionmaker[Session] = runtime.session_factory
            with session_factory() as session:
                out = invoke_operator(
                    operator_name,
                    input_payload,
                    budget=eff_budget,
                    execution_mode=runtime.execution_mode,
                    seed=seed,
                    session=session,
                )
                return out.model_dump(mode="json")

        return await asyncio.to_thread(_exec)
    except Exception as exc:
        _raise_structured_tool_error(exc)
        raise  # unreachable


def create_mcp_server(
    *,
    db_path: Path | str | None = None,
    execution_mode: Literal["subprocess", "in_process"] | None = None,
    api_token: str | None = None,
    auth_resource_url: str | None = None,
) -> MCPServer:
    """Create and configure the MathMind MCP 2.3.0 server with all tools and resources.

    ``api_token`` enables bearer-token authentication for the HTTP/SSE transports
    (``auth_resource_url`` is the public URL advertised in auth metadata). The
    stdio transport is local trust and ignores both.
    """
    runtime = _MCPRuntime(db_path=db_path, execution_mode=execution_mode)

    @asynccontextmanager
    async def _lifespan(_server: MCPServer[Any]) -> AsyncIterator[dict[str, Any]]:
        runtime.ensure_initialized()
        try:
            yield {"runtime": runtime}
        finally:
            await runtime.shutdown()

    auth_settings: AuthSettings | None = None
    token_verifier: _StaticBearerTokenVerifier | None = None
    if api_token:
        if not auth_resource_url:
            raise ValueError(
                "auth_resource_url is required when api_token enables MCP HTTP authentication."
            )
        resource_url = AnyHttpUrl(auth_resource_url)
        auth_settings = AuthSettings(
            issuer_url=resource_url,
            resource_server_url=resource_url,
            # The static verifier already checks the only token this server issues.
            validate_token_resource=False,
        )
        token_verifier = _StaticBearerTokenVerifier(api_token)

    server = MCPServer(
        "mathmind",
        instructions=(
            "MathMind algorithmic mathematical reasoning engine with formal Lean 4 "
            "verification, persistent tiered knowledge memory, and adaptive orchestration."
        ),
        lifespan=_lifespan,
        auth=auth_settings,
        token_verifier=token_verifier,
    )

    # ------------------------------------------------------------------
    # Read-only MCP Resources
    # ------------------------------------------------------------------

    @server.resource(
        "mathmind://operators/catalog",
        name="operators_catalog",
        title="MathMind Operators Catalog",
        description="Catalog of all 11 standardized reasoning operators and their frozen JSON input schemas.",
        mime_type="application/json",
    )
    def operators_catalog_resource() -> str:
        return json.dumps({"operators": list_operators()}, indent=2)

    @server.resource(
        "mathmind://knowledge/tiers",
        name="knowledge_tiers",
        title="MathMind Epistemic Knowledge Tiers",
        description="Epistemic storage tiers, allowed verification statuses, and anti-conflation invariants.",
        mime_type="application/json",
    )
    def knowledge_tiers_resource() -> str:
        tiers = {
            tier.value: {
                "allowed_verification_statuses": sorted(s.value for s in statuses),
                "requires_formal_lean_artifact": tier == KnowledgeTier.VERIFIED_KNOWLEDGE,
            }
            for tier, statuses in TIER_ALLOWED_STATUSES.items()
        }
        return json.dumps(
            {
                "tiers": tiers,
                "anti_conflation_policy": (
                    "VERIFIED_KNOWLEDGE strictly requires VerificationStatus.VERIFIED and a "
                    "non-null verification_artifact_id referencing a passing 4-stage Lean 4 "
                    "VerificationArtifact (exit_code=0, has_sorry=False, unintended_axioms=[], "
                    "forbidden_constructs=[], statement_matched=True)."
                ),
            },
            indent=2,
        )

    # ------------------------------------------------------------------
    # 11 Standardized Reasoning Operator Tools
    # ------------------------------------------------------------------

    @server.tool(
        name="analyze_structure",
        description="Module A: Parse expressions, equations, sequences, recurrences, matrices, graphs, or relations into canonical AST/DAG, SHA-256 fingerprint, symmetries, and equivalence checks.",
    )
    async def analyze_structure(
        expression: str | None = None,
        domain: Literal[
            "auto",
            "expression",
            "equation",
            "sequence",
            "recurrence",
            "matrix",
            "graph",
            "set_relation",
            "combinatorics",
        ] = "auto",
        payload: dict[str, Any] | None = None,
        compare_with: str | None = None,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "analyze_structure",
            {
                "expression": expression,
                "domain": domain,
                "payload": payload or {},
                "compare_with": compare_with,
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    @server.tool(
        name="search_representations",
        description="Module B: Discover alternative algebraic, variable-change, optimization, recurrence, matrix, or graph representations with tractability scoring.",
    )
    async def search_representations(
        expression: str | None = None,
        domain: str = "auto",
        payload: dict[str, Any] | None = None,
        target_forms: list[str] | None = None,
        max_depth: int = 2,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "search_representations",
            {
                "expression": expression,
                "domain": domain,
                "payload": payload or {},
                "target_forms": target_forms or [],
                "max_depth": max_depth,
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    @server.tool(
        name="discover_invariants",
        description="Module C: Discover exact linear, polynomial (Vandermonde nullspace), modular, matrix, graph, or algebraic invariants.",
    )
    async def discover_invariants(
        system_type: Literal[
            "recurrence", "transition", "matrix", "graph", "algebraic"
        ] = "transition",
        transitions: dict[str, str] | None = None,
        initial_state: dict[str, Any] | None = None,
        matrix: list[list[float | int | str]] | None = None,
        edges: list[tuple[int, int]] | None = None,
        expression: str | None = None,
        max_degree: int = 2,
        modulus: int | None = None,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "discover_invariants",
            {
                "system_type": system_type,
                "transitions": transitions or {},
                "initial_state": initial_state or {},
                "matrix": matrix,
                "edges": edges,
                "expression": expression,
                "max_degree": max_degree,
                "modulus": modulus,
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    @server.tool(
        name="transfer_analogy",
        description="Module D: Extract structural signatures across domains, classify isomorphisms/homomorphisms/analogies, and test transferred claims in the target domain.",
    )
    async def transfer_analogy(
        source: dict[str, Any],
        target: dict[str, Any],
        source_claim: str | None = None,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "transfer_analogy",
            {
                "source": source,
                "target": target,
                "source_claim": source_claim,
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    @server.tool(
        name="find_recursive_structure",
        description="Module E: Detect linear recurrences (Hankel RREF + Berlekamp-Massey), finite-difference polynomials, generating functions, fixed points, and matrix self-similarity.",
    )
    async def find_recursive_structure(
        sequence: list[int | float | str] | None = None,
        expression: str | None = None,
        matrix: list[list[float | int | str]] | None = None,
        max_order: int = 6,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "find_recursive_structure",
            {
                "sequence": sequence or [],
                "expression": expression,
                "matrix": matrix,
                "max_order": max_order,
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    @server.tool(
        name="attack_conjecture",
        description="Module F: Attack conjectures via boundary cases, seeded random trials, bounded exhaustive search, and symbolic difference solving; minimize witnesses and suggest domain restrictions.",
    )
    async def attack_conjecture(
        conjecture: str,
        domain: Literal[
            "integers", "naturals", "reals", "algebra", "graph", "matrix"
        ] = "integers",
        variables: list[str] | None = None,
        assumptions: list[str] | None = None,
        search_bound: int = 20,
        trials: int = 200,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "attack_conjecture",
            {
                "conjecture": conjecture,
                "domain": domain,
                "variables": variables or [],
                "assumptions": assumptions or [],
                "search_bound": search_bound,
                "trials": trials,
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    @server.tool(
        name="abstract_problem",
        description="Module G: Lift concrete mathematical objects into verified algebraic/relational structures and track preserved vs lost properties.",
    )
    async def abstract_problem(
        problem: dict[str, Any],
        target_structures: list[str] | None = None,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "abstract_problem",
            {
                "problem": problem,
                "target_structures": target_structures or [],
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    @server.tool(
        name="refine_abstraction",
        description="Module G: Identify missing axioms from counterexamples or required properties and refine the abstract structure along axiom hierarchies.",
    )
    async def refine_abstraction(
        problem: dict[str, Any],
        current_abstraction: str,
        counterexample: dict[str, Any] | None = None,
        required_properties: list[str] | None = None,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "refine_abstraction",
            {
                "problem": problem,
                "current_abstraction": current_abstraction,
                "counterexample": counterexample,
                "required_properties": required_properties or [],
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    @server.tool(
        name="experiment",
        description="Module H: Execute seeded reproducible symbolic sweeps, numerical evaluations, Monte Carlo trials, bounded exhaustive searches, or asymptotic scaling fits.",
    )
    async def experiment(
        expression: str,
        experiment_type: Literal[
            "symbolic_sweep",
            "numerical_eval",
            "monte_carlo",
            "bounded_exhaustive",
            "asymptotic_scaling",
        ] = "symbolic_sweep",
        parameters: dict[str, list[Any] | dict[str, Any]] | None = None,
        predicate: str | None = None,
        trials: int = 100,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "experiment",
            {
                "experiment_type": experiment_type,
                "expression": expression,
                "parameters": parameters or {},
                "predicate": predicate,
                "trials": trials,
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    @server.tool(
        name="generate_intermediate_lemmas",
        description="Deterministic structural goal decomposition producing topologically ordered sub-lemmas with Lean-4-exportable skeletons.",
    )
    async def generate_intermediate_lemmas(
        target_statement: str,
        domain: str = "algebra",
        assumptions: list[str] | None = None,
        max_lemmas: int = 6,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "generate_intermediate_lemmas",
            {
                "target_statement": target_statement,
                "domain": domain,
                "assumptions": assumptions or [],
                "max_lemmas": max_lemmas,
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    @server.tool(
        name="rank_reasoning_paths",
        description="Deterministic 1-3 step reasoning path ranker combining Module A features, LearningLayer telemetry, synergy, and cost.",
    )
    async def rank_reasoning_paths(
        problem: dict[str, Any],
        candidate_paths: list[list[str]] | None = None,
        objective: Literal[
            "accuracy", "verification_yield", "low_cost", "balanced"
        ] = "balanced",
        max_paths: int = 5,
        budget: ResourceBudget | None = None,
        async_mode: bool = False,
        seed: int | None = 20261215,
    ) -> dict[str, Any]:
        return await _run_operator_tool(
            runtime,
            "rank_reasoning_paths",
            {
                "problem": problem,
                "candidate_paths": candidate_paths,
                "objective": objective,
                "max_paths": max_paths,
            },
            budget=budget,
            async_mode=async_mode,
            seed=seed,
        )

    # ------------------------------------------------------------------
    # Orchestrator, Knowledge, Verification & Job Tools
    # ------------------------------------------------------------------

    @server.tool(
        name="orchestrate_reasoning",
        description="Run the adaptive multi-step reasoning orchestrator with UCB1 learning telemetry and knowledge memory.",
    )
    async def orchestrate_reasoning_tool(
        problem: dict[str, Any],
        goal: str | None = None,
        max_steps: int = 5,
        budget: ResourceBudget | None = None,
        seed: int | None = 20261215,
        async_mode: bool = False,
    ) -> dict[str, Any]:
        try:
            _enforce_argument_size(
                {
                    "problem": problem,
                    "goal": goal,
                    "max_steps": max_steps,
                    "budget": budget.model_dump(mode="json") if budget is not None else None,
                    "seed": seed,
                    "async_mode": async_mode,
                }
            )
            runtime.ensure_initialized()
            req = OrchestrateRequest(
                problem=problem,
                goal=goal,
                max_steps=max_steps,
                budget=budget or ResourceBudget(),
                seed=seed,
                async_mode=async_mode,
            )
            if req.async_mode:
                submitted = await runtime.job_manager.submit_orchestration_job(
                    req, poll_url_prefix="/api/v1/jobs"
                )
                return submitted.model_dump(mode="json")

            def _exec() -> dict[str, Any]:
                with runtime.get_session() as session:
                    resp = orchestrate_reasoning(
                        req,
                        session=session,
                        execution_mode=runtime.execution_mode,
                    )
                    return resp.model_dump(mode="json")

            return await asyncio.to_thread(_exec)
        except Exception as exc:
            _raise_structured_tool_error(exc)
            raise

    @server.tool(
        name="knowledge_search",
        description="Hybrid search over persistent mathematical knowledge memory (fingerprint, feature cosine, AST Jaccard, and text).",
    )
    def knowledge_search(
        query: str | None = None,
        domain: str | None = None,
        tier: KnowledgeTier | None = None,
        verification_status: VerificationStatus | None = None,
        structural_fingerprint: str | None = None,
        features: dict[str, float] | None = None,
        ast_tokens: list[str] | None = None,
        limit: int = 20,
    ) -> dict[str, Any]:
        try:
            _enforce_argument_size(
                {
                    "query": query,
                    "domain": domain,
                    "tier": tier,
                    "verification_status": verification_status,
                    "structural_fingerprint": structural_fingerprint,
                    "features": features,
                    "ast_tokens": ast_tokens,
                    "limit": limit,
                }
            )
            req = KnowledgeSearchRequest(
                query=query,
                domain=domain,
                tier=tier,
                verification_status=verification_status,
                structural_fingerprint=structural_fingerprint,
                features=features or {},
                ast_tokens=ast_tokens or [],
                limit=limit,
            )
            with runtime.get_session() as session:
                return KnowledgeRepository(session).search_knowledge(req).model_dump(mode="json")
        except Exception as exc:
            _raise_structured_tool_error(exc)
            raise

    @server.tool(
        name="knowledge_store",
        description="Persist a mathematical knowledge item enforcing strict anti-conflation tiers, deduplication, and atomic dependencies.",
    )
    def knowledge_store(
        title: str,
        domain: str,
        tier: KnowledgeTier,
        verification_status: VerificationStatus,
        statement_text: str,
        canonical_form: str | None = None,
        structural_fingerprint: str | None = None,
        payload: dict[str, Any] | None = None,
        verification_artifact_id: str | None = None,
        dependencies: list[DependencyEdgeInput] | None = None,
        on_duplicate: Literal[
            "return_existing", "create_version", "error"
        ] = "return_existing",
        reproducibility: ReproducibilityMetadata | None = None,
    ) -> dict[str, Any]:
        try:
            _enforce_argument_size(
                {
                    "title": title,
                    "domain": domain,
                    "tier": tier,
                    "verification_status": verification_status,
                    "statement_text": statement_text,
                    "canonical_form": canonical_form,
                    "structural_fingerprint": structural_fingerprint,
                    "payload": payload,
                    "verification_artifact_id": verification_artifact_id,
                    "dependencies": dependencies,
                    "on_duplicate": on_duplicate,
                    "reproducibility": reproducibility,
                }
            )
            repro = reproducibility or build_reproducibility_metadata(
                input_data={"title": title, "domain": domain, "statement_text": statement_text},
                algorithm="mcp_knowledge_store",
                algorithm_version="1.0.0",
                verification_status=verification_status,
                sandboxed=True,
            )
            req = KnowledgeCreateRequest(
                title=title,
                domain=domain,
                tier=tier,
                verification_status=verification_status,
                statement_text=statement_text,
                canonical_form=canonical_form,
                structural_fingerprint=structural_fingerprint,
                payload=payload or {},
                reproducibility=repro,
                verification_artifact_id=verification_artifact_id,
                dependencies=dependencies or [],
                on_duplicate=on_duplicate,
            )
            with runtime.get_session() as session:
                dto, created = KnowledgeRepository(session).create_item_with_status(req)
                out = dto.model_dump(mode="json")
                out["created"] = created
                return out
        except Exception as exc:
            _raise_structured_tool_error(exc)
            raise

    @server.tool(
        name="knowledge_dependencies",
        description="Retrieve the ancestor and descendant dependency DAG for a stored knowledge item.",
    )
    def knowledge_dependencies(item_id: str) -> dict[str, Any]:
        try:
            _enforce_argument_size({"item_id": item_id})
            with runtime.get_session() as session:
                return (
                    KnowledgeRepository(session)
                    .get_dependency_graph(item_id)
                    .model_dump(mode="json")
                )
        except Exception as exc:
            _raise_structured_tool_error(exc)
            raise

    @server.tool(
        name="verify_lean",
        description="Verify a named Lean 4 theorem via the 4-stage comment-aware, kernel, axiom, and elaborated signature audit.",
    )
    async def verify_lean(
        lean_source: str,
        theorem_name: str,
        expected_statement: str,
        knowledge_item_id: str | None = None,
        timeout_s: float = 30.0,
    ) -> dict[str, Any]:
        try:
            _enforce_argument_size(
                {
                    "lean_source": lean_source,
                    "theorem_name": theorem_name,
                    "expected_statement": expected_statement,
                    "knowledge_item_id": knowledge_item_id,
                    "timeout_s": timeout_s,
                }
            )
            req = LeanVerifyRequest(
                lean_source=lean_source,
                theorem_name=theorem_name,
                expected_statement=expected_statement,
                knowledge_item_id=knowledge_item_id,
                timeout_s=timeout_s,
            )
            cancellation_token = CancellationToken()

            def _exec() -> dict[str, Any]:
                with runtime.get_session() as session:
                    return verify_lean_code(
                        req,
                        session=session,
                        cancellation_token=cancellation_token,
                    ).model_dump(mode="json")

            try:
                return await asyncio.to_thread(_exec)
            except asyncio.CancelledError:
                cancellation_token.cancel("MCP request cancelled")
                raise
        except Exception as exc:
            _raise_structured_tool_error(exc)
            raise

    @server.tool(
        name="get_job_status",
        description="Check the execution status, progress, and result/error of an async MathMind job.",
    )
    def get_job_status(job_id: str) -> dict[str, Any]:
        try:
            _enforce_argument_size({"job_id": job_id})
            return runtime.job_manager.get_job(job_id).model_dump(mode="json")
        except Exception as exc:
            _raise_structured_tool_error(exc)
            raise

    @server.tool(
        name="cancel_job",
        description="Cancel a running or pending async MathMind job and terminate its worker subprocess.",
    )
    async def cancel_job(job_id: str) -> dict[str, Any]:
        try:
            _enforce_argument_size({"job_id": job_id})
            status = await runtime.job_manager.cancel_job(job_id)
            return status.model_dump(mode="json")
        except Exception as exc:
            _raise_structured_tool_error(exc)
            raise

    # ------------------------------------------------------------------
    # Guided MCP Prompts (agent workflows)
    # ------------------------------------------------------------------

    @server.prompt(
        name="investigate_problem",
        title="Investigate a mathematical problem",
        description=(
            "Guided investigation of a problem statement with structural analysis, "
            "representation search, invariant discovery, seeded experiments and prior "
            "knowledge retrieval, ending in an evidence-graded summary."
        ),
    )
    def investigate_problem(
        problem: str,
        domain: str = "auto",
        depth: int = 2,
    ) -> list[dict[str, Any]]:
        """Investigate *problem* using the full MathMind operator suite."""
        return [
            {
                "role": "user",
                "content": (
                    "You are investigating a mathematical problem with the MathMind MCP server.\n"
                    f"Problem: {problem}\n"
                    f"Domain hint: {domain}\n"
                    f"Search depth: {depth}\n\n"
                    "Work through these steps and keep every conclusion attributable:\n"
                    "1. Call analyze_structure on the problem (pass the domain hint) to obtain the "
                    "canonical form, structural fingerprint and symmetries.\n"
                    "2. Call search_representations with max_depth set to the search depth to look "
                    "for tractable algebraic, variable-change, recurrence, matrix or graph forms.\n"
                    "3. Call knowledge_search for related stored results before doing new work; "
                    "cite hits by id and tier and never treat CANDIDATE items as verified.\n"
                    "4. If a transition system, matrix, graph or algebraic relation is involved, "
                    "call discover_invariants with the matching system_type.\n"
                    "5. Call experiment (symbolic_sweep or bounded_exhaustive) to gather seeded "
                    "evidence for every conjecture you form; record the seed you used.\n"
                    "6. If a claim looks provable, call generate_intermediate_lemmas and then "
                    "verify_lean before calling it proved.\n\n"
                    "Final answer format: (a) exact structural facts, (b) computational evidence "
                    "with seeds and bounds, (c) open questions. Never label a claim VERIFIED "
                    "without a passing verify_lean artifact."
                ),
            }
        ]

    @server.prompt(
        name="discover_and_verify_invariant",
        title="Discover and verify an invariant",
        description=(
            "Discover an invariant for a dynamical, matrix, graph or algebraic system, "
            "stress-test it with experiments and conjecture attacks, then verify it in Lean 4."
        ),
    )
    def discover_and_verify_invariant(
        system_description: str,
        system_type: str = "transition",
        max_degree: int = 2,
    ) -> list[dict[str, Any]]:
        """Find, stress-test and verify an invariant for *system_description*."""
        return [
            {
                "role": "user",
                "content": (
                    "You are hunting for an invariant with the MathMind MCP server.\n"
                    f"System: {system_description}\n"
                    f"System type: {system_type} (one of transition, recurrence, matrix, graph, algebraic)\n"
                    f"Polynomial degree bound: {max_degree}\n\n"
                    "Workflow:\n"
                    "1. Call discover_invariants with system_type and the parsed transitions / "
                    "initial_state / matrix / edges / expression for the system above.\n"
                    "2. For each exact invariant returned, call experiment with "
                    "experiment_type='bounded_exhaustive' over a small state range to check it holds "
                    "on every reachable state (keep the seed and bounds).\n"
                    "3. Call attack_conjecture on the invariant as a claim to try to break it; if a "
                    "counterexample appears, refine with refine_abstraction or raise max_degree.\n"
                    "4. Only when the invariant survives, call generate_intermediate_lemmas and "
                    "then verify_lean with expected_statement exactly matching the invariant.\n"
                    "5. Store confirmed results with knowledge_store: CANDIDATE_KNOWLEDGE for "
                    "computational evidence, VERIFIED_KNOWLEDGE only with the Lean artifact id, "
                    "verification_status=VERIFIED and tier=VERIFIED_KNOWLEDGE.\n\n"
                    "Report the invariant, the evidence for it, and the verification tier it "
                    "actually reached."
                ),
            }
        ]

    @server.prompt(
        name="refute_or_repair_conjecture",
        title="Refute or repair a conjecture",
        description=(
            "Attack a conjecture with boundary cases, seeded trials and bounded search, then "
            "either record a minimal counterexample or repair the statement and re-test it."
        ),
    )
    def refute_or_repair_conjecture(
        conjecture: str,
        domain: str = "integers",
        variables: str = "",
    ) -> list[dict[str, Any]]:
        """Attempt to refute *conjecture*, repairing it when a counterexample is found."""
        variables_hint = variables or "infer free variables from the conjecture"
        return [
            {
                "role": "user",
                "content": (
                    "You are testing a conjecture with the MathMind MCP server.\n"
                    f"Conjecture: {conjecture}\n"
                    f"Domain: {domain}\n"
                    f"Variables: {variables_hint}\n\n"
                    "Workflow:\n"
                    "1. Call attack_conjecture with the domain, variables, a modest search_bound "
                    "and trials; it checks boundary cases, seeded random trials, bounded "
                    "exhaustive search and symbolic differences.\n"
                    "2. If a counterexample is returned, restate it precisely (values, why the "
                    "claim fails) and try to minimize it by shrinking the witness.\n"
                    "3. Repair the conjecture: add the missing hypothesis or restrict the domain, "
                    "then call attack_conjecture again on the repaired statement.\n"
                    "4. If no counterexample survives, call experiment to gather additional "
                    "seeded evidence and generate_intermediate_lemmas if you want to attempt a proof.\n"
                    "5. Persist the outcome with knowledge_store: verification_status=REFUTED "
                    "for a disproved statement (with the counterexample in payload), "
                    "CANDIDATE for a repaired-but-unproved statement.\n\n"
                    "Final answer: the verdict (REFUTED / REPAIRED / INCONCLUSIVE), the witness or "
                    "repair, and exactly which evidence supports it."
                ),
            }
        ]

    @server.prompt(
        name="formalize_and_verify_lean4",
        title="Formalize and verify in Lean 4",
        description=(
            "Turn an informal statement into a Lean 4 theorem, decompose it, run the 4-stage "
            "kernel audit and only promote to VERIFIED_KNOWLEDGE when the artifact passes."
        ),
    )
    def formalize_and_verify_lean4(
        statement: str,
        theorem_name: str = "main_theorem",
    ) -> list[dict[str, Any]]:
        """Formalize *statement* as *theorem_name* and drive it through Lean 4 verification."""
        return [
            {
                "role": "user",
                "content": (
                    "You are formalizing and verifying a statement with the MathMind MCP server.\n"
                    f"Informal statement: {statement}\n"
                    f"Theorem name: {theorem_name}\n\n"
                    "Workflow:\n"
                    "1. Call generate_intermediate_lemmas for the target statement to get a "
                    "topologically ordered proof plan with Lean skeletons.\n"
                    "2. Write a complete Lean 4 source declaring theorem "
                    f"{theorem_name!r}: imports first, no sorry/admit, no custom axioms, no "
                    "unsafeCast / set_option debug.skipKernelTC / lcProof / #eval / #check / #print.\n"
                    "3. Call verify_lean with lean_source, theorem_name and expected_statement "
                    "written exactly as the Lean type you intend (implicit arguments and coercions "
                    "included, e.g. 'forall (n : Nat), n + 0 = n').\n"
                    "4. Inspect the artifact: verified, statement_matched, axioms, "
                    "forbidden_constructs. Only verified=true with statement_matched=true, "
                    "intended axioms only (propext, Classical.choice, Quot.sound) and no "
                    "forbidden constructs counts as success. If it fails, fix the proof or the "
                    "statement formulation and re-run.\n"
                    "5. On success, call knowledge_store with tier=VERIFIED_KNOWLEDGE, "
                    "verification_status=VERIFIED and verification_artifact_id set to the "
                    "artifact id; include lean_source in payload so the claim can be re-verified.\n\n"
                    "Never present an unverified draft as proved."
                ),
            }
        ]

    return server


def _default_mcp_server() -> MCPServer:
    """Build the module-level server including configured transport authentication.

    When ``MATHMIND_API_TOKEN`` is set, the HTTP/SSE apps derived from
    ``mcp_server`` (``streamable_http_app()`` / ``sse_app()``) carry the
    bearer-auth middleware themselves instead of relying on ``main()``.
    """
    settings = get_settings()
    if settings.api_token:
        return create_mcp_server(
            api_token=settings.api_token,
            auth_resource_url=_http_resource_url(settings.mcp_host, settings.mcp_port),
        )
    return create_mcp_server()


mcp_server: MCPServer = _default_mcp_server()


def main(argv: list[str] | None = None) -> None:
    """CLI entrypoint for running the MathMind MCP 2.3.0 server."""
    settings = get_settings()
    parser = argparse.ArgumentParser(description="Run the MathMind MCP 2.3.0 server.")
    parser.add_argument(
        "--transport",
        choices=["stdio", "streamable-http", "sse"],
        default="stdio",
        help="MCP transport protocol (default: stdio)",
    )
    parser.add_argument(
        "--host",
        default=settings.mcp_host,
        help=(
            "Bind host for streamable-http / sse transports (default: 127.0.0.1). "
            "Non-loopback binds require MATHMIND_API_TOKEN unless "
            "MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1. stdio is local trust and ignores this."
        ),
    )
    parser.add_argument(
        "--port",
        type=int,
        default=settings.mcp_port,
        help="Bind port for streamable-http / sse transports (default: 8001)",
    )
    parser.add_argument(
        "--db-path",
        default=None,
        help="Optional SQLite DB path override",
    )
    parser.add_argument(
        "--execution-mode",
        choices=["subprocess", "in_process"],
        default=None,
        help="Optional operator execution mode override",
    )
    args = parser.parse_args(argv)

    # Ensure stdio transport never receives stray logging on stdout
    logging.basicConfig(
        level=getattr(logging, settings.log_level.upper(), logging.INFO),
        stream=sys.stderr,
    )

    if args.transport == "stdio":
        # Local trust: the stdio server is a child of the client process and
        # has no network listener, so no bind check or bearer token applies.
        server = (
            mcp_server
            if (args.db_path is None and args.execution_mode is None)
            else create_mcp_server(db_path=args.db_path, execution_mode=args.execution_mode)
        )
        server.run(transport="stdio")
        return

    # HTTP/SSE transports are network-exposed: fail closed unless the bind is
    # loopback, a bearer token is configured, or the explicit override is set.
    _enforce_transport_security(args.transport, args.host, settings)
    server = create_mcp_server(
        db_path=args.db_path,
        execution_mode=args.execution_mode,
        api_token=settings.api_token,
        auth_resource_url=_http_resource_url(args.host, args.port),
    )
    server.run(
        transport=args.transport,
        host=args.host,
        port=args.port,
        # Match the tool-argument cap at the HTTP transport boundary.
        max_request_body_size=MAX_MCP_ARGUMENT_BYTES,
    )


if __name__ == "__main__":
    main()
