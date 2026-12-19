"""Domain-specific exception hierarchy for MathMind."""

from __future__ import annotations

from typing import Any


class MathMindError(Exception):
    """Base exception for all MathMind domain and execution errors."""

    http_status: int = 400
    error_code: str = "MATHMIND_ERROR"

    def __init__(self, message: str, *, details: dict[str, Any] | None = None) -> None:
        super().__init__(message)
        self.message = message
        self.details = details or {}


class TierPromotionError(MathMindError):
    """Raised when attempting to store/promote into VERIFIED_KNOWLEDGE without valid Lean proof."""

    http_status = 422
    error_code = "TIER_PROMOTION_ERROR"


class UnsupportedNotationError(MathMindError):
    """Raised when an input expression contains unsupported mathematical notation."""

    http_status = 400
    error_code = "UNSUPPORTED_NOTATION"

    def __init__(
        self,
        message: str,
        token: str | None = None,
        position: int | None = None,
    ) -> None:
        details: dict[str, Any] = {}
        if token is not None:
            details["token"] = token
        if position is not None:
            details["position"] = position
        super().__init__(message, details=details)
        self.token = token
        self.position = position


class SandboxViolationError(MathMindError):
    """Raised when untrusted input or predicate violates sandbox rules."""

    http_status = 400
    error_code = "SANDBOX_VIOLATION"


class BudgetExceededError(MathMindError):
    """Raised when a computation exceeds wall time, CPU, memory, or iteration budget."""

    http_status = 408
    error_code = "BUDGET_EXCEEDED"

    def __init__(
        self,
        message: str,
        *,
        budget_kind: str = "wall_time",
        limit: float | int | None = None,
    ) -> None:
        details: dict[str, Any] = {"budget_kind": budget_kind}
        if limit is not None:
            details["limit"] = limit
        super().__init__(message, details=details)
        self.budget_kind = budget_kind
        self.limit = limit


class CancelledError(MathMindError):
    """Raised when an operation or job is cancelled via CancellationToken."""

    http_status = 409
    error_code = "OPERATION_CANCELLED"


class DuplicateKnowledgeError(MathMindError):
    """Raised when inserting duplicate knowledge with on_duplicate='error'."""

    http_status = 409
    error_code = "DUPLICATE_KNOWLEDGE"

    def __init__(self, message: str, *, existing_id: str | None = None) -> None:
        super().__init__(message, details={"existing_id": existing_id} if existing_id else {})
        self.existing_id = existing_id


class KnowledgeNotFoundError(MathMindError):
    """Raised when a referenced knowledge item, artifact, or job does not exist."""

    http_status = 404
    error_code = "NOT_FOUND"


class VerificationError(MathMindError):
    """Raised when formal verification fails or cannot be executed safely."""

    http_status = 422
    error_code = "VERIFICATION_ERROR"
