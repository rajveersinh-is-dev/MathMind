"""FastAPI route modules for MathMind REST API."""

from mathmind.api.routes.benchmarks_demos import router as benchmarks_demos_router
from mathmind.api.routes.experiments import router as experiments_router
from mathmind.api.routes.jobs import router as jobs_router
from mathmind.api.routes.knowledge import router as knowledge_router
from mathmind.api.routes.operators import router as operators_router
from mathmind.api.routes.orchestrator import router as orchestrator_router
from mathmind.api.routes.system import router as system_router
from mathmind.api.routes.verification import router as verification_router

__all__ = [
    "benchmarks_demos_router",
    "experiments_router",
    "jobs_router",
    "knowledge_router",
    "operators_router",
    "orchestrator_router",
    "system_router",
    "verification_router",
]
