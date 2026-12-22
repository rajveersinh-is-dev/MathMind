"""Persistent Knowledge Repository with Anti-Conflation, DAG traversal, hybrid search, and export/import."""

from __future__ import annotations

import hashlib
import json
import os
import re
import uuid
from collections import deque
from typing import Any, Callable

from sqlalchemy import func, select, text
from sqlalchemy.exc import IntegrityError
from sqlalchemy.orm import Session

from mathmind.core.enums import (
    KnowledgeTier,
    VerificationStatus,
    is_tier_compatible_with_status,
)
from mathmind.core.errors import (
    DuplicateKnowledgeError,
    KnowledgeNotFoundError,
    TierPromotionError,
    VerificationError,
)
from mathmind.core.reproducibility import utc_now_iso
from mathmind.core.schemas import (
    ExperimentRecordDTO,
    JobStatusResponse,
    KnowledgeCreateRequest,
    KnowledgeDependencyEdge,
    KnowledgeExportBundle,
    KnowledgeGraphResponse,
    KnowledgeImportResponse,
    KnowledgeItemDTO,
    KnowledgeSearchMatch,
    KnowledgeSearchRequest,
    KnowledgeSearchResponse,
    LeanVerifyRequest,
    ReproducibilityMetadata,
    VerificationArtifactDTO,
)
from mathmind.knowledge.models import (
    ExperimentModel,
    JobModel,
    KnowledgeDependencyModel,
    KnowledgeItemModel,
    OperatorExecutionModel,
    VerificationArtifactModel,
)
from mathmind.knowledge.similarity import (
    compute_hybrid_score,
    compute_structural_fingerprint,
    cosine_similarity,
    extract_ast_tokens,
    extract_feature_vector,
    jaccard_similarity,
    text_similarity,
)

# Standard Lean axioms that may legitimately appear in a verified artifact.
_ALLOWED_STANDARD_AXIOMS: frozenset[str] = frozenset(
    {"propext", "Classical.choice", "Quot.sound"}
)

_PROCESS_INSTANCE_ID = f"{os.getpid()}-{uuid.uuid4().hex[:8]}"


def _normalize_claim_statement(value: str | None) -> str:
    """Normalize a statement for artifact-to-claim binding comparisons."""
    return re.sub(r"\s+", " ", (value or "").strip())


_LEAN_DECLARATION_PREFIX_RE = re.compile(r"^(?:theorem|lemma)\s+\S+\s*")


def _claim_statement_forms(value: str | None) -> set[str]:
    """Return the normalized proposition forms a statement text can denote.

    A statement may be recorded as a full Lean declaration
    (``theorem foo (n : Nat) : n + 0 = n``); the proposition such a declaration
    establishes is its type, i.e. everything after the declaration name.
    """
    normalized = _normalize_claim_statement(value)
    if not normalized:
        return set()
    forms = {normalized}
    declaration = _LEAN_DECLARATION_PREFIX_RE.match(normalized)
    if declaration:
        body = normalized[declaration.end() :].lstrip(":").strip()
        if body:
            forms.add(body)
    return forms


def _artifact_json_list(raw: str | None) -> list[str]:
    """Decode a JSON list column, returning a sentinel that never validates on corruption."""
    try:
        value = json.loads(raw or "[]")
    except (TypeError, ValueError):
        return ["<malformed>"]
    if not isinstance(value, list):
        return ["<malformed>"]
    return [str(entry) for entry in value]


def _statement_matches_claim(
    proved_statement: str | None,
    statement_text: str | None,
    canonical_form: str | None = None,
) -> bool:
    """Return True when the statement an artifact proved matches the stored claim.

    The artifact must match the claim's ``statement_text`` directly (after
    whitespace normalization). ``canonical_form`` is a client-supplied display
    alias and is deliberately never accepted as a substitute: nothing validates
    that it denotes the same proposition as ``statement_text``, so letting it
    certify a claim would re-open the anti-conflation hole where a genuine
    ``1 = 1`` artifact certifies the Riemann hypothesis.
    """
    del canonical_form  # Accepted for call-site compatibility; never authoritative.
    return bool(_claim_statement_forms(proved_statement) & _claim_statement_forms(statement_text))


def _artifact_to_dto(row: VerificationArtifactModel) -> VerificationArtifactDTO:
    return VerificationArtifactDTO(
        id=row.id,
        knowledge_item_id=row.knowledge_item_id,
        backend=row.backend,
        theorem_name=row.theorem_name,
        expected_statement=row.expected_statement,
        exit_code=row.exit_code,
        stdout=row.stdout,
        stderr=row.stderr,
        has_sorry=bool(row.has_sorry),
        forbidden_constructs=json.loads(row.forbidden_constructs_json or "[]"),
        axioms_used=json.loads(row.axioms_used_json or "[]"),
        unintended_axioms=json.loads(row.unintended_axioms_json or "[]"),
        statement_matched=bool(row.statement_matched),
        verified=bool(row.verified),
        environment=json.loads(row.environment_json or "{}"),
        created_at=row.created_at,
    )


def _item_to_dto(row: KnowledgeItemModel) -> KnowledgeItemDTO:
    return KnowledgeItemDTO(
        id=row.id,
        title=row.title,
        domain=row.domain,
        tier=KnowledgeTier(row.tier),
        verification_status=VerificationStatus(row.verification_status),
        statement_text=row.statement_text,
        canonical_form=row.canonical_form,
        structural_fingerprint=row.structural_fingerprint,
        payload=json.loads(row.payload_json or "{}"),
        reproducibility=ReproducibilityMetadata.model_validate_json(row.reproducibility_json),
        verification_artifact_id=row.verification_artifact_id,
        version=row.version,
        parent_version_id=row.parent_version_id,
        created_at=row.created_at,
        updated_at=row.updated_at,
    )


def _dep_to_dto(row: KnowledgeDependencyModel) -> KnowledgeDependencyEdge:
    return KnowledgeDependencyEdge(
        id=row.id,
        source_id=row.source_id,
        target_id=row.target_id,
        relation_type=row.relation_type,
        metadata=json.loads(row.metadata_json or "{}"),
        created_at=row.created_at,
    )


