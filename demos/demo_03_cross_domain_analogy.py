"""Demo 03: Cross-Domain Analogy Alignment & Abstraction Refinement."""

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

DEMO_ID = "demo_03_cross_domain_analogy"

DEMO_DESCRIPTOR = DemoDescriptor(
    demo_id=DEMO_ID,
    title="Demo 03: Cross-Domain Analogy & Abstraction Transfer",
    description=(
        "Aligns structures across finite groups, permutation matrices, and graphs/posets; "
        "distinguishes EXACT_ISOMORPHISM, HOMOMORPHISM, and PARTIAL_CORRESPONDENCE; "
        "transfers and tests claims in the target domain; and refines algebraic abstractions."
    ),
    operators_used=["transfer_analogy", "abstract_problem", "refine_abstraction"],
)


def run_demo(*, seed: int = 20261215) -> DemoRunResultDTO:
    """Execute Demo 03 end-to-end against an isolated temporary SQLite database."""
    t0 = time.perf_counter()

    with tempfile.TemporaryDirectory(prefix="mathmind_demo_03_") as tmp_dir:
        db_path = Path(tmp_dir) / "demo_03.sqlite3"
        engine, session_factory = init_db(db_path)
        try:
            with session_factory() as session:
                repo = KnowledgeRepository(session)

                # 1. Exact isomorphism: Cyclic group Z_4 <-> 4x4 cyclic permutation matrix
                perm_4 = [
                    [0, 0, 0, 1],
                    [1, 0, 0, 0],
                    [0, 1, 0, 0],
                    [0, 0, 1, 0],
                ]
                iso_out = invoke_operator(
                    "transfer_analogy",
                    {
                        "source": {"group_name": "Z_4"},
                        "target": {"matrix": perm_4},
                        "source_claim": "abelian",
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 2. Homomorphism: Z_4 -> Z_2
                hom_out = invoke_operator(
                    "transfer_analogy",
                    {
                        "source": {"group_name": "Z_4"},
                        "target": {"group_name": "Z_2"},
                        "source_claim": "abelian",
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 3. Non-isomorphic structural comparison: Z_4 vs Klein 4-group V_4 or C_4 vs star S_3
                # C_4 (4-cycle) vs star graph with 4 vertices (both size 4, non-isomorphic)
                partial_out = invoke_operator(
                    "transfer_analogy",
                    {
                        "source": {"edges": [[0, 1], [1, 2], [2, 3], [3, 0]]},
                        "target": {"edges": [[0, 1], [0, 2], [0, 3]]},
                        "source_claim": "bipartite",
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 4. Abstraction & Refinement on (Z/4Z, +) and (Z/4Z, *)
                z4_mul_table = [[(i * j) % 4 for j in range(4)] for i in range(4)]
                z4_add_table = [[(i + j) % 4 for j in range(4)] for i in range(4)]

                abs_mul_out = invoke_operator(
                    "abstract_problem",
                    {"problem": {"elements": [0, 1, 2, 3], "table": z4_mul_table}},
                    seed=seed,
                    session=session,
                    repository=repo,
                )
                abs_add_out = invoke_operator(
                    "abstract_problem",
                    {"problem": {"elements": [0, 1, 2, 3], "table": z4_add_table}},
                    seed=seed,
                    session=session,
                    repository=repo,
                )
                refine_out = invoke_operator(
                    "refine_abstraction",
                    {
                        "problem": {"elements": [0, 1, 2, 3], "table": z4_add_table},
                        "current_abstraction": "Monoid",
                        "required_properties": ["invertibility", "commutativity"],
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                iso_class = iso_out.reproducibility.output.get("classification")
                hom_class = hom_out.reproducibility.output.get("classification")
                partial_class = partial_out.reproducibility.output.get("classification")
                refined_abs = refine_out.reproducibility.output.get("refined_abstraction")

                stored = repo.create_item(
                    KnowledgeCreateRequest(
                        title=f"Cross-Domain Alignment: Z_4 <-> Cyclic Permutation Matrix ({iso_class})",
                        domain="analogy",
                        tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
                        verification_status=VerificationStatus.CANDIDATE,
                        statement_text=f"Z_4 <-> P_4 classified as {iso_class}; claim 'abelian' validated in target",
                        canonical_form=f"{iso_class}(Z_4, P_4)",
                        payload={
                            "mapping": iso_out.reproducibility.output.get("mapping", {}),
                            "similarity_score": iso_out.reproducibility.output.get(
                                "similarity_score"
                            ),
                        },
                        reproducibility=iso_out.reproducibility,
                    )
                )

                artifacts: list[dict[str, Any]] = [
                    {
                        "knowledge_item_id": stored.id,
                        "tier": stored.tier.value,
                        "classification": iso_class,
                        "mapping": iso_out.reproducibility.output.get("mapping", {}),
                    }
                ]

                success = (
                    iso_class == "EXACT_ISOMORPHISM"
                    and hom_class == "HOMOMORPHISM"
                    and partial_class != "EXACT_ISOMORPHISM"
                    and iso_out.verification_status == VerificationStatus.CANDIDATE
                    and refined_abs == "AbelianGroup"
                )

                duration_ms = round((time.perf_counter() - t0) * 1000.0, 2)
                summary = (
                    f"Aligned Z_4 <-> P_4 as {iso_class} (sim={iso_out.reproducibility.output.get('similarity_score')}), "
                    f"Z_4 -> Z_2 as {hom_class} (sim={hom_out.reproducibility.output.get('similarity_score')}), "
                    f"and C_4 vs S_3 as {partial_class}; transferred claim 'abelian' validated in target; "
                    f"abstracted (Z/4Z,*) -> {abs_mul_out.reproducibility.output.get('chosen_abstraction')} "
                    f"and refined (Z/4Z,+) Monoid -> {refined_abs}."
                )

                return DemoRunResultDTO(
                    demo_id=DEMO_ID,
                    title=DEMO_DESCRIPTOR.title,
                    success=success,
                    summary=summary,
                    verification_status=VerificationStatus.CANDIDATE,
                    duration_ms=duration_ms,
                    outputs={
                        "isomorphism_transfer": {
                            "classification": iso_class,
                            "similarity_score": iso_out.reproducibility.output.get(
                                "similarity_score"
                            ),
                            "mapping": iso_out.reproducibility.output.get("mapping"),
                            "verification_status": iso_out.verification_status.value,
                            "explanations": iso_out.mathematical_explanations,
                        },
                        "homomorphism_comparison": {
                            "classification": hom_class,
                            "similarity_score": hom_out.reproducibility.output.get(
                                "similarity_score"
                            ),
                            "mapping": hom_out.reproducibility.output.get("mapping"),
                        },
                        "non_isomorphic_comparison": {
                            "classification": partial_class,
                            "similarity_score": partial_out.reproducibility.output.get(
                                "similarity_score"
                            ),
                            "claim_status": partial_out.verification_status.value,
                        },
                        "abstraction_multiplicative_z4": {
                            "chosen_abstraction": abs_mul_out.reproducibility.output.get(
                                "chosen_abstraction"
                            ),
                            "matching_structures": abs_mul_out.reproducibility.output.get(
                                "matching_structures"
                            ),
                        },
                        "abstraction_additive_z4": {
                            "chosen_abstraction": abs_add_out.reproducibility.output.get(
                                "chosen_abstraction"
                            ),
                            "preserved_properties": abs_add_out.reproducibility.output.get(
                                "preserved_properties"
                            ),
                        },
                        "abstraction_refinement": {
                            "previous": refine_out.reproducibility.output.get(
                                "previous_abstraction"
                            ),
                            "refined": refined_abs,
                            "added_axioms": refine_out.reproducibility.output.get(
                                "added_axioms"
                            ),
                            "satisfied_in_concrete": refine_out.reproducibility.output.get(
                                "satisfied_in_concrete"
                            ),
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
