"""Demo 04: False Conjecture Refutation, Minimal Counterexample & Weakest Correction."""

from __future__ import annotations

import json
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

from mathmind.core.enums import KnowledgeTier, VerificationStatus
from mathmind.core.schemas import DemoDescriptor, DemoRunResultDTO, KnowledgeCreateRequest
from mathmind.knowledge.db import init_db
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.operators.registry import invoke_operator

DEMO_ID = "demo_04_false_conjecture_refutation"

DEMO_DESCRIPTOR = DemoDescriptor(
    demo_id=DEMO_ID,
    title="Demo 04: False Conjecture Refutation & Weakest Correction",
    description=(
        "Attacks false conjectures (Euler's prime-generating polynomial and n^2 > n) "
        "to discover minimal counterexample witnesses, stores refuted records in "
        "REJECTED_OR_INVALID_RESULTS, and proposes weakest domain restrictions without "
        "mutating the original conjecture."
    ),
    operators_used=["attack_conjecture", "experiment"],
)


def run_demo(*, seed: int = 20261215) -> DemoRunResultDTO:
    """Execute Demo 04 end-to-end against an isolated temporary SQLite database."""
    t0 = time.perf_counter()

    with tempfile.TemporaryDirectory(prefix="mathmind_demo_04_") as tmp_dir:
        db_path = Path(tmp_dir) / "demo_04.sqlite3"
        engine, session_factory = init_db(db_path)
        try:
            with session_factory() as session:
                repo = KnowledgeRepository(session)

                # 1. Euler's prime-generating polynomial conjecture: prime(n^2 + n + 41)
                euler_conj = "prime(n^2 + n + 41)"
                euler_attack = invoke_operator(
                    "attack_conjecture",
                    {
                        "conjecture": euler_conj,
                        "domain": "naturals",
                        "search_bound": 45,
                        "trials": 80,
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 2. False inequality conjecture with weakest restriction: n^2 > n
                ineq_conj = "n^2 > n"
                ineq_attack = invoke_operator(
                    "attack_conjecture",
                    {
                        "conjecture": ineq_conj,
                        "domain": "integers",
                        "search_bound": 12,
                        "trials": 60,
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 3. Bounded exhaustive experiment probing n^2 - n > 0 across [-3, 6]
                exp_out = invoke_operator(
                    "experiment",
                    {
                        "experiment_type": "bounded_exhaustive",
                        "expression": "n^2 - n",
                        "parameters": {"n": list(range(-3, 7))},
                        "predicate": "result > 0",
                        "trials": 20,
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                euler_ce = euler_attack.reproducibility.output.get("minimal_counterexample")
                ineq_ce = ineq_attack.reproducibility.output.get("minimal_counterexample")
                ineq_restrictions = ineq_attack.reproducibility.output.get(
                    "suggested_restrictions", []
                )
                euler_restrictions = euler_attack.reproducibility.output.get(
                    "suggested_restrictions", []
                )

                # Verify original conjecture strings were never mutated
                euler_original_preserved = (
                    euler_attack.reproducibility.input.get("conjecture") == euler_conj
                )
                ineq_original_preserved = (
                    ineq_attack.reproducibility.input.get("conjecture") == ineq_conj
                )

                # Store refuted conjectures strictly in REJECTED_OR_INVALID_RESULTS
                stored_euler = repo.create_item(
                    KnowledgeCreateRequest(
                        title=f"Refuted Conjecture: {euler_conj}",
                        domain="number_theory",
                        tier=KnowledgeTier.REJECTED_OR_INVALID_RESULTS,
                        verification_status=VerificationStatus.REFUTED,
                        statement_text=euler_conj,
                        canonical_form=euler_conj,
                        payload={
                            "minimal_counterexample": euler_ce,
                            "suggested_restrictions": euler_restrictions,
                        },
                        reproducibility=euler_attack.reproducibility,
                    )
                )
                stored_ineq = repo.create_item(
                    KnowledgeCreateRequest(
                        title=f"Refuted Conjecture: {ineq_conj}",
                        domain="integers",
                        tier=KnowledgeTier.REJECTED_OR_INVALID_RESULTS,
                        verification_status=VerificationStatus.REFUTED,
                        statement_text=ineq_conj,
                        canonical_form=ineq_conj,
                        payload={
                            "minimal_counterexample": ineq_ce,
                            "suggested_restrictions": ineq_restrictions,
                        },
                        reproducibility=ineq_attack.reproducibility,
                    )
                )

                rejected_count = len(
                    repo.list_items(tier=KnowledgeTier.REJECTED_OR_INVALID_RESULTS)
                )
                verified_count = len(
                    repo.list_items(tier=KnowledgeTier.VERIFIED_KNOWLEDGE)
                )

                artifacts: list[dict[str, Any]] = [
                    {
                        "knowledge_item_id": stored_euler.id,
                        "tier": stored_euler.tier.value,
                        "conjecture": euler_conj,
                        "minimal_counterexample": euler_ce,
                    },
                    {
                        "knowledge_item_id": stored_ineq.id,
                        "tier": stored_ineq.tier.value,
                        "conjecture": ineq_conj,
                        "minimal_counterexample": ineq_ce,
                        "suggested_restrictions": ineq_restrictions,
                    },
                ]

                euler_witness = (euler_ce or {}).get("assignment", {})
                success = (
                    euler_attack.verification_status == VerificationStatus.REFUTED
                    and euler_witness.get("n") == 40
                    and ineq_attack.verification_status == VerificationStatus.REFUTED
                    and bool(ineq_restrictions)
                    and euler_original_preserved
                    and ineq_original_preserved
                    and rejected_count == 2
                    and verified_count == 0
                )

                duration_ms = round((time.perf_counter() - t0) * 1000.0, 2)
                first_sug = ineq_restrictions[0] if ineq_restrictions else {}
                summary = (
                    f"Refuted '{euler_conj}' with minimal counterexample {euler_witness} "
                    f"(40^2 + 40 + 41 = 1681 = 41^2); refuted '{ineq_conj}' with minimal witness "
                    f"{(ineq_ce or {}).get('assignment')} and suggested weakest restriction "
                    f"'{first_sug.get('condition')}' -> '{first_sug.get('restricted_conjecture')}' "
                    f"without mutating inputs; stored {rejected_count} record(s) in "
                    f"REJECTED_OR_INVALID_RESULTS."
                )

                return DemoRunResultDTO(
                    demo_id=DEMO_ID,
                    title=DEMO_DESCRIPTOR.title,
                    success=success,
                    summary=summary,
                    verification_status=VerificationStatus.REFUTED,
                    duration_ms=duration_ms,
                    outputs={
                        "euler_prime_conjecture": {
                            "original_conjecture": euler_conj,
                            "original_preserved": euler_original_preserved,
                            "verification_status": euler_attack.verification_status.value,
                            "minimal_counterexample": euler_ce,
                            "tested_instances": euler_attack.reproducibility.output.get(
                                "tested_instances"
                            ),
                            "suggested_restrictions": euler_restrictions,
                        },
                        "inequality_conjecture": {
                            "original_conjecture": ineq_conj,
                            "original_preserved": ineq_original_preserved,
                            "verification_status": ineq_attack.verification_status.value,
                            "minimal_counterexample": ineq_ce,
                            "suggested_restrictions": ineq_restrictions,
                        },
                        "bounded_experiment": {
                            "verification_status": exp_out.verification_status.value,
                            "summary": exp_out.reproducibility.output.get(
                                "experiment_summary", {}
                            ),
                        },
                        "knowledge_tiers": {
                            "REJECTED_OR_INVALID_RESULTS": rejected_count,
                            "VERIFIED_KNOWLEDGE": verified_count,
                        },
                    },
                    artifacts=artifacts,
                )
        finally:
            engine.dispose()


def main() -> int:
    result = run_demo()
    print(f"[{result.demo_id}] success={result.success} status={result.verification_status.value} ({result.duration_ms:.1f} ms)")
    print(f"Summary: {result.summary}")
    print(json.dumps(result.outputs, indent=2))
    return 0 if result.success else 1


if __name__ == "__main__":
    sys.exit(main())
