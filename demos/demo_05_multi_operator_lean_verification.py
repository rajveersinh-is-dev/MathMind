"""Demo 05: Multi-Operator Investigation with Formal Lean 4 Verification & Anti-Conflation."""

from __future__ import annotations

import json
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

from mathmind.core.enums import KnowledgeTier, VerificationStatus
from mathmind.core.errors import TierPromotionError
from mathmind.core.reproducibility import resolve_lean_executable
from mathmind.core.schemas import (
    DemoDescriptor,
    DemoRunResultDTO,
    DependencyEdgeInput,
    KnowledgeCreateRequest,
    LeanVerifyRequest,
    OrchestrateRequest,
)
from mathmind.knowledge.db import init_db
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.operators.registry import invoke_operator
from mathmind.orchestrator.engine import orchestrate_reasoning
from mathmind.verification.lean_backend import verify_lean_code

DEMO_ID = "demo_05_multi_operator_lean_verification"

DEMO_DESCRIPTOR = DemoDescriptor(
    demo_id=DEMO_ID,
    title="Demo 05: Multi-Operator Investigation & Formal Lean 4 Verification",
    description=(
        "Ranks reasoning paths, runs adaptive multi-step orchestration and intermediate "
        "lemma decomposition, proves a Nat algebra theorem via the 4-stage Lean 4.37.0 "
        "kernel verifier (rejecting sorry and enforcing TierPromotionError), and persists "
        "the verified theorem with dependency edges in VERIFIED_KNOWLEDGE."
    ),
    operators_used=[
        "rank_reasoning_paths",
        "orchestrate_reasoning",
        "generate_intermediate_lemmas",
        "verify_lean_code",
    ],
)