def _experiment_to_dto(row: ExperimentModel) -> ExperimentRecordDTO:
    return ExperimentRecordDTO(
        id=row.id,
        experiment_type=row.experiment_type,
        expression=row.expression,
        parameters=json.loads(row.parameters_json or "{}"),
        predicate=row.predicate,
        seed=row.seed,
        verification_status=VerificationStatus(row.verification_status),
        summary=json.loads(row.summary_json or "{}"),
        reproducibility=ReproducibilityMetadata.model_validate_json(row.reproducibility_json),
        created_at=row.created_at,
    )


def _job_to_dto(row: JobModel) -> JobStatusResponse:
    return JobStatusResponse(
        job_id=row.id,
        kind=row.kind,
        status=row.status,  # type: ignore[arg-type]
        progress=float(row.progress),
        result=json.loads(row.result_json) if row.result_json else None,
        error=row.error_text,
        created_at=row.created_at,
        updated_at=row.updated_at,
    )


def compute_bundle_checksum(
    *,
    bundle_version: str,
    items: list[KnowledgeItemDTO],
    dependencies: list[KnowledgeDependencyEdge],
    verification_artifacts: list[VerificationArtifactDTO],
) -> str:
    """Compute canonical SHA-256 checksum over bundle payload."""
    canonical_payload = {
        "bundle_version": bundle_version,
        "items": [i.model_dump(mode="json") for i in items],
        "dependencies": [d.model_dump(mode="json") for d in dependencies],
        "verification_artifacts": [
            v.model_dump(mode="json") for v in verification_artifacts
        ],
    }
    encoded = json.dumps(canonical_payload, sort_keys=True, separators=(",", ":")).encode(
        "utf-8"
    )
    return hashlib.sha256(encoded).hexdigest()


