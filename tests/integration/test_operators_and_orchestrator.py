"""Integration tests for all 11 reasoning operators, UCB1 orchestrator, and SQLite telemetry."""

from __future__ import annotations

from sqlalchemy import select
from sqlalchemy.orm import Session

from mathmind.core.enums import VerificationStatus
from mathmind.core.schemas import OperatorOutput, OrchestrateRequest
from mathmind.knowledge.models import OperatorExecutionModel
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.operators.registry import OPERATOR_REGISTRY, invoke_operator, list_operators
from mathmind.orchestrator.engine import orchestrate_reasoning
from mathmind.orchestrator.learning import LearningLayer


def test_all_11_operators_via_invoke_operator_and_telemetry(db_session: Session) -> None:
    assert len(OPERATOR_REGISTRY) == 11
    assert len(list_operators()) == 11
    repo = KnowledgeRepository(db_session)

    invocations = [
        (
            "analyze_structure",
            {"expression": "(x + y)^2", "domain": "expression", "compare_with": "x^2 + 2*x*y + y^2"},
        ),
        (
            "search_representations",
            {"expression": "x^2 + 4*x*y + y^2", "domain": "expression", "max_depth": 2},
        ),
        (
            "discover_invariants",
            {
                "system_type": "transition",
                "transitions": {"x": "x + 2", "y": "y - 2"},
                "initial_state": {"x": 1, "y": 5},
                "max_degree": 2,
            },
        ),
        (
            "transfer_analogy",
            {
                "source": {"group_name": "Z_4"},
                "target": {"matrix": [[0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1], [1, 0, 0, 0]]},
                "source_claim": "abelian",
            },
        ),
        (
            "find_recursive_structure",
            {"sequence": [0, 1, 1, 2, 3, 5, 8, 13], "max_order": 4},
        ),
        (
            "attack_conjecture",
            {"conjecture": "n^2 + n + 41 is prime", "domain": "naturals", "search_bound": 42, "trials": 50},
        ),
        (
            "abstract_problem",
            {"problem": {"modulus": 5}},
        ),
        (
            "refine_abstraction",
            {
                "problem": {"modulus": 5, "operation": "add"},
                "current_abstraction": "Monoid",
                "required_properties": ["invertibility"],
            },
        ),
        (
            "experiment",
            {
                "experiment_type": "symbolic_sweep",
                "expression": "n*(n+1)/2",
                "parameters": {"n": [1, 2, 3, 4]},
            },
        ),
        (
            "generate_intermediate_lemmas",
            {"target_statement": "(a + b)^2 = a^2 + 2*a*b + b^2", "domain": "naturals", "max_lemmas": 4},
        ),
        (
            "rank_reasoning_paths",
            {"problem": {"expression": "(x + y)^2 - (x^2 + 2*x*y + y^2)"}, "objective": "balanced", "max_paths": 3},
        ),
    ]

    for op_name, payload in invocations:
        out = invoke_operator(
            op_name,
            payload,
            execution_mode="in_process",
            seed=20261215,
            session=db_session,
            repository=repo,
        )
        assert isinstance(out, OperatorOutput)
        assert out.operator_name == op_name
        assert out.verification_status != VerificationStatus.VERIFIED
        assert len(out.candidates) >= 1 or out.verification_status == VerificationStatus.REFUTED

    # Verify real SQLite operator_executions telemetry persistence
    rows = db_session.execute(select(OperatorExecutionModel)).scalars().all()
    assert len(rows) == 11
    recorded_ops = {r.operator_name for r in rows}
    assert recorded_ops == set(OPERATOR_REGISTRY.keys())


def test_adaptive_orchestrator_ucb1_and_score_factors(db_session: Session) -> None:
    repo = KnowledgeRepository(db_session)
    req = OrchestrateRequest(
        problem={
            "title": "Conjecture refutation",
            "conjecture": "x^2 > x",
            "domain": "integers",
            "search_bound": 10,
        },
        goal="Refute false conjecture and decompose restrictions",
        max_steps=3,
        seed=20261215,
    )
    resp = orchestrate_reasoning(
        req,
        session=db_session,
        repository=repo,
        execution_mode="in_process",
    )
    assert resp.problem_class == "conjecture_verification"
    assert 1 <= len(resp.steps) <= 3
    assert resp.final_verification_status == VerificationStatus.REFUTED
    for step in resp.steps:
        factor_names = {sf.factor for sf in step.rationale_breakdown}
        assert {
            "domain_fit",
            "empirical_success_rate",
            "ucb_exploration",
            "cost_penalty",
        } <= factor_names
        assert all(sf.explanation for sf in step.rationale_breakdown)

    # Check LearningLayer UCB1 telemetry reflects real SQLite runs
    tel = LearningLayer(db_session).get_telemetry(problem_class="conjecture_verification")
    assert tel.total_executions == len(resp.steps)
    assert len(tel.stats) >= 1
    assert all(st.trials >= 1 and st.ucb_preview_score is not None for st in tel.stats)