def run_demo(*, seed: int = 20261215) -> DemoRunResultDTO:
    """Execute Demo 05 end-to-end against an isolated temporary SQLite database."""
    t0 = time.perf_counter()

    with tempfile.TemporaryDirectory(prefix="mathmind_demo_05_") as tmp_dir:
        db_path = Path(tmp_dir) / "demo_05.sqlite3"
        engine, session_factory = init_db(db_path)
        try:
            with session_factory() as session:
                repo = KnowledgeRepository(session)

                target_stmt = "(a + b)^2 = a^2 + 2*a*b + b^2"
                problem = {
                    "title": "Binomial Square Expansion over Nat",
                    "target_statement": target_stmt,
                    "expression": "(a + b)^2 - (a^2 + 2*a*b + b^2)",
                    "conjecture": target_stmt,
                    "domain": "naturals",
                }

                # 1. Rank reasoning paths
                rank_out = invoke_operator(
                    "rank_reasoning_paths",
                    {
                        "problem": problem,
                        "objective": "verification_yield",
                        "max_paths": 3,
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 2. Adaptive orchestration across reasoning operators
                orch_resp = orchestrate_reasoning(
                    OrchestrateRequest(
                        problem=problem,
                        goal="Decompose and validate binomial square identity over Nat",
                        max_steps=3,
                        seed=seed,
                    ),
                    session=session,
                    repository=repo,
                )

                # 3. Generate topologically ordered intermediate lemmas
                lemmas_out = invoke_operator(
                    "generate_intermediate_lemmas",
                    {
                        "target_statement": target_stmt,
                        "domain": "naturals",
                        "max_lemmas": 5,
                    },
                    seed=seed,
                    session=session,
                    repository=repo,
                )

                # 4. Store foundational supporting lemma strictly as CANDIDATE_KNOWLEDGE
                supporting_lemma_expr = "(a + b) * (a + b) = a * (a + b) + b * (a + b)"
                cand_lemma = repo.create_item(
                    KnowledgeCreateRequest(
                        title="Distributivity Sub-Lemma for Binomial Square",
                        domain="naturals",
                        tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
                        verification_status=VerificationStatus.CANDIDATE,
                        statement_text=supporting_lemma_expr,
                        canonical_form=supporting_lemma_expr,
                        payload={
                            "generated_lemma_count": len(lemmas_out.candidates),
                            "orchestration_id": orch_resp.orchestration_id,
                        },
                        reproducibility=lemmas_out.reproducibility,
                    )
                )

                # 5. Demonstrate anti-conflation guard (TierPromotionError)
                anti_conflation_enforced = False
                try:
                    repo.create_item(
                        KnowledgeCreateRequest(
                            title="Unverified Binomial Theorem Promotion Attempt",
                            domain="naturals",
                            tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
                            verification_status=VerificationStatus.VERIFIED,
                            statement_text=target_stmt,
                            reproducibility=lemmas_out.reproducibility,
                            verification_artifact_id=None,
                        )
                    )
                except TierPromotionError:
                    anti_conflation_enforced = True

                # 6. Demonstrate Stage 1 rejection of `sorry` placeholder
                sorry_lean_src = (
                    "theorem nat_sq_expand_sorry (a b : Nat) : "
                    "(a + b) * (a + b) = a * a + 2 * a * b + b * b := by\n"
                    "  sorry\n"
                )
                sorry_artifact = verify_lean_code(
                    LeanVerifyRequest(
                        lean_source=sorry_lean_src,
                        theorem_name="nat_sq_expand_sorry",
                        expected_statement=(
                            "forall (a b : Nat), (a + b) * (a + b) = a * a + 2 * a * b + b * b"
                        ),
                    ),
                    session=session,
                )

                # 7. Real 4-stage Lean 4.37.0 kernel verification (core/Init only, zero Mathlib)
                valid_lean_src = (
                    "theorem nat_sq_expand (a b : Nat) : "
                    "(a + b) * (a + b) = a * a + 2 * a * b + b * b := by\n"
                    "  rw [Nat.add_mul, Nat.mul_add, Nat.mul_add, Nat.two_mul, Nat.add_mul]\n"
                    "  simp [Nat.mul_comm, Nat.add_assoc, Nat.add_left_comm, Nat.add_comm]\n"
                )
                expected_stmt = (
                    "forall (a b : Nat), (a + b) * (a + b) = a * a + 2 * a * b + b * b"
                )
                verified_artifact = verify_lean_code(
                    LeanVerifyRequest(
                        lean_source=valid_lean_src,
                        theorem_name="nat_sq_expand",
                        expected_statement=expected_stmt,
                    ),
                    session=session,
                )

                lean_present = resolve_lean_executable() is not None
                target_tier = (
                    KnowledgeTier.VERIFIED_KNOWLEDGE
                    if lean_present and verified_artifact.verified
                    else KnowledgeTier.CANDIDATE_KNOWLEDGE
                )
                target_status = (
                    VerificationStatus.VERIFIED
                    if lean_present and verified_artifact.verified
                    else VerificationStatus.CANDIDATE
                )

                # 8. Store kernel-checked theorem in VERIFIED_KNOWLEDGE (or CANDIDATE_KNOWLEDGE
                # if Lean is absent on the host) with dependency edge
                verified_item = repo.create_item(
                    KnowledgeCreateRequest(
                        title="Theorem: Binomial Square Expansion over Nat",
                        domain="naturals",
                        tier=target_tier,
                        verification_status=target_status,
                        statement_text=expected_stmt,
                        canonical_form="(a + b)*(a + b) = a*a + 2*a*b + b*b",
                        payload={
                            "lean_source": valid_lean_src,
                            "theorem_name": "nat_sq_expand",
                            "expected_statement": expected_stmt,
                            "axioms_used": verified_artifact.axioms_used,
                        },
                        reproducibility=orch_resp.reproducibility,
                        verification_artifact_id=(
                            verified_artifact.id
                            if target_tier == KnowledgeTier.VERIFIED_KNOWLEDGE
                            else None
                        ),
                        dependencies=[
                            DependencyEdgeInput(
                                target_id=cand_lemma.id,
                                relation_type="DEPENDS_ON",
                                metadata={"role": "intermediate_distributivity_lemma"},
                            )
                        ],
                    )
                )

                dep_graph = repo.get_dependency_graph(verified_item.id)
                verified_count = len(
                    repo.list_items(tier=KnowledgeTier.VERIFIED_KNOWLEDGE)
                )
                candidate_count = len(
                    repo.list_items(tier=KnowledgeTier.CANDIDATE_KNOWLEDGE)
                )

                artifacts: list[dict[str, Any]] = [
                    {
                        "kind": "candidate_lemma",
                        "knowledge_item_id": cand_lemma.id,
                        "tier": cand_lemma.tier.value,
                    },
                    {
                        "kind": "sorry_rejection",
                        "artifact_id": sorry_artifact.id,
                        "verified": sorry_artifact.verified,
                        "has_sorry": sorry_artifact.has_sorry,
                        "forbidden_constructs": sorry_artifact.forbidden_constructs,
                    },
                    {
                        "kind": "lean_verification",
                        "artifact_id": verified_artifact.id,
                        "knowledge_item_id": verified_item.id,
                        "tier": verified_item.tier.value,
                        "verified": verified_artifact.verified,
                        "statement_matched": verified_artifact.statement_matched,
                        "axioms_used": verified_artifact.axioms_used,
                        "dependency_edges": len(dep_graph.edges),
                    },
                ]

                lean_ok = (
                    (
                        verified_artifact.verified
                        and verified_artifact.statement_matched
                        and not verified_artifact.unintended_axioms
                        and verified_item.tier == KnowledgeTier.VERIFIED_KNOWLEDGE
                    )
                    if lean_present
                    else verified_item.tier == KnowledgeTier.CANDIDATE_KNOWLEDGE
                )
                success = (
                    len(rank_out.candidates) >= 1
                    and len(orch_resp.steps) >= 2
                    and len(lemmas_out.candidates) >= 2
                    and anti_conflation_enforced
                    and (not sorry_artifact.verified)
                    and sorry_artifact.has_sorry
                    and lean_ok
                    and len(dep_graph.edges) >= 1
                )

                duration_ms = round((time.perf_counter() - t0) * 1000.0, 2)
                lean_summary = (
                    f"Lean 4 kernel-verified `nat_sq_expand` (axioms={verified_artifact.axioms_used}) "
                    f"stored in VERIFIED_KNOWLEDGE"
                    if lean_present
                    else "Lean executable unavailable on host; stored `nat_sq_expand` honestly in CANDIDATE_KNOWLEDGE"
                )
                summary = (
                    f"Ranked {len(rank_out.candidates)} path(s), orchestrated "
                    f"{len(orch_resp.steps)} step(s) [{', '.join(s.operator_name for s in orch_resp.steps)}], "
                    f"decomposed {len(lemmas_out.candidates)} lemma(s), rejected `sorry` "
                    f"(has_sorry={sorry_artifact.has_sorry}), enforced TierPromotionError={anti_conflation_enforced}, "
                    f"and {lean_summary} with {len(dep_graph.edges)} dependency edge(s)."
                )

                return DemoRunResultDTO(
                    demo_id=DEMO_ID,
                    title=DEMO_DESCRIPTOR.title,
                    success=success,
                    summary=summary,
                    verification_status=VerificationStatus.VERIFIED
                    if verified_artifact.verified
                    else VerificationStatus.CANDIDATE,
                    duration_ms=duration_ms,
                    outputs={
                        "ranked_paths": [
                            {"title": c.title, "score": c.score}
                            for c in rank_out.candidates
                        ],
                        "orchestration": {
                            "orchestration_id": orch_resp.orchestration_id,
                            "problem_class": orch_resp.problem_class,
                            "steps": [
                                {
                                    "step_index": s.step_index,
                                    "operator_name": s.operator_name,
                                    "status": s.output.verification_status.value,
                                }
                                for s in orch_resp.steps
                            ],
                            "final_status": orch_resp.final_verification_status.value,
                        },
                        "intermediate_lemmas": [
                            {
                                "title": c.title,
                                "expression": c.expression,
                                "formalizable_lean": c.formalizable_lean,
                            }
                            for c in lemmas_out.candidates
                        ],
                        "anti_conflation_guard": {
                            "tier_promotion_error_raised": anti_conflation_enforced,
                        },
                        "lean_sorry_rejection": {
                            "verified": sorry_artifact.verified,
                            "has_sorry": sorry_artifact.has_sorry,
                            "forbidden_constructs": sorry_artifact.forbidden_constructs,
                            "stderr": sorry_artifact.stderr,
                        },
                        "lean_verified_theorem": {
                            "artifact_id": verified_artifact.id,
                            "theorem_name": verified_artifact.theorem_name,
                            "exit_code": verified_artifact.exit_code,
                            "verified": verified_artifact.verified,
                            "statement_matched": verified_artifact.statement_matched,
                            "axioms_used": verified_artifact.axioms_used,
                            "unintended_axioms": verified_artifact.unintended_axioms,
                        },
                        "knowledge_memory": {
                            "VERIFIED_KNOWLEDGE": verified_count,
                            "CANDIDATE_KNOWLEDGE": candidate_count,
                            "dependency_edges": [
                                {
                                    "source_id": e.source_id,
                                    "target_id": e.target_id,
                                    "relation_type": e.relation_type,
                                }
                                for e in dep_graph.edges
                            ],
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
