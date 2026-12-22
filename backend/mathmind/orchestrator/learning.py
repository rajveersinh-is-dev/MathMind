"""Interpretable empirical Learning Layer backed by real SQLite operator_executions telemetry.

Default strategy is UCB1 (frozen historical behaviour). Thompson
sampling (Beta-Bernoulli posterior draws from a seeded splitmix64
PRNG) is opt-in via ``strategy="thompson"`` and mirrors the Rust
``BanditStrategy::Thompson`` semantics, including replay stability
for identical (seed, telemetry) sequences.
"""

from __future__ import annotations

import math
from dataclasses import dataclass
from typing import Any, Literal

from sqlalchemy import select
from sqlalchemy.orm import Session

from mathmind.core.enums import VerificationStatus
from mathmind.core.reproducibility import utc_now_iso
from mathmind.core.schemas import (
    LearningTelemetryResponse,
    OperatorLearningStat,
    ReproducibilityMetadata,
    ScoreFactor,
)
from mathmind.knowledge.models import OperatorExecutionModel
from mathmind.knowledge.repository import KnowledgeRepository

DEFAULT_EXPLORATION_C = 0.35
DEFAULT_COST_WEIGHT = 0.15
DEFAULT_DURATION_SCALE_MS = 5000.0

_STRATEGIES = ("ucb1", "thompson")
_RNG_SEED_XOR = 0x9E3779B97F4A7C15
_MASK64 = (1 << 64) - 1


class _SplitMix64:
    """Deterministic splitmix64 PRNG (mirrors the Rust Thompson stream)."""

    def __init__(self, state: int) -> None:
        self._state = state & _MASK64

    def next_u64(self) -> int:
        self._state = (self._state + 0x9E3779B97F4A7C15) & _MASK64
        state = self._state
        state = ((state ^ (state >> 30)) * 0xBF58476D1CE4E5B9) & _MASK64
        state = ((state ^ (state >> 27)) * 0x94D049BB133111EB) & _MASK64
        return (state ^ (state >> 31)) & _MASK64

    def random(self) -> float:
        return (self.next_u64() >> 11) * (1.0 / 9007199254740992.0)

    def gauss(self) -> float:
        u1 = max(self.random(), 5e-324)
        u2 = self.random()
        return math.sqrt(-2.0 * math.log(u1)) * math.cos(2.0 * math.pi * u2)

    def gamma(self, shape: float) -> float:
        """Marsaglia-Tsang Gamma(shape, 1) draw."""
        if shape < 1.0:
            u = max(self.random(), 5e-324)
            return self.gamma(shape + 1.0) * (u ** (1.0 / shape))
        d = shape - 1.0 / 3.0
        c = 1.0 / math.sqrt(9.0 * d)
        while True:
            x = self.gauss()
            v = 1.0 + c * x
            if v <= 0.0:
                continue
            v = v * v * v
            u = self.random()
            if u < 1.0 - 0.0331 * (x * x) * (x * x):
                return d * v
            if math.log(u) < 0.5 * x * x + d * (1.0 - v + math.log(v)):
                return d * v

    def beta(self, alpha: float, beta_param: float) -> float:
        x = self.gamma(alpha)
        y = self.gamma(beta_param)
        total = x + y
        return max(0.0, min(1.0, x / total)) if total > 0.0 else 0.5


@dataclass(frozen=True)
class OperatorScoreResult:
    """Interpretable score and itemized factor breakdown for operator selection."""

    operator_name: str
    problem_class: str
    total_score: float
    factors: list[ScoreFactor]


