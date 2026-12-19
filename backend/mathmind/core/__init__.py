"""Core MathMind contracts, configuration, reproducibility, sandbox, and worker runner."""

from mathmind.core.cancellation import CancellationToken
from mathmind.core.config import Settings, get_settings, reset_settings_cache
from mathmind.core.enums import (
    TIER_ALLOWED_STATUSES,
    KnowledgeTier,
    VerificationStatus,
    is_tier_compatible_with_status,
)
from mathmind.core.errors import (
    BudgetExceededError,
    CancelledError,
    DuplicateKnowledgeError,
    KnowledgeNotFoundError,
    MathMindError,
    SandboxViolationError,
    TierPromotionError,
    UnsupportedNotationError,
    VerificationError,
)
from mathmind.core.registries import (
    BenchmarkServiceProtocol,
    DemoRegistryProtocol,
    ServiceRegistry,
    default_registry,
)
from mathmind.core.reproducibility import (
    build_execution_environment,
    build_reproducibility_metadata,
    clear_environment_probe_cache,
    utc_now_iso,
)
from mathmind.core.sandbox import (
    parse_safe_equation,
    parse_safe_expression,
    rewrite_postfix_factorial,
    run_sandboxed_predicate,
    split_equation,
)
from mathmind.core.worker_runner import Win32JobObject, WorkerExecutionResult, run_with_budget

__all__ = [
    "BenchmarkServiceProtocol",
    "BudgetExceededError",
    "CancellationToken",
    "CancelledError",
    "DemoRegistryProtocol",
    "DuplicateKnowledgeError",
    "KnowledgeNotFoundError",
    "KnowledgeTier",
    "MathMindError",
    "SandboxViolationError",
    "ServiceRegistry",
    "Settings",
    "TIER_ALLOWED_STATUSES",
    "TierPromotionError",
    "UnsupportedNotationError",
    "VerificationError",
    "VerificationStatus",
    "Win32JobObject",
    "WorkerExecutionResult",
    "build_execution_environment",
    "build_reproducibility_metadata",
    "clear_environment_probe_cache",
    "default_registry",
    "get_settings",
    "is_tier_compatible_with_status",
    "parse_safe_equation",
    "parse_safe_expression",
    "reset_settings_cache",
    "rewrite_postfix_factorial",
    "run_sandboxed_predicate",
    "run_with_budget",
    "split_equation",
    "utc_now_iso",
]
