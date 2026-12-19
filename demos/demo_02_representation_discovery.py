"""Demo 02: Alternative Representation Discovery & Recurrence Reformulation."""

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

DEMO_ID = "demo_02_representation_discovery"

DEMO_DESCRIPTOR = DemoDescriptor(
    demo_id=DEMO_ID,
    title="Demo 02: Alternative Representation Discovery",
    description=(
        "Transforms polynomial, symmetric, and recurrence problems into alternative "
        "formulations (factored, Horner, elementary symmetric basis, companion matrix, "
        "generating function) and compares tractability scores and representation graph edges."
    ),
    operators_used=[
        "analyze_structure",
        "search_representations",
        "find_recursive_structure",
    ],
)


def run_demo(*, seed: int = 20261215) -> DemoRunResultDTO:
    """Execute Demo 02 end-to-end against an isolated temporary SQLite database."""
    t0 = time.perf_counter()

    with tempfile.TemporaryDirectory(prefix="mathmind_demo_02_") as tmp_dir:
        db_path = Path(tmp_dir) / "demo_02.sqlite3"
        engine, session_factory = init_db(db_path)
        try:
            with session_factory() as session:
                repo = KnowledgeRepository(session)

                # 1. Analyze & reformulate a binomial cube polynomial
                poly_expr = "x^3 + 3*x^2 + 3*x + 1"
                poly_struct = invoke_operator(
                    "analyze_structure",
                    {"expression": poly_expr, "domain": "expression"},
                    seed=seed,
                    session=session,
                    repository=repo,
                )
                poly_reps = invoke_operator(
                    "search_representations",
                    {"expression": poly_expr, "domain": "expression", "max_depth": 2},
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 2. Symmetric polynomial -> elementary symmetric basis & sum-product change
                sym_expr = "x^3 + y^3"
                sym_reps = invoke_operator(
                    "search_representations",
                    {"expression": sym_expr, "domain": "expression", "max_depth": 2},
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 3. Sequence -> linear recurrence -> companion matrix & rational generating function
                fib_seq = [0, 1, 1, 2, 3, 5, 8, 13, 21]
                rec_out = invoke_operator(
                    "find_recursive_structure",
                    {"sequence": fib_seq, "max_order": 4},
                    seed=seed,
                    session=session,
                    repository=repo,
                )
                lin_rec = rec_out.reproducibility.output.get("linear_recurrence") or {}
                coeffs = lin_rec.get("coefficients", ["1", "1"])

                rec_reps = invoke_operator(
                    "search_representations",
                    {
                        "domain": "recurrence",
                        "payload": {"coefficients": coeffs, "initial_conditions": [0, 1]},
                        "max_depth": 2,
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                poly_graph = poly_reps.reproducibility.output.get("representation_graph", {})
                sym_graph = sym_reps.reproducibility.output.get("representation_graph", {})
                rec_graph = rec_reps.reproducibility.output.get("representation_graph", {})

                poly_edges = poly_graph.get("edges", [])
                sym_edges = sym_graph.get("edges", [])
                rec_edges = rec_graph.get("edges", [])

                edge_relations = sorted(
                    {
                        str(e.get("relation", "EQUIVALENT"))
                        for e in (poly_edges + sym_edges + rec_edges)
                    }
                )

                # Store best tractable reformulation in CANDIDATE_KNOWLEDGE
                artifacts: list[dict[str, Any]] = []
                if poly_reps.candidates:
                    best_poly = max(poly_reps.candidates, key=lambda c: c.score)
                    stored_poly = repo.create_item(
                        KnowledgeCreateRequest(
                            title=f"Tractable Reformulation: {best_poly.title}",
                            domain="algebra",
                            tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
                            verification_status=VerificationStatus.CANDIDATE,
                            statement_text=f"{poly_expr} -> {best_poly.expression}",
                            canonical_form=best_poly.canonical_form,
                            payload={
                                "tractability_score": best_poly.score,
                                "graph_edges": len(poly_edges),
                            },
                            reproducibility=poly_reps.reproducibility,
                        )
                    )
                    artifacts.append(
                        {
                            "knowledge_item_id": stored_poly.id,
                            "tier": stored_poly.tier.value,
                            "expression": best_poly.expression,
                            "score": best_poly.score,
                        }
                    )

                success = (
                    len(poly_reps.candidates) >= 3
                    and len(sym_reps.candidates) >= 2
                    and bool(lin_rec)
                    and len(rec_reps.candidates) >= 2
                    and (len(poly_edges) + len(sym_edges) + len(rec_edges)) > 0
                )

                duration_ms = round((time.perf_counter() - t0) * 1000.0, 2)
                summary = (
                    f"Generated {len(poly_reps.candidates)} polynomial representations, "
                    f"{len(sym_reps.candidates)} symmetric-basis representations, and "
                    f"{len(rec_reps.candidates)} recurrence representations "
                    f"(order={lin_rec.get('order')}, closed_form={lin_rec.get('closed_form')}); "
                    f"representation graphs contain {len(poly_edges) + len(sym_edges) + len(rec_edges)} "
                    f"typed edge(s) with relations {edge_relations}."
                )

                return DemoRunResultDTO(
                    demo_id=DEMO_ID,
                    title=DEMO_DESCRIPTOR.title,
                    success=success,
                    summary=summary,
                    verification_status=VerificationStatus.CANDIDATE,
                    duration_ms=duration_ms,
                    outputs={
                        "polynomial_structure": {
                            "expression": poly_expr,
                            "domain": poly_struct.reproducibility.output.get("domain"),
                            "symmetries": poly_struct.reproducibility.output.get(
                                "symmetry_group_generators", []
                            ),
                        },
                        "polynomial_representations": [
                            {
                                "title": c.title,
                                "expression": c.expression,
                                "tractability_score": c.score,
                            }
                            for c in sorted(poly_reps.candidates, key=lambda x: -x.score)
                        ],
                        "symmetric_representations": [
                            {
                                "title": c.title,
                                "expression": c.expression,
                                "tractability_score": c.score,
                            }
                            for c in sorted(sym_reps.candidates, key=lambda x: -x.score)
                        ],
                        "recurrence_discovery": lin_rec,
                        "recurrence_representations": [
                            {
                                "title": c.title,
                                "expression": c.expression,
                                "tractability_score": c.score,
                            }
                            for c in sorted(rec_reps.candidates, key=lambda x: -x.score)
                        ],
                        "representation_graph_summary": {
                            "polynomial_nodes": len(poly_graph.get("nodes", [])),
                            "polynomial_edges": len(poly_edges),
                            "symmetric_nodes": len(sym_graph.get("nodes", [])),
                            "symmetric_edges": len(sym_edges),
                            "recurrence_nodes": len(rec_graph.get("nodes", [])),
                            "recurrence_edges": len(rec_edges),
                            "edge_relations": edge_relations,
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