class LearningLayer:
    """Queries real operator execution history from SQLite and computes interpretable UCB1 scores."""

    def __init__(
        self,
        session: Session | None = None,
        *,
        exploration_c: float = DEFAULT_EXPLORATION_C,
        cost_weight: float = DEFAULT_COST_WEIGHT,
        duration_scale_ms: float = DEFAULT_DURATION_SCALE_MS,
        strategy: Literal["ucb1", "thompson"] = "ucb1",
        seed: int = 0,
    ) -> None:
        if strategy not in _STRATEGIES:
            raise ValueError(
                f"unknown strategy {strategy!r} (expected 'ucb1' or 'thompson')"
            )
        self.session = session
        self.exploration_c = float(exploration_c)
        self.cost_weight = float(cost_weight)
        self.duration_scale_ms = max(1.0, float(duration_scale_ms))
        self.strategy = strategy
        self._rng = _SplitMix64(_RNG_SEED_XOR ^ ((int(seed) * _RNG_SEED_XOR) & _MASK64))

    def record_execution(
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
        session: Session | None = None,
    ) -> str | None:
        """Persist a real operator execution telemetry row into ``operator_executions``."""
        active_session = session or self.session
        if active_session is None:
            return None
        repo = KnowledgeRepository(active_session)
        return repo.record_operator_execution(
            operator_name=operator_name,
            problem_class=problem_class,
            verification_status=verification_status,
            success=success,
            verified_yield=verified_yield,
            refuted=refuted,
            duration_ms=duration_ms,
            cost_score=cost_score,
            input_summary=input_summary,
            reproducibility=reproducibility,
        )

    def get_telemetry(
        self,
        *,
        problem_class: str | None = None,
        session: Session | None = None,
    ) -> LearningTelemetryResponse:
        """Compute aggregated ``OperatorLearningStat`` rows from real SQLite executions only."""
        active_session = session or self.session
        if active_session is None:
            return LearningTelemetryResponse(total_executions=0, stats=[])

        stmt = select(OperatorExecutionModel)
        if problem_class is not None:
            stmt = stmt.where(OperatorExecutionModel.problem_class == problem_class)
        rows = active_session.execute(stmt).scalars().all()

        if not rows:
            return LearningTelemetryResponse(total_executions=0, stats=[])

        # Group by (operator_name, problem_class) and track total trials per problem_class
        groups: dict[tuple[str, str], list[OperatorExecutionModel]] = {}
        class_totals: dict[str, int] = {}
        for row in rows:
            key = (row.operator_name, row.problem_class)
            groups.setdefault(key, []).append(row)
            class_totals[row.problem_class] = class_totals.get(row.problem_class, 0) + 1

        stats: list[OperatorLearningStat] = []
        for (op_name, p_cls), items in sorted(groups.items()):
            trials = len(items)
            successes = sum(int(r.success) for r in items)
            verified_yields = sum(int(r.verified_yield) for r in items)
            refutations = sum(int(r.refuted) for r in items)
            avg_dur = sum(float(r.duration_ms) for r in items) / trials
            avg_cost = sum(float(r.cost_score) for r in items) / trials
            success_rate = successes / trials
            total_cls_runs = class_totals.get(p_cls, trials)

            ucb_bonus = self.exploration_c * math.sqrt(
                math.log(total_cls_runs + 1.0) / (trials + 1.0)
            )
            norm_dur = min(1.0, max(0.0, avg_dur / self.duration_scale_ms))
            ucb_preview = success_rate + ucb_bonus - self.cost_weight * norm_dur
            last_updated = max(r.created_at for r in items) or utc_now_iso()

            stats.append(
                OperatorLearningStat(
                    operator_name=op_name,
                    problem_class=p_cls,
                    trials=trials,
                    successes=successes,
                    verified_yields=verified_yields,
                    refutations=refutations,
                    avg_duration_ms=round(avg_dur, 4),
                    avg_cost_score=round(avg_cost, 6),
                    success_rate=round(success_rate, 6),
                    ucb_preview_score=round(ucb_preview, 6),
                    last_updated=last_updated,
                )
            )

        stats.sort(key=lambda s: (-s.ucb_preview_score, -s.trials, s.operator_name))
        return LearningTelemetryResponse(total_executions=len(rows), stats=stats)

    def score_operator(
        self,
        problem_class: str,
        operator_name: str,
        domain_fit: float,
        *,
        telemetry: LearningTelemetryResponse | None = None,
        session: Session | None = None,
    ) -> tuple[float, list[ScoreFactor]]:
        """Score an operator using the interpretable UCB1 + domain-fit + cost formula.

        ``total_score = domain_fit + empirical_success_rate
                        + exploration_c * sqrt(ln(total_runs + 1) / (op_runs + 1))
                        - cost_weight * normalized_avg_ms``
        """
        tel = telemetry or self.get_telemetry(problem_class=problem_class, session=session)
        matching_stats = [
            s
            for s in tel.stats
            if s.problem_class == problem_class and s.operator_name == operator_name
        ]
        cls_stats = [s for s in tel.stats if s.problem_class == problem_class]
        total_runs = sum(s.trials for s in cls_stats)

        if matching_stats:
            st = matching_stats[0]
            op_runs = st.trials
            emp_success = st.success_rate
            avg_dur = st.avg_duration_ms
            successes = st.successes
        else:
            op_runs = 0
            emp_success = 0.0
            avg_dur = 0.0
            successes = 0

        ucb_term = (
            self.exploration_c * math.sqrt(math.log(total_runs + 1.0) / (op_runs + 1.0))
            if total_runs > 0
            else 0.0
        )
        norm_ms = min(1.0, max(0.0, avg_dur / self.duration_scale_ms))
        cost_penalty = self.cost_weight * norm_ms

        if self.strategy == "thompson":
            alpha = float(successes) + 1.0
            beta_param = max(0.0, float(op_runs - successes)) + 1.0
            sample = self._rng.beta(alpha, beta_param)
            total_score = round(float(domain_fit) + sample - cost_penalty, 6)
            factors = [
                ScoreFactor(
                    factor="domain_fit",
                    value=round(float(domain_fit), 6),
                    weight=1.0,
                    explanation=f"Structural compatibility of '{operator_name}' with problem class '{problem_class}'.",
                ),
                ScoreFactor(
                    factor="thompson_sample",
                    value=round(sample, 6),
                    weight=1.0,
                    explanation=(
                        f"Thompson posterior sample from Beta(successes+1={alpha:.0}, "
                        f"failures+1={beta_param:.0}) over {op_runs} recorded execution(s) "
                        f"in '{problem_class}' (seeded PRNG, replay-stable)."
                    ),
                ),
                ScoreFactor(
                    factor="cost_penalty",
                    value=round(-cost_penalty, 6),
                    weight=self.cost_weight,
                    explanation=(
                        f"Normalized latency penalty (-{self.cost_weight}*min(1, {avg_dur:.1f}/{self.duration_scale_ms:.0f}ms))."
                    ),
                ),
            ]
            return total_score, factors

        total_score = round(
            float(domain_fit) + emp_success + ucb_term - cost_penalty,
            6,
        )

        factors = [
            ScoreFactor(
                factor="domain_fit",
                value=round(float(domain_fit), 6),
                weight=1.0,
                explanation=f"Structural compatibility of '{operator_name}' with problem class '{problem_class}'.",
            ),
            ScoreFactor(
                factor="empirical_success_rate",
                value=round(emp_success, 6),
                weight=1.0,
                explanation=(
                    f"Measured success rate over {op_runs} real execution(s) in '{problem_class}'."
                    if op_runs > 0
                    else f"No prior executions of '{operator_name}' in '{problem_class}' (neutral 0.0)."
                ),
            ),
            ScoreFactor(
                factor="ucb_exploration",
                value=round(ucb_term, 6),
                weight=self.exploration_c,
                explanation=(
                    f"UCB1 exploration term c*sqrt(ln({total_runs}+1)/({op_runs}+1)) with c={self.exploration_c}."
                ),
            ),
            ScoreFactor(
                factor="cost_penalty",
                value=round(-cost_penalty, 6),
                weight=self.cost_weight,
                explanation=(
                    f"Normalized latency penalty (-{self.cost_weight}*min(1, {avg_dur:.1f}/{self.duration_scale_ms:.0f}ms))."
                ),
            ),
        ]
        return total_score, factors

    def get_operator_stats_map(
        self,
        problem_class: str,
        *,
        session: Session | None = None,
    ) -> dict[str, Any]:
        """Return a JSON-serializable summary dict of per-operator stats for worker processes."""
        tel = self.get_telemetry(problem_class=problem_class, session=session)
        total_runs = sum(s.trials for s in tel.stats)
        return {
            "problem_class": problem_class,
            "total_runs": total_runs,
            "by_operator": {
                s.operator_name: {
                    "trials": s.trials,
                    "successes": s.successes,
                    "verified_yields": s.verified_yields,
                    "refutations": s.refutations,
                    "success_rate": s.success_rate,
                    "avg_duration_ms": s.avg_duration_ms,
                    "avg_cost_score": s.avg_cost_score,
                    "ucb_preview_score": s.ucb_preview_score,
                }
                for s in tel.stats
            },
        }
