"""FastAPI dependency providers backed by application state."""

from __future__ import annotations

from collections.abc import Generator
from typing import Literal

from fastapi import Request
from sqlalchemy import Engine
from sqlalchemy.orm import Session, sessionmaker

from mathmind.core.config import Settings, get_settings
from mathmind.core.registries import ServiceRegistry, default_registry
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.operators.job_manager import JobManager
from mathmind.orchestrator.learning import LearningLayer


def get_app_settings(request: Request) -> Settings:
    """Return Settings attached to app.state or fall back to cached settings."""
    settings = getattr(request.app.state, "settings", None)
    if isinstance(settings, Settings):
        return settings
    return get_settings()


def get_execution_mode(request: Request) -> Literal["subprocess", "in_process"] | None:
    """Return configured execution_mode override if set on app.state."""
    mode = getattr(request.app.state, "execution_mode", None)
    if mode in ("subprocess", "in_process"):
        return mode
    return get_app_settings(request).execution_mode


def get_engine(request: Request) -> Engine:
    """Return SQLAlchemy Engine initialized during app lifespan."""
    return request.app.state.engine


def get_session_factory(request: Request) -> sessionmaker[Session]:
    """Return SQLAlchemy sessionmaker initialized during app lifespan."""
    return request.app.state.session_factory


def get_db_session(request: Request) -> Generator[Session, None, None]:
    """Yield a scoped SQLAlchemy Session per request."""
    session_factory: sessionmaker[Session] = request.app.state.session_factory
    session = session_factory()
    try:
        yield session
    finally:
        session.close()


def get_repository(request: Request) -> Generator[KnowledgeRepository, None, None]:
    """Yield a transactional KnowledgeRepository bound to a request-scoped Session."""
    session_factory: sessionmaker[Session] = request.app.state.session_factory
    session = session_factory()
    try:
        yield KnowledgeRepository(session)
    finally:
        session.close()


def get_job_manager(request: Request) -> JobManager:
    """Return the active JobManager instance."""
    return request.app.state.job_manager


def get_learning_layer(request: Request) -> LearningLayer:
    """Return a LearningLayer instance."""
    return LearningLayer()


def get_service_registry(request: Request) -> ServiceRegistry:
    """Return the ServiceRegistry for optional demos/benchmarks modules."""
    reg = getattr(request.app.state, "service_registry", None)
    if isinstance(reg, ServiceRegistry):
        return reg
    return default_registry