class KnowledgeRepository:
    """Transactional repository enforcing epistemic separation, versioning, DAG retrieval, and search."""

    def __init__(self, session: Session) -> None:
        self.session = session

    # ------------------------------------------------------------------
    # Anti-Conflation Validation
    # ------------------------------------------------------------------

    def _validate_artifact_for_verified(
        self,
        verification_artifact_id: str | None,
        *,
        statement_text: str | None = None,
        canonical_form: str | None = None,
        knowledge_item_id: str | None = None,
    ) -> VerificationArtifactModel:
        """Validate an artifact before it can certify a VERIFIED_KNOWLEDGE claim.

        Besides the artifact's own pass flags this enforces (a) a clean exit code,
        (b) that only standard Lean axioms were used, (c) that the artifact is not
        bound to a different knowledge item, and (d) that the statement the
        artifact actually proved matches the claim being stored.
        """
        if not verification_artifact_id:
            raise TierPromotionError(
                "Storing or promoting into VERIFIED_KNOWLEDGE requires a valid verification_artifact_id."
            )
        artifact = self.session.get(VerificationArtifactModel, verification_artifact_id)
        if artifact is None:
            raise TierPromotionError(
                f"Referenced VerificationArtifact {verification_artifact_id!r} does not exist."
            )
        unintended = _artifact_json_list(artifact.unintended_axioms_json)
        forbidden = _artifact_json_list(artifact.forbidden_constructs_json)
        axioms_used = _artifact_json_list(artifact.axioms_used_json)
        if (
            not bool(artifact.verified)
            or bool(artifact.has_sorry)
            or len(unintended) > 0
            or len(forbidden) > 0
            or not bool(artifact.statement_matched)
            or int(artifact.exit_code) != 0
        ):
            raise TierPromotionError(
                "VerificationArtifact failed formal Lean 4 checks; cannot enter VERIFIED_KNOWLEDGE."
            )
        nonstandard = [ax for ax in axioms_used if ax not in _ALLOWED_STANDARD_AXIOMS]
        if nonstandard:
            raise TierPromotionError(
                "VerificationArtifact used non-standard axioms "
                f"{nonstandard!r}; cannot enter VERIFIED_KNOWLEDGE."
            )
        if (
            artifact.knowledge_item_id
            and knowledge_item_id
            and artifact.knowledge_item_id != knowledge_item_id
        ):
            raise TierPromotionError(
                f"VerificationArtifact {artifact.id!r} is bound to knowledge item "
                f"{artifact.knowledge_item_id!r}, not {knowledge_item_id!r}."
            )
        if not _statement_matches_claim(
            artifact.expected_statement, statement_text, canonical_form
        ):
            raise TierPromotionError(
                "VerificationArtifact does not prove the statement of the knowledge claim "
                f"(artifact proves {artifact.expected_statement!r})."
            )
        return artifact

    def _enforce_epistemic_invariants(
        self,
        tier: KnowledgeTier,
        status: VerificationStatus,
        verification_artifact_id: str | None,
        *,
        statement_text: str | None = None,
        canonical_form: str | None = None,
        knowledge_item_id: str | None = None,
    ) -> None:
        if not is_tier_compatible_with_status(tier, status):
            raise TierPromotionError(
                f"VerificationStatus {status.value!r} is not permitted in tier {tier.value!r}."
            )
        if tier == KnowledgeTier.VERIFIED_KNOWLEDGE:
            self._validate_artifact_for_verified(
                verification_artifact_id,
                statement_text=statement_text,
                canonical_form=canonical_form,
                knowledge_item_id=knowledge_item_id,
            )

    # ------------------------------------------------------------------
    # Knowledge CRUD, Deduplication & Versioning
    # ------------------------------------------------------------------

    def _find_latest_duplicate(
        self, fingerprint: str, canonical_form: str, tier: str
    ) -> KnowledgeItemModel | None:
        """Return the newest item matching the repository dedup key."""
        return (
            self.session.execute(
                select(KnowledgeItemModel)
                .where(
                    KnowledgeItemModel.structural_fingerprint == fingerprint,
                    KnowledgeItemModel.canonical_form == canonical_form,
                    KnowledgeItemModel.tier == tier,
                )
                .order_by(KnowledgeItemModel.version.desc())
            )
            .scalars()
            .first()
        )

    def create_item_with_status(
        self, req: KnowledgeCreateRequest
    ) -> tuple[KnowledgeItemDTO, bool]:
        """Insert a knowledge item enforcing anti-conflation, deduplication, and atomic dependencies.

        Returns ``(item_dto, created)`` where ``created`` is False if ``on_duplicate='return_existing'``
        returned an existing record.
        """
        if req.tier == KnowledgeTier.VERIFIED_KNOWLEDGE:
            # canonical_form is only a display/search alias, never a
            # certification input; for verified items derive it from the
            # authoritative statement so a client cannot index a proven claim
            # under a misleading alias (C5T-02).
            canonical_form = req.statement_text.strip()
        else:
            canonical_form = (req.canonical_form or req.statement_text).strip()
        item_id = f"ki_{uuid.uuid4().hex[:16]}"
        self._enforce_epistemic_invariants(
            req.tier,
            req.verification_status,
            req.verification_artifact_id,
            statement_text=req.statement_text,
            canonical_form=canonical_form,
            knowledge_item_id=item_id,
        )

        fingerprint = (
            req.structural_fingerprint
            or compute_structural_fingerprint(canonical_form, req.domain)
        )

        existing = self._find_latest_duplicate(
            fingerprint, canonical_form, req.tier.value
        )

        parent_version_id: str | None = None
        next_version = 1
        if existing is not None:
            if req.on_duplicate == "return_existing":
                return _item_to_dto(existing), False
            if req.on_duplicate == "error":
                raise DuplicateKnowledgeError(
                    f"Duplicate knowledge item exists in tier {req.tier.value!r}",
                    existing_id=existing.id,
                )
            if req.on_duplicate == "create_version":
                parent_version_id = existing.id
                next_version = int(existing.version) + 1

        # Validate dependency targets before inserting
        for dep in req.dependencies:
            target = self.session.get(KnowledgeItemModel, dep.target_id)
            if target is None:
                raise KnowledgeNotFoundError(
                    f"Dependency target knowledge item {dep.target_id!r} not found."
                )

        now = utc_now_iso()

        def _build_row(version: int, parent_id: str | None) -> KnowledgeItemModel:
            return KnowledgeItemModel(
                id=item_id,
                title=req.title,
                domain=req.domain,
                tier=req.tier.value,
                verification_status=req.verification_status.value,
                statement_text=req.statement_text,
                canonical_form=canonical_form,
                structural_fingerprint=fingerprint,
                payload_json=json.dumps(req.payload),
                reproducibility_json=req.reproducibility.model_dump_json(),
                verification_artifact_id=req.verification_artifact_id,
                version=version,
                parent_version_id=parent_id,
                created_at=now,
                updated_at=now,
            )

        row = _build_row(next_version, parent_version_id)
        try:
            self.session.add(row)
            self.session.flush()
        except IntegrityError:
            # A concurrent create won the check-then-insert race and the
            # unique dedup index rejected this row. Resolve it exactly like a
            # duplicate found by the SELECT above. Rolling back is safe here:
            # nothing this method added has been committed yet.
            self.session.rollback()
            existing = self._find_latest_duplicate(
                fingerprint, canonical_form, req.tier.value
            )
            if existing is None:
                raise
            if req.on_duplicate == "return_existing":
                return _item_to_dto(existing), False
            if req.on_duplicate == "error":
                raise DuplicateKnowledgeError(
                    f"Duplicate knowledge item exists in tier {req.tier.value!r}",
                    existing_id=existing.id,
                ) from None
            # create_version: retry once against the now-current version.
            parent_version_id = existing.id
            next_version = int(existing.version) + 1
            row = _build_row(next_version, parent_version_id)
            self.session.add(row)
            try:
                self.session.flush()
            except IntegrityError as exc:
                self.session.rollback()
                raise DuplicateKnowledgeError(
                    "Concurrent version creation conflict for the same knowledge item",
                    existing_id=existing.id,
                ) from exc

        for dep in req.dependencies:
            dep_row = KnowledgeDependencyModel(
                id=f"kd_{uuid.uuid4().hex[:16]}",
                source_id=item_id,
                target_id=dep.target_id,
                relation_type=dep.relation_type,
                metadata_json=json.dumps(dep.metadata),
                created_at=now,
            )
            self.session.add(dep_row)

        if req.verification_artifact_id:
            art = self.session.get(
                VerificationArtifactModel, req.verification_artifact_id
            )
            if art is not None and not art.knowledge_item_id:
                art.knowledge_item_id = item_id

        self.session.commit()
        return _item_to_dto(row), True

    def create_item(self, req: KnowledgeCreateRequest) -> KnowledgeItemDTO:
        """Insert a knowledge item and return its DTO."""
        dto, _ = self.create_item_with_status(req)
        return dto

    def promote_to_verified(
        self,
        item_id: str,
        verification_artifact_id: str,
    ) -> KnowledgeItemDTO:
        """Promote an existing knowledge item to VERIFIED_KNOWLEDGE as a new version."""
        source = self.session.get(KnowledgeItemModel, item_id)
        if source is None:
            raise KnowledgeNotFoundError(f"Knowledge item {item_id!r} not found.")

        # canonical_form is a display/search alias; on promotion derive it
        # from the authoritative statement instead of carrying a potentially
        # misleading client-supplied alias into a verified item (C5T-02).
        canonical_form = source.statement_text.strip()
        self._enforce_epistemic_invariants(
            KnowledgeTier.VERIFIED_KNOWLEDGE,
            VerificationStatus.VERIFIED,
            verification_artifact_id,
            statement_text=source.statement_text,
            canonical_form=canonical_form,
            knowledge_item_id=source.id,
        )

        now = utc_now_iso()
        new_id = f"ki_{uuid.uuid4().hex[:16]}"
        promoted = KnowledgeItemModel(
            id=new_id,
            title=source.title,
            domain=source.domain,
            tier=KnowledgeTier.VERIFIED_KNOWLEDGE.value,
            verification_status=VerificationStatus.VERIFIED.value,
            statement_text=source.statement_text,
            canonical_form=canonical_form,
            structural_fingerprint=source.structural_fingerprint,
            payload_json=source.payload_json,
            reproducibility_json=source.reproducibility_json,
            verification_artifact_id=verification_artifact_id,
            version=int(source.version) + 1,
            parent_version_id=source.id,
            created_at=now,
            updated_at=now,
        )
        self.session.add(promoted)
        try:
            self.session.flush()
        except IntegrityError as exc:
            # Another process promoted the same source concurrently.
            self.session.rollback()
            raise DuplicateKnowledgeError(
                f"Knowledge item {source.id!r} was already promoted concurrently",
                existing_id=source.id,
            ) from exc

        dep_row = KnowledgeDependencyModel(
            id=f"kd_{uuid.uuid4().hex[:16]}",
            source_id=new_id,
            target_id=source.id,
            relation_type="DERIVED_FROM",
            metadata_json=json.dumps({"promotion": "VERIFIED_KNOWLEDGE"}),
            created_at=now,
        )
        self.session.add(dep_row)

        art = self.session.get(VerificationArtifactModel, verification_artifact_id)
        if art is not None and not art.knowledge_item_id:
            art.knowledge_item_id = new_id

        self.session.commit()
        return _item_to_dto(promoted)

    def get_item(self, item_id: str) -> KnowledgeItemDTO:
        row = self.session.get(KnowledgeItemModel, item_id)
        if row is None:
            raise KnowledgeNotFoundError(f"Knowledge item {item_id!r} not found.")
        return _item_to_dto(row)

    def list_items(
        self,
        *,
        tier: KnowledgeTier | None = None,
        domain: str | None = None,
        verification_status: VerificationStatus | None = None,
        limit: int = 100,
        offset: int = 0,
    ) -> list[KnowledgeItemDTO]:
        stmt = select(KnowledgeItemModel)
        if tier is not None:
            stmt = stmt.where(KnowledgeItemModel.tier == tier.value)
        if domain is not None:
            stmt = stmt.where(KnowledgeItemModel.domain == domain)
        if verification_status is not None:
            stmt = stmt.where(
                KnowledgeItemModel.verification_status == verification_status.value
            )
        stmt = (
            stmt.order_by(KnowledgeItemModel.created_at.desc())
            .offset(offset)
            .limit(limit)
        )
        rows = self.session.execute(stmt).scalars().all()
        return [_item_to_dto(r) for r in rows]

    def detect_contradictions(self) -> dict[str, Any]:
        """Detect epistemic contradictions and exact dedup-key collisions.

        Mirror of the Rust ``detect_contradictions``: groups by stored
        canonical form; ``hard`` = VERIFIED + REFUTED coexist for one
        canonical claim, ``soft`` = REFUTED coexists with
        CANDIDATE/EXPERIMENTAL. Duplicate groups share the full dedup
        key ``(structural_fingerprint, canonical_form, tier, version)``
        — impossible through current write paths, so any hit is a
        legacy/import artifact. Grouping is by stored canonical text,
        not semantic equivalence.
        """
        stmt = select(
            KnowledgeItemModel.id,
            KnowledgeItemModel.canonical_form,
            KnowledgeItemModel.structural_fingerprint,
            KnowledgeItemModel.tier,
            KnowledgeItemModel.version,
            KnowledgeItemModel.verification_status,
        ).order_by(
            KnowledgeItemModel.canonical_form,
            KnowledgeItemModel.structural_fingerprint,
            KnowledgeItemModel.tier,
            KnowledgeItemModel.version,
            KnowledgeItemModel.id,
        )
        by_canonical: dict[str, tuple[list[str], list[str], list[str]]] = {}
        by_dedup_key: dict[tuple[str, str, str, int], list[str]] = {}
        items_scanned = 0
        for item_id, canonical, fingerprint, tier, version, status in self.session.execute(stmt).all():
            items_scanned += 1
            canonical_key = (canonical or "").strip()
            if canonical_key:
                verified_ids, refuted_ids, unverified_ids = by_canonical.setdefault(
                    canonical_key, ([], [], [])
                )
                if status == VerificationStatus.VERIFIED.value:
                    verified_ids.append(item_id)
                elif status == VerificationStatus.REFUTED.value:
                    refuted_ids.append(item_id)
                else:
                    unverified_ids.append(item_id)
            if fingerprint and str(fingerprint).strip():
                key = (str(fingerprint), canonical or "", str(tier), int(version or 0))
                by_dedup_key.setdefault(key, []).append(item_id)

        contradictions: list[dict[str, Any]] = []
        for canonical_form, (verified_ids, refuted_ids, unverified_ids) in by_canonical.items():
            if not refuted_ids:
                continue
            if verified_ids:
                severity = "hard"
            elif unverified_ids:
                severity = "soft"
            else:
                continue
            contradictions.append(
                {
                    "canonical_form": canonical_form,
                    "severity": severity,
                    "verified_ids": verified_ids,
                    "refuted_ids": refuted_ids,
                    "unverified_ids": unverified_ids,
                }
            )
        duplicate_groups = [
            {
                "structural_fingerprint": fingerprint,
                "canonical_form": canonical,
                "tier": tier,
                "version": version,
                "item_ids": item_ids,
            }
            for (fingerprint, canonical, tier, version), item_ids in by_dedup_key.items()
            if len(item_ids) > 1
        ]

        # Stale dependents: BFS backwards over DEPENDS_ON/DERIVED_FROM
        # edges from every hard-contradicted item (soft groups do not
        # stale dependents). Mirror of the Rust detector.
        stale_dependents: list[dict[str, Any]] = []
        hard_ids = {
            item_id
            for group in contradictions
            if group["severity"] == "hard"
            for item_id in (*group["verified_ids"], *group["refuted_ids"])
        }
        if hard_ids:
            dep_stmt = select(
                KnowledgeDependencyModel.source_id,
                KnowledgeDependencyModel.target_id,
            ).where(
                KnowledgeDependencyModel.relation_type.in_(
                    ["DEPENDS_ON", "DERIVED_FROM"]
                )
            )
            dependents_of: dict[str, list[str]] = {}
            for source_id, target_id in self.session.execute(dep_stmt).all():
                dependents_of.setdefault(target_id, []).append(source_id)
            for targets in dependents_of.values():
                targets.sort()
            visited = set(hard_ids)
            queue: list[tuple[str, int]] = [(item_id, 0) for item_id in sorted(hard_ids)]
            while queue:
                current, depth = queue.pop(0)
                for dependent in dependents_of.get(current, []):
                    if dependent not in visited:
                        visited.add(dependent)
                        stale_dependents.append(
                            {
                                "item_id": dependent,
                                "via_item_id": current,
                                "depth": depth + 1,
                            }
                        )
                        queue.append((dependent, depth + 1))
            stale_dependents.sort(key=lambda e: (e["depth"], e["item_id"]))

        return {
            "contradictions": contradictions,
            "duplicate_groups": duplicate_groups,
            "stale_dependents": stale_dependents,
            "items_scanned": items_scanned,
        }

    # ------------------------------------------------------------------
    # Cycle-Guarded DAG Dependency Traversal
    # ------------------------------------------------------------------

    def add_dependency(
        self,
        source_id: str,
        target_id: str,
        relation_type: str,
        metadata: dict[str, Any] | None = None,
    ) -> KnowledgeDependencyEdge:
        if self.session.get(KnowledgeItemModel, source_id) is None:
            raise KnowledgeNotFoundError(f"Source item {source_id!r} not found.")
        if self.session.get(KnowledgeItemModel, target_id) is None:
            raise KnowledgeNotFoundError(f"Target item {target_id!r} not found.")

        row = KnowledgeDependencyModel(
            id=f"kd_{uuid.uuid4().hex[:16]}",
            source_id=source_id,
            target_id=target_id,
            relation_type=relation_type,
            metadata_json=json.dumps(metadata or {}),
            created_at=utc_now_iso(),
        )
        self.session.add(row)
        self.session.commit()
        return _dep_to_dto(row)

    def get_dependency_graph(self, root_id: str) -> KnowledgeGraphResponse:
        """Traverse ancestor (outgoing) and descendant (incoming) dependencies with cycle protection."""
        root_row = self.session.get(KnowledgeItemModel, root_id)
        if root_row is None:
            raise KnowledgeNotFoundError(f"Knowledge item {root_id!r} not found.")

        all_edges = self.session.execute(select(KnowledgeDependencyModel)).scalars().all()
        outgoing: dict[str, list[KnowledgeDependencyModel]] = {}
        incoming: dict[str, list[KnowledgeDependencyModel]] = {}
        for edge in all_edges:
            outgoing.setdefault(edge.source_id, []).append(edge)
            incoming.setdefault(edge.target_id, []).append(edge)

        collected_edges: dict[str, KnowledgeDependencyEdge] = {}
        ancestor_ids: list[str] = []
        seen_ancestors: set[str] = {root_id}
        q_anc: deque[str] = deque([root_id])
        while q_anc:
            curr = q_anc.popleft()
            for edge in outgoing.get(curr, []):
                collected_edges[edge.id] = _dep_to_dto(edge)
                if edge.target_id not in seen_ancestors:
                    seen_ancestors.add(edge.target_id)
                    ancestor_ids.append(edge.target_id)
                    q_anc.append(edge.target_id)

        descendant_ids: list[str] = []
        seen_descendants: set[str] = {root_id}
        q_desc: deque[str] = deque([root_id])
        while q_desc:
            curr = q_desc.popleft()
            for edge in incoming.get(curr, []):
                collected_edges[edge.id] = _dep_to_dto(edge)
                if edge.source_id not in seen_descendants:
                    seen_descendants.add(edge.source_id)
                    descendant_ids.append(edge.source_id)
                    q_desc.append(edge.source_id)

        all_node_ids = [root_id] + [
            nid for nid in ancestor_ids + descendant_ids if nid != root_id
        ]
        unique_node_ids = list(dict.fromkeys(all_node_ids))
        node_rows = (
            self.session.execute(
                select(KnowledgeItemModel).where(KnowledgeItemModel.id.in_(unique_node_ids))
            )
            .scalars()
            .all()
        )
        node_map = {r.id: _item_to_dto(r) for r in node_rows}

        return KnowledgeGraphResponse(
            root_id=root_id,
            nodes=[node_map[nid] for nid in unique_node_ids if nid in node_map],
            edges=list(collected_edges.values()),
            ancestors=[node_map[nid] for nid in ancestor_ids if nid in node_map],
            descendants=[node_map[nid] for nid in descendant_ids if nid in node_map],
        )

    # ------------------------------------------------------------------
    # Hybrid Structural + Feature + AST Token + Text Search
    # ------------------------------------------------------------------

    def search_knowledge(self, req: KnowledgeSearchRequest) -> KnowledgeSearchResponse:
        stmt = select(KnowledgeItemModel)
        if req.domain is not None:
            stmt = stmt.where(KnowledgeItemModel.domain == req.domain)
        if req.tier is not None:
            stmt = stmt.where(KnowledgeItemModel.tier == req.tier.value)
        if req.verification_status is not None:
            stmt = stmt.where(
                KnowledgeItemModel.verification_status == req.verification_status.value
            )

        rows = self.session.execute(stmt).scalars().all()
        query_str = (req.query or "").strip()
        query_features = dict(req.features)
        if not query_features and query_str:
            query_features = extract_feature_vector(query_str, req.domain or "")

        query_tokens = list(req.ast_tokens)
        if not query_tokens and query_str:
            query_tokens = extract_ast_tokens(query_str)

        has_query_text = bool(query_str)
        has_features = bool(query_features)
        has_tokens = bool(query_tokens)

        matches: list[KnowledgeSearchMatch] = []
        for row in rows:
            dto = _item_to_dto(row)
            exact_fp = bool(
                req.structural_fingerprint
                and row.structural_fingerprint == req.structural_fingerprint
            )
            item_expr = row.canonical_form or row.statement_text
            item_features = dto.payload.get("features")
            if not isinstance(item_features, dict) or not item_features:
                item_features = extract_feature_vector(item_expr, row.domain)
            item_tokens = dto.payload.get("ast_tokens")
            if not isinstance(item_tokens, list) or not item_tokens:
                item_tokens = extract_ast_tokens(item_expr)

            cos_sim = cosine_similarity(query_features, item_features) if has_features else 0.0
            jac_sim = jaccard_similarity(query_tokens, item_tokens) if has_tokens else 0.0
            txt_sim = (
                text_similarity(
                    query_str, f"{row.title} {row.statement_text} {row.canonical_form}"
                )
                if has_query_text
                else 0.0
            )
            score = compute_hybrid_score(
                exact_fingerprint=exact_fp,
                cosine_sim=cos_sim,
                jaccard_sim=jac_sim,
                text_sim=txt_sim,
                has_query_text=has_query_text,
                has_features=has_features,
                has_tokens=has_tokens,
            )
            # If caller provided no query criteria at all, assign neutral score 1.0
            if not (exact_fp or has_query_text or has_features or has_tokens):
                score = 1.0
            matches.append(
                KnowledgeSearchMatch(
                    item=dto,
                    score=round(score, 6),
                    exact_fingerprint_match=exact_fp,
                    cosine_similarity=round(cos_sim, 6),
                    jaccard_similarity=round(jac_sim, 6),
                    text_match_score=round(txt_sim, 6),
                )
            )

        matches.sort(
            key=lambda m: (m.score, m.exact_fingerprint_match, m.item.created_at),
            reverse=True,
        )
        limited = matches[: req.limit]
        return KnowledgeSearchResponse(total=len(matches), results=limited)

    # ------------------------------------------------------------------
    # Export & Re-Verified Import Bundle
    # ------------------------------------------------------------------

    def export_bundle(
        self, *, tier: KnowledgeTier | None = None
    ) -> KnowledgeExportBundle:
        item_stmt = select(KnowledgeItemModel)
        if tier is not None:
            item_stmt = item_stmt.where(KnowledgeItemModel.tier == tier.value)
        item_stmt = item_stmt.order_by(KnowledgeItemModel.created_at.asc())
        item_rows = self.session.execute(item_stmt).scalars().all()
        items = [_item_to_dto(r) for r in item_rows]
        item_ids = {i.id for i in items}

        dep_rows = (
            self.session.execute(
                select(KnowledgeDependencyModel).where(
                    KnowledgeDependencyModel.source_id.in_(item_ids),
                    KnowledgeDependencyModel.target_id.in_(item_ids),
                )
            )
            .scalars()
            .all()
            if item_ids
            else []
        )
        dependencies = [_dep_to_dto(d) for d in dep_rows]

        artifact_ids = {
            i.verification_artifact_id
            for i in items
            if i.verification_artifact_id is not None
        }
        art_rows = (
            self.session.execute(
                select(VerificationArtifactModel).where(
                    VerificationArtifactModel.id.in_(artifact_ids)
                )
            )
            .scalars()
            .all()
            if artifact_ids
            else []
        )
        artifacts = [_artifact_to_dto(a) for a in art_rows]

        checksum = compute_bundle_checksum(
            bundle_version="1.0",
            items=items,
            dependencies=dependencies,
            verification_artifacts=artifacts,
        )
        return KnowledgeExportBundle(
            bundle_version="1.0",
            exported_at=utc_now_iso(),
            checksum_sha256=checksum,
            items=items,
            dependencies=dependencies,
            verification_artifacts=artifacts,
        )

    def import_bundle(
        self,
        bundle: KnowledgeExportBundle,
        *,
        lean_verifier: Callable[[LeanVerifyRequest], VerificationArtifactDTO] | None = None,
    ) -> KnowledgeImportResponse:
        """Import a KnowledgeExportBundle after verifying checksum and re-verifying VERIFIED items via Lean 4."""
        expected_checksum = compute_bundle_checksum(
            bundle_version=bundle.bundle_version,
            items=bundle.items,
            dependencies=bundle.dependencies,
            verification_artifacts=bundle.verification_artifacts,
        )
        if bundle.checksum_sha256 != expected_checksum:
            raise VerificationError(
                "KnowledgeExportBundle SHA-256 checksum mismatch; bundle may be corrupted or tampered."
            )

        if lean_verifier is None:
            from mathmind.verification.lean_backend import verify_lean_code

            def _default_verifier(req: LeanVerifyRequest) -> VerificationArtifactDTO:
                return verify_lean_code(req, session=self.session)

            lean_verifier = _default_verifier

        artifact_map: dict[str, VerificationArtifactDTO] = {
            art.id: art for art in bundle.verification_artifacts
        }

        imported_count = 0
        skipped_count = 0
        downgraded_ids: list[str] = []
        warnings: list[str] = []
        imported_ids: list[str] = []

        # Map original bundle item IDs to stored item IDs for dependency restoration
        id_remap: dict[str, str] = {}
        # Dedup keys already claimed by this import; mirrors the DB unique index.
        imported_dedup_keys: set[tuple[str, str, str, int]] = set()

        for item in bundle.items:
            existing = self.session.execute(
                select(KnowledgeItemModel).where(KnowledgeItemModel.id == item.id)
            ).scalar_one_or_none()
            if existing is not None:
                skipped_count += 1
                id_remap[item.id] = existing.id
                continue

            target_tier = item.tier
            target_status = item.verification_status
            target_artifact_id: str | None = None
            item_payload = dict(item.payload)

            if item.tier == KnowledgeTier.VERIFIED_KNOWLEDGE:
                orig_art = (
                    artifact_map.get(item.verification_artifact_id)
                    if item.verification_artifact_id
                    else None
                )
                lean_source = item_payload.get("lean_source")
                theorem_name = (
                    item_payload.get("theorem_name")
                    or (orig_art.theorem_name if orig_art else "")
                )
                expected_stmt = (
                    item_payload.get("expected_statement")
                    or (orig_art.expected_statement if orig_art else "")
                )

                reverified_ok = False
                if (
                    isinstance(lean_source, str)
                    and lean_source.strip()
                    and theorem_name
                    and expected_stmt
                ):
                    local_art = lean_verifier(
                        LeanVerifyRequest(
                            lean_source=lean_source,
                            theorem_name=theorem_name,
                            expected_statement=expected_stmt,
                            knowledge_item_id=item.id,
                        )
                    )
                    if (
                        local_art.verified
                        and local_art.exit_code == 0
                        and not local_art.has_sorry
                        and not local_art.unintended_axioms
                        and not local_art.forbidden_constructs
                        and local_art.statement_matched
                        and all(
                            ax in _ALLOWED_STANDARD_AXIOMS
                            for ax in local_art.axioms_used
                        )
                        and _statement_matches_claim(
                            local_art.expected_statement,
                            item.statement_text,
                            item.canonical_form,
                        )
                    ):
                        # Ensure artifact exists in session if custom verifier didn't persist it
                        if (
                            self.session.get(VerificationArtifactModel, local_art.id)
                            is None
                        ):
                            self.save_verification_artifact(local_art)
                        reverified_ok = True
                        target_artifact_id = local_art.id

                if not reverified_ok:
                    target_tier = KnowledgeTier.CANDIDATE_KNOWLEDGE
                    target_status = VerificationStatus.CANDIDATE
                    target_artifact_id = None
                    downgraded_ids.append(item.id)
                    item_payload["downgraded_from"] = KnowledgeTier.VERIFIED_KNOWLEDGE.value
                    warnings.append(
                        f"Item {item.id!r} ({item.title}) downgraded to CANDIDATE_KNOWLEDGE: "
                        "local Lean 4 re-verification failed or source unavailable."
                    )

            # Bundle-supplied artifacts are untrusted data: their claimed flags
            # are never persisted as trusted verification. Items that are not
            # locally re-verified are imported without an artifact reference.
            if (
                target_artifact_id is None
                and item.verification_artifact_id
                and item.verification_artifact_id in artifact_map
            ):
                warnings.append(
                    f"Item {item.id!r} ({item.title}) references bundle artifact "
                    f"{item.verification_artifact_id!r}; imported artifacts are not "
                    "trusted and were discarded. Re-verify locally with Lean to obtain "
                    "a trusted artifact."
                )

            # canonical_form is just a display/search alias; for a verified
            # item derive it from the authoritative statement instead of
            # trusting the bundle-supplied alias (C5T-02).
            stored_canonical_form = (
                item.statement_text.strip()
                if target_tier == KnowledgeTier.VERIFIED_KNOWLEDGE
                else item.canonical_form
            )

            # Enforce anti-conflation before DB insert
            self._enforce_epistemic_invariants(
                target_tier,
                target_status,
                target_artifact_id,
                statement_text=item.statement_text,
                canonical_form=stored_canonical_form,
                knowledge_item_id=item.id,
            )

            # Respect the unique dedup index: never insert a second row with
            # the same (fingerprint, canonical_form, tier, version).
            dedup_key = (
                item.structural_fingerprint,
                stored_canonical_form,
                target_tier.value,
                int(item.version),
            )
            duplicate = None
            if dedup_key not in imported_dedup_keys:
                duplicate = self.session.execute(
                    select(KnowledgeItemModel).where(
                        KnowledgeItemModel.structural_fingerprint
                        == item.structural_fingerprint,
                        KnowledgeItemModel.canonical_form == stored_canonical_form,
                        KnowledgeItemModel.tier == target_tier.value,
                        KnowledgeItemModel.version == item.version,
                    )
                ).scalars().first()
            if dedup_key in imported_dedup_keys or duplicate is not None:
                skipped_count += 1
                if duplicate is not None:
                    id_remap[item.id] = duplicate.id
                warnings.append(
                    f"Item {item.id!r} ({item.title}) skipped: an item with the same "
                    "structural fingerprint, canonical form, tier and version already exists."
                )
                continue
            imported_dedup_keys.add(dedup_key)

            now = utc_now_iso()
            row = KnowledgeItemModel(
                id=item.id,
                title=item.title,
                domain=item.domain,
                tier=target_tier.value,
                verification_status=target_status.value,
                statement_text=item.statement_text,
                canonical_form=stored_canonical_form,
                structural_fingerprint=item.structural_fingerprint,
                payload_json=json.dumps(item_payload),
                reproducibility_json=item.reproducibility.model_dump_json(),
                verification_artifact_id=target_artifact_id,
                version=item.version,
                parent_version_id=None,  # resolved if parent imported
                created_at=item.created_at,
                updated_at=now,
            )
            self.session.add(row)
            id_remap[item.id] = item.id
            imported_ids.append(item.id)
            imported_count += 1

        try:
            self.session.flush()
        except IntegrityError as exc:
            # A concurrent import claimed the same dedup key after our check.
            self.session.rollback()
            raise DuplicateKnowledgeError(
                "Knowledge bundle import conflicts with an existing item's "
                "dedup key (fingerprint/canonical_form/tier/version)."
            ) from exc

        for dep in bundle.dependencies:
            src = id_remap.get(dep.source_id)
            tgt = id_remap.get(dep.target_id)
            if not src or not tgt:
                continue
            if self.session.get(KnowledgeDependencyModel, dep.id) is not None:
                continue
            self.session.add(
                KnowledgeDependencyModel(
                    id=dep.id,
                    source_id=src,
                    target_id=tgt,
                    relation_type=dep.relation_type,
                    metadata_json=json.dumps(dep.metadata),
                    created_at=dep.created_at,
                )
            )

        self.session.commit()
        return KnowledgeImportResponse(
            imported_count=imported_count,
            skipped_count=skipped_count,
            downgraded_ids=downgraded_ids,
            warnings=warnings,
            imported_ids=imported_ids,
        )

    # ------------------------------------------------------------------
    # Verification Artifacts, Experiments, Operator Executions & Jobs
    # ------------------------------------------------------------------

    def save_verification_artifact(
        self, artifact: VerificationArtifactDTO
    ) -> VerificationArtifactDTO:
        row = VerificationArtifactModel(
            id=artifact.id,
            knowledge_item_id=artifact.knowledge_item_id,
            backend=artifact.backend,
            theorem_name=artifact.theorem_name,
            expected_statement=artifact.expected_statement,
            exit_code=artifact.exit_code,
            stdout=artifact.stdout,
            stderr=artifact.stderr,
            has_sorry=1 if artifact.has_sorry else 0,
            forbidden_constructs_json=json.dumps(artifact.forbidden_constructs),
            axioms_used_json=json.dumps(artifact.axioms_used),
            unintended_axioms_json=json.dumps(artifact.unintended_axioms),
            statement_matched=1 if artifact.statement_matched else 0,
            verified=1 if artifact.verified else 0,
            environment_json=json.dumps(artifact.environment),
            created_at=artifact.created_at,
        )
        self.session.add(row)
        self.session.commit()
        return artifact

    def get_verification_artifact(self, artifact_id: str) -> VerificationArtifactDTO:
        row = self.session.get(VerificationArtifactModel, artifact_id)
        if row is None:
            raise KnowledgeNotFoundError(
                f"VerificationArtifact {artifact_id!r} not found."
            )
        return _artifact_to_dto(row)

    def list_verification_artifacts(self, limit: int = 100) -> list[VerificationArtifactDTO]:
        rows = (
            self.session.execute(
                select(VerificationArtifactModel)
                .order_by(VerificationArtifactModel.created_at.desc())
                .limit(limit)
            )
            .scalars()
            .all()
        )
        return [_artifact_to_dto(r) for r in rows]

    def save_experiment(
        self,
        *,
        experiment_type: str,
        expression: str,
        parameters: dict[str, Any],
        predicate: str | None,
        seed: int | None,
        verification_status: VerificationStatus,
        summary: dict[str, Any],
        reproducibility: ReproducibilityMetadata,
        experiment_id: str | None = None,
    ) -> ExperimentRecordDTO:
        eid = experiment_id or f"exp_{uuid.uuid4().hex[:16]}"
        now = utc_now_iso()
        row = ExperimentModel(
            id=eid,
            experiment_type=experiment_type,
            expression=expression,
            parameters_json=json.dumps(parameters),
            predicate=predicate,
            seed=seed,
            verification_status=verification_status.value,
            summary_json=json.dumps(summary),
            reproducibility_json=reproducibility.model_dump_json(),
            created_at=now,
        )
        self.session.add(row)
        self.session.commit()
        return _experiment_to_dto(row)

    def list_experiments(self, limit: int = 100) -> list[ExperimentRecordDTO]:
        rows = (
            self.session.execute(
                select(ExperimentModel)
                .order_by(ExperimentModel.created_at.desc())
                .limit(limit)
            )
            .scalars()
            .all()
        )
        return [_experiment_to_dto(r) for r in rows]

    def record_operator_execution(
        self,
        *,
        operator_name: str,
        problem_class: str,
        verification_status: VerificationStatus,
        success: bool,
        verified_yield: bool,
        refuted: bool,
        duration_ms: float,
        cost_score: float,
        input_summary: str,
        reproducibility: ReproducibilityMetadata,
    ) -> str:
        exec_id = f"opx_{uuid.uuid4().hex[:16]}"
        row = OperatorExecutionModel(
            id=exec_id,
            operator_name=operator_name,
            problem_class=problem_class,
            verification_status=verification_status.value,
            success=1 if success else 0,
            verified_yield=1 if verified_yield else 0,
            refuted=1 if refuted else 0,
            duration_ms=float(duration_ms),
            cost_score=float(cost_score),
            input_summary=input_summary,
            reproducibility_json=reproducibility.model_dump_json(),
            created_at=utc_now_iso(),
        )
        self.session.add(row)
        self.session.commit()
        return exec_id

    def create_job(
        self,
        *,
        kind: str,
        request_data: dict[str, Any],
        job_id: str | None = None,
        status: str = "PENDING",
    ) -> JobStatusResponse:
        jid = job_id or f"job_{uuid.uuid4().hex[:16]}"
        now = utc_now_iso()
        row = JobModel(
            id=jid,
            kind=kind,
            status=status,
            progress=0.0,
            request_json=json.dumps(request_data),
            result_json=None,
            error_text=None,
            created_at=now,
            updated_at=now,
        )
        self.session.add(row)
        self.session.flush()
        # Ownership metadata is maintained with raw SQL: it is an operational
        # column used by orphan reconciliation, not part of the public DTO.
        self.session.execute(
            text(
                "UPDATE jobs SET owner_pid = :pid, owner_instance = :instance, "
                "heartbeat_at = :now WHERE id = :jid"
            ),
            {
                "pid": os.getpid(),
                "instance": _PROCESS_INSTANCE_ID,
                "now": now,
                "jid": jid,
            },
        )
        self.session.commit()
        return _job_to_dto(row)

    def update_job(
        self,
        job_id: str,
        *,
        status: str | None = None,
        progress: float | None = None,
        result: dict[str, Any] | None = None,
        error: str | None = None,
    ) -> JobStatusResponse:
        row = self.session.get(JobModel, job_id)
        if row is None:
            raise KnowledgeNotFoundError(f"Job {job_id!r} not found.")
        if status is not None:
            row.status = status
        if progress is not None:
            row.progress = float(progress)
        if result is not None:
            row.result_json = json.dumps(result)
        if error is not None:
            row.error_text = error
        now = utc_now_iso()
        row.updated_at = now
        # Refresh the ownership heartbeat so a live owner is never mistaken
        # for an orphan by another API/MCP process.
        self.session.execute(
            text("UPDATE jobs SET heartbeat_at = :now WHERE id = :jid"),
            {"now": now, "jid": job_id},
        )
        self.session.commit()
        return _job_to_dto(row)

    def get_job(self, job_id: str) -> JobStatusResponse:
        row = self.session.get(JobModel, job_id)
        if row is None:
            raise KnowledgeNotFoundError(f"Job {job_id!r} not found.")
        return _job_to_dto(row)

    def list_jobs(self, limit: int = 100) -> list[JobStatusResponse]:
        rows = (
            self.session.execute(
                select(JobModel).order_by(JobModel.created_at.desc()).limit(limit)
            )
            .scalars()
            .all()
        )
        return [_job_to_dto(r) for r in rows]

    def get_tier_counts(self) -> dict[KnowledgeTier, int]:
        counts: dict[KnowledgeTier, int] = {tier: 0 for tier in KnowledgeTier}
        rows = self.session.execute(
            select(KnowledgeItemModel.tier, func.count(KnowledgeItemModel.id)).group_by(
                KnowledgeItemModel.tier
            )
        ).all()
        for tier_val, cnt in rows:
            counts[KnowledgeTier(tier_val)] = int(cnt)
        return counts

    def get_job_status_counts(self) -> dict[str, int]:
        counts: dict[str, int] = {
            "PENDING": 0,
            "RUNNING": 0,
            "COMPLETED": 0,
            "FAILED": 0,
            "CANCELLED": 0,
        }
        rows = self.session.execute(
            select(JobModel.status, func.count(JobModel.id)).group_by(JobModel.status)
        ).all()
        for st, cnt in rows:
            counts[str(st)] = int(cnt)
        return counts
