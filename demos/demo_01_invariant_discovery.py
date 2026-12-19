"""Demo 01: Live Invariant Discovery on Discrete Conservation & Matrix/Graph Systems."""

from __future__ import annotations

import json
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

from mathmind.core.enums import KnowledgeTier, VerificationStatus
from mathmind.core.errors import TierPromotionError
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.schemas import (
    DemoDescriptor,
    DemoRunResultDTO,
    KnowledgeCreateRequest,
    LeanVerifyRequest,
)
from mathmind.knowledge.db import init_db
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.operators.registry import invoke_operator
from mathmind.verification.lean_backend import verify_lean_code

DEMO_ID = "demo_01_invariant_discovery"

DEMO_DESCRIPTOR = DemoDescriptor(
    demo_id=DEMO_ID,
    title="Demo 01: Invariant Discovery",
    description=(
        "Discovers linear and quadratic conservation invariants on discrete transition "
        "and matrix/graph systems, checks holding conditions and Lean 4 exportability, "
        "and stores candidates strictly in CANDIDATE_KNOWLEDGE without auto-promotion."
    ),
    operators_used=["analyze_structure", "discover_invariants"],
)


def run_demo(*, seed: int = 20261215) -> DemoRunResultDTO:
    """Execute Demo 01 end-to-end against an isolated temporary SQLite database."""
    t0 = time.perf_counter()

    with tempfile.TemporaryDirectory(prefix="mathmind_demo_01_") as tmp_dir:
        db_path = Path(tmp_dir) / "demo_01.sqlite3"
        engine, session_factory = init_db(db_path)
        try:
            with session_factory() as session:
                repo = KnowledgeRepository(session)

                # 1. Analyze linear conservation transition system
                linear_transitions = {"x": "x - z", "y": "y + z", "z": "z"}
                linear_init = {"x": 5, "y": 2, "z": 1}

                struct_out = invoke_operator(
                    "analyze_structure",
                    {
                        "expression": "x + y",
                        "domain": "expression",
                        "compare_with": "(x - z) + (y + z)",
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                linear_inv_out = invoke_operator(
                    "discover_invariants",
                    {
                        "system_type": "transition",
                        "transitions": linear_transitions,
                        "initial_state": linear_init,
                        "max_degree": 2,
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 2. Quadratic invariant on discrete oscillator x_{t+1} = x + y, y_{t+1} = -x
                quad_transitions = {"x": "x + y", "y": "-x"}
                quad_init = {"x": 1, "y": 0}
                quad_inv_out = invoke_operator(
                    "discover_invariants",
                    {
                        "system_type": "transition",
                        "transitions": quad_transitions,
                        "initial_state": quad_init,
                        "max_degree": 2,
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 3. Graph & matrix structural invariant check (4-cycle)
                graph_inv_out = invoke_operator(
                    "discover_invariants",
                    {
                        "system_type": "graph",
                        "edges": [(0, 1), (1, 2), (2, 3), (3, 0)],
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 4. Store discovered invariants strictly as CANDIDATE_KNOWLEDGE
                stored_items: list[dict[str, Any]] = []
                anti_conflation_blocked = False
                for label, inv_out in (
                    ("Linear Conservation Invariant", linear_inv_out),
                    ("Quadratic Oscillator Invariant", quad_inv_out),
                ):
                    if not inv_out.candidates:
                        continue
                    top = inv_out.candidates[0]

                    # Verify anti-conflation: cannot store CANDIDATE in VERIFIED_KNOWLEDGE
                    if not anti_conflation_blocked:
                        try:
                            repo.create_item(
                                KnowledgeCreateRequest(
                                    title=f"Forbidden auto-promotion check: {label}",
                                    domain=top.domain,
                                    tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
                                    verification_status=VerificationStatus.CANDIDATE,
                                    statement_text=top.expression,
                                    canonical_form=top.canonical_form,
                                    reproducibility=inv_out.reproducibility,
                                )
                            )
                        except TierPromotionError:
                            anti_conflation_blocked = True

                    item = repo.create_item(
                        KnowledgeCreateRequest(
                            title=f"{label}: {top.expression}",
                            domain=top.domain,
                            tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
                            verification_status=VerificationStatus.CANDIDATE,
                            statement_text=top.expression,
                            canonical_form=top.canonical_form,
                            payload={
                                "holding_conditions": top.holding_conditions,
                                "formalizable_lean": top.formalizable_lean,
                                "source_operator": "discover_invariants",
                            },
                            reproducibility=inv_out.reproducibility,
                        )
                    )
                    stored_items.append(
                        {
                            "id": item.id,
                            "title": item.title,
                            "tier": item.tier.value,
                            "verification_status": item.verification_status.value,
                            "holding_conditions": top.holding_conditions,
                            "formalizable_lean": top.formalizable_lean,
                        }
                    )

                # 5. Optional Lean 4 compile-check on an exported linear conservation theorem
                # (kept distinct from candidate storage so invariants never auto-promote)
                lean_check_info: dict[str, Any] = {"attempted": False}
                lean_src = (
                    "theorem linear_conservation_step (x y z : Int) : "
                    "x - z + (y + z) = x + y := by\n"
                    "  omega\n"
                )
                lean_artifact = verify_lean_code(
                    LeanVerifyRequest(
                        lean_source=lean_src,
                        theorem_name="linear_conservation_step",
                        expected_statement="forall (x y z : Int), x - z + (y + z) = x + y",
                    ),
                    session=session,
                )
                lean_check_info = {
                    "attempted": True,
                    "artifact_id": lean_artifact.id,
                    "theorem_name": lean_artifact.theorem_name,
                    "verified": lean_artifact.verified,
                    "statement_matched": lean_artifact.statement_matched,
                    "axioms_used": lean_artifact.axioms_used,
                }

                # Confirm candidate items remained strictly CANDIDATE_KNOWLEDGE
                candidate_count = len(
                    repo.list_items(tier=KnowledgeTier.CANDIDATE_KNOWLEDGE)
                )
                verified_count = len(
                    repo.list_items(tier=KnowledgeTier.VERIFIED_KNOWLEDGE)
                )
                repro = build_reproducibility_metadata(
                    input_data={
                        "linear_transitions": linear_transitions,
                        "quadratic_transitions": quad_transitions,
                    },
                    algorithm="demo_01_invariant_discovery",
                    algorithm_version="1.0.0",
                    random_seed=seed,
                    output_data={
                        "candidate_count": candidate_count,
                        "verified_count": verified_count,
                        "anti_conflation_blocked": anti_conflation_blocked,
                    },
                    verification_status=VerificationStatus.CANDIDATE,
                    duration_ms=(time.perf_counter() - t0) * 1000.0,
                )

                success = (
                    bool(linear_inv_out.candidates)
                    and bool(quad_inv_out.candidates)
                    and bool(graph_inv_out.candidates)
                    and linear_inv_out.verification_status == VerificationStatus.CANDIDATE
                    and quad_inv_out.verification_status == VerificationStatus.CANDIDATE
                    and anti_conflation_blocked
                    and candidate_count >= 2
                    and verified_count == 0
                )

                duration_ms = round((time.perf_counter() - t0) * 1000.0, 2)
                summary = (
                    f"Discovered {len(linear_inv_out.candidates)} linear invariant(s), "
                    f"{len(quad_inv_out.candidates)} quadratic invariant(s), and "
                    f"{len(graph_inv_out.candidates)} graph invariant(s); stored {candidate_count} "
                    f"record(s) in CANDIDATE_KNOWLEDGE (VERIFIED_KNOWLEDGE={verified_count}, "
                    f"anti_conflation_enforced={anti_conflation_blocked}, "
                    f"lean_export_verified={lean_check_info.get('verified')})."
                )

                return DemoRunResultDTO(
                    demo_id=DEMO_ID,
                    title=DEMO_DESCRIPTOR.title,
                    success=success,
                    summary=summary,
                    verification_status=VerificationStatus.CANDIDATE,
                    duration_ms=duration_ms,
                    outputs={
                        "structure_equivalence_check": {
                            "status": struct_out.verification_status.value,
                            "explanations": struct_out.mathematical_explanations,
                        },
                        "linear_system_invariants": [
                            {
                                "title": c.title,
                                "expression": c.expression,
                                "holding_conditions": c.holding_conditions,
                                "formalizable_lean": c.formalizable_lean,
                                "status": c.verification_status.value,
                            }
                            for c in linear_inv_out.candidates
                        ],
                        "quadratic_system_invariants": [
                            {
                                "title": c.title,
                                "expression": c.expression,
                                "holding_conditions": c.holding_conditions,
                                "formalizable_lean": c.formalizable_lean,
                                "status": c.verification_status.value,
                            }
                            for c in quad_inv_out.candidates
                        ],
                        "graph_invariants": [
                            {
                                "title": c.title,
                                "expression": c.expression,
                                "status": c.verification_status.value,
                            }
                            for c in graph_inv_out.candidates
                        ],
                        "knowledge_tiers": {
                            "CANDIDATE_KNOWLEDGE": candidate_count,
                            "VERIFIED_KNOWLEDGE": verified_count,
                            "anti_conflation_enforced": anti_conflation_blocked,
                        },
                        "lean_export_check": lean_check_info,
                    },
                    artifacts=stored_items
                    + [
                        {
                            "kind": "reproducibility",
                            "algorithm": repro.algorithm,
                            "timestamp": repro.timestamp,
                        }
                    ],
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
