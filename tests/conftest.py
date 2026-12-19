"""Shared pytest fixtures for MathMind test suites using isolated temporary SQLite databases."""

from __future__ import annotations

from collections.abc import Generator
from pathlib import Path

import pytest
from fastapi.testclient import TestClient
from sqlalchemy import Engine
from sqlalchemy.orm import Session, sessionmaker

from mathmind.api.app import create_app
from mathmind.core.enums import VerificationStatus
from mathmind.core.registries import ServiceRegistry
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.schemas import ReproducibilityMetadata
from mathmind.knowledge.db import init_db
from mathmind.knowledge.repository import KnowledgeRepository


@pytest.fixture()
def isolated_db_path(tmp_path: Path) -> Path:
    """Return an isolated SQLite database path under pytest tmp_path."""
    return tmp_path / "mathmind_test.db"


@pytest.fixture()
def db_session_factory(
    isolated_db_path: Path,
) -> Generator[tuple[Engine, sessionmaker[Session]], None, None]:
    """Initialize an isolated SQLite DB with migrations and yield (engine, session_factory)."""
    engine, session_factory = init_db(isolated_db_path)
    try:
        yield engine, session_factory
    finally:
        engine.dispose()


@pytest.fixture()
def db_session(
    db_session_factory: tuple[Engine, sessionmaker[Session]],
) -> Generator[Session, None, None]:
    """Yield an isolated SQLAlchemy Session bound to a temporary SQLite DB."""
    _engine, session_factory = db_session_factory
    with session_factory() as session:
        yield session


@pytest.fixture()
def repo(db_session: Session) -> KnowledgeRepository:
    """Return a KnowledgeRepository bound to an isolated temporary DB session."""
    return KnowledgeRepository(db_session)


@pytest.fixture()
def api_client(isolated_db_path: Path) -> Generator[TestClient, None, None]:
    """FastAPI TestClient configured with isolated DB and in_process execution mode."""
    registry = ServiceRegistry()
    app = create_app(
        db_path=isolated_db_path,
        execution_mode="in_process",
        service_registry=registry,
        auto_register_services=True,
    )
    with TestClient(app) as client:
        yield client


@pytest.fixture()
def unmounted_api_client(isolated_db_path: Path) -> Generator[TestClient, None, None]:
    """FastAPI TestClient with an empty ServiceRegistry (benchmarks/demos unmounted -> 503)."""
    registry = ServiceRegistry()
    app = create_app(
        db_path=isolated_db_path,
        execution_mode="in_process",
        service_registry=registry,
        auto_register_services=False,
    )
    with TestClient(app) as client:
        yield client


@pytest.fixture()
def subprocess_api_client(isolated_db_path: Path) -> Generator[TestClient, None, None]:
    """FastAPI TestClient configured with real subprocess execution mode (Win32 Job Object)."""
    registry = ServiceRegistry()
    app = create_app(
        db_path=isolated_db_path,
        execution_mode="subprocess",
        service_registry=registry,
        auto_register_services=False,
    )
    with TestClient(app) as client:
        yield client


@pytest.fixture()
def sample_reproducibility() -> ReproducibilityMetadata:
    """Return a valid ReproducibilityMetadata DTO for knowledge storage tests."""
    return build_reproducibility_metadata(
        input_data={"expression": "(x + 1)^2 - (x^2 + 2*x + 1)"},
        algorithm="unit_test_fixture",
        algorithm_version="1.0.0",
        random_seed=20261215,
        output_data={"simplified": "0"},
        verification_status=VerificationStatus.CANDIDATE,
        duration_ms=1.5,
        sandboxed=True,
    )
