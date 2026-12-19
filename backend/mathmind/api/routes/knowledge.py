"""Persistent mathematical knowledge CRUD, DAG traversal, hybrid search, and export/import endpoints."""

from __future__ import annotations

import asyncio

from fastapi import APIRouter, Depends, Query
from fastapi.responses import JSONResponse
from sqlalchemy.orm import Session, sessionmaker

from mathmind.api.dependencies import get_db_session, get_session_factory
from mathmind.core.enums import KnowledgeTier, VerificationStatus
from mathmind.core.schemas import (
    KnowledgeCreateRequest,
    KnowledgeExportBundle,
    KnowledgeGraphResponse,
    KnowledgeImportResponse,
    KnowledgeItemDTO,
    KnowledgeSearchRequest,
    KnowledgeSearchResponse,
)
from mathmind.knowledge.repository import KnowledgeRepository

router = APIRouter(prefix="/api/v1/knowledge", tags=["knowledge"])


@router.get("", response_model=list[KnowledgeItemDTO])
def list_knowledge(
    tier: KnowledgeTier | None = Query(default=None),
    domain: str | None = Query(default=None),
    verification_status: VerificationStatus | None = Query(default=None),
    limit: int = Query(default=100, ge=1, le=500),
    offset: int = Query(default=0, ge=0),
    session: Session = Depends(get_db_session),
) -> list[KnowledgeItemDTO]:
    """List persisted knowledge items with optional tier, domain, and status filters."""
    return KnowledgeRepository(session).list_items(
        tier=tier,
        domain=domain,
        verification_status=verification_status,
        limit=limit,
        offset=offset,
    )


@router.post("", response_model=KnowledgeItemDTO)
def create_knowledge(
    request: KnowledgeCreateRequest,
    session: Session = Depends(get_db_session),
) -> JSONResponse:
    """Create a knowledge item enforcing anti-conflation, deduplication, and atomic dependencies."""
    dto, created = KnowledgeRepository(session).create_item_with_status(request)
    status_code = 201 if created else 200
    return JSONResponse(status_code=status_code, content=dto.model_dump(mode="json"))


@router.post("/search", response_model=KnowledgeSearchResponse)
def search_knowledge(
    request: KnowledgeSearchRequest,
    session: Session = Depends(get_db_session),
) -> KnowledgeSearchResponse:
    """Run hybrid structural fingerprint, feature cosine, AST Jaccard, and text search."""
    return KnowledgeRepository(session).search_knowledge(request)


@router.get("/export", response_model=KnowledgeExportBundle)
def export_knowledge(
    tier: KnowledgeTier | None = Query(default=None),
    session: Session = Depends(get_db_session),
) -> KnowledgeExportBundle:
    """Export knowledge items, dependencies, and verification artifacts with SHA-256 checksum."""
    return KnowledgeRepository(session).export_bundle(tier=tier)


@router.post("/import", response_model=KnowledgeImportResponse)
async def import_knowledge(
    bundle: KnowledgeExportBundle,
    session_factory: sessionmaker[Session] = Depends(get_session_factory),
) -> KnowledgeImportResponse:
    """Import a KnowledgeExportBundle after checksum validation and Lean 4 re-verification."""

    def _run_import() -> KnowledgeImportResponse:
        with session_factory() as session:
            return KnowledgeRepository(session).import_bundle(bundle)

    return await asyncio.to_thread(_run_import)


@router.get("/{item_id}", response_model=KnowledgeItemDTO)
def get_knowledge_item(
    item_id: str,
    session: Session = Depends(get_db_session),
) -> KnowledgeItemDTO:
    """Retrieve a single knowledge item by ID."""
    return KnowledgeRepository(session).get_item(item_id)


@router.get("/{item_id}/dependencies", response_model=KnowledgeGraphResponse)
def get_knowledge_dependencies(
    item_id: str,
    session: Session = Depends(get_db_session),
) -> KnowledgeGraphResponse:
    """Retrieve full ancestor and descendant dependency DAG for a knowledge item."""
    return KnowledgeRepository(session).get_dependency_graph(item_id)
