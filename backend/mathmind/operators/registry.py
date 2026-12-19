"""Standardized registry and budgeted invocation dispatcher for all 11 MathMind operators."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Callable, Literal

from pydantic import BaseModel
from sqlalchemy.orm import Session

from mathmind.core.cancellation import CancellationToken
from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import CancelledError, KnowledgeNotFoundError, MathMindError
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.schemas import (
    OPERATOR_INPUT_SCHEMAS,
    OperatorOutput,
    ResourceBudget,
)
from mathmind.core.worker_runner import run_with_budget
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.operators._workers import (
    run_abstract_problem_worker,
    run_analyze_structure_worker,
    run_attack_conjecture_worker,
    run_discover_invariants_worker,
    run_experiment_worker,
    run_find_recursive_structure_worker,
    run_refine_abstraction_worker,
    run_search_representations_worker,
    run_transfer_analogy_worker,
)
from mathmind.operators.lemma_generator import (
    _run_generate_intermediate_lemmas_worker,
    fetch_knowledge_hits,
)
from mathmind.operators.path_ranker import _run_rank_reasoning_paths_worker
from mathmind.orchestrator.classifier import classify_problem
from mathmind.orchestrator.learning import LearningLayer


@dataclass(frozen=True)
class OperatorDescriptor:
    """Metadata and worker binding for a single standardized reasoning operator."""

    name: str
    description: str
    module_label: str
    input_schema: type[BaseModel]
    worker: Callable[..., dict[str, Any]]


OPERATOR_REGISTRY: dict[str, OperatorDescriptor] = {
    "analyze_structure": OperatorDescriptor(
        name="analyze_structure",
        description="Module A: Parse expressions, equations, sequences, recurrences, matrices, graphs, or relations into canonical AST/DAG, SHA-256 fingerprint, symmetries, and equivalence checks.",
        module_label="Module A",
        input_schema=OPERATOR_INPUT_SCHEMAS["analyze_structure"],
        worker=run_analyze_structure_worker,
    ),
    "search_representations": OperatorDescriptor(
        name="search_representations",
        description="Module B: Discover alternative algebraic, variable-change, optimization, recurrence, matrix, or graph representations with tractability scoring.",
        module_label="Module B",
        input_schema=OPERATOR_INPUT_SCHEMAS["search_representations"],
        worker=run_search_representations_worker,
    ),
    "discover_invariants": OperatorDescriptor(
        name="discover_invariants",
        description="Module C: Discover exact linear, polynomial (Vandermonde nullspace), modular, matrix, graph, or algebraic invariants.",
        module_label="Module C",
        input_schema=OPERATOR_INPUT_SCHEMAS["discover_invariants"],
        worker=run_discover_invariants_worker,
    ),
    "transfer_analogy": OperatorDescriptor(
        name="transfer_analogy",
        description="Module D: Extract structural signatures across domains, classify isomorphisms/homomorphisms/analogies, and test transferred claims in the target domain.",
        module_label="Module D",
        input_schema=OPERATOR_INPUT_SCHEMAS["transfer_analogy"],
        worker=run_transfer_analogy_worker,
    ),
    "find_recursive_structure": OperatorDescriptor(
        name="find_recursive_structure",
        description="Module E: Detect linear recurrences (Hankel RREF + Berlekamp-Massey), finite-difference polynomials, generating functions, fixed points, and matrix self-similarity.",
        module_label="Module E",
        input_schema=OPERATOR_INPUT_SCHEMAS["find_recursive_structure"],
        worker=run_find_recursive_structure_worker,
    ),
    "attack_conjecture": OperatorDescriptor(
        name="attack_conjecture",
        description="Module F: Attack conjectures via boundary cases, seeded random trials, bounded exhaustive search, and symbolic difference solving; minimize witnesses and suggest domain restrictions.",
        module_label="Module F",
        input_schema=OPERATOR_INPUT_SCHEMAS["attack_conjecture"],
        worker=run_attack_conjecture_worker,
    ),
    "abstract_problem": OperatorDescriptor(
        name="abstract_problem",
        description="Module G: Lift concrete mathematical objects into verified algebraic/relational structures and track preserved vs lost properties.",
        module_label="Module G",
        input_schema=OPERATOR_INPUT_SCHEMAS["abstract_problem"],
        worker=run_abstract_problem_worker,
    ),
    "refine_abstraction": OperatorDescriptor(
        name="refine_abstraction",
        description="Module G: Identify missing axioms from counterexamples or required properties and refine the abstract structure along axiom hierarchies.",
        module_label="Module G",
        input_schema=OPERATOR_INPUT_SCHEMAS["refine_abstraction"],
        worker=run_refine_abstraction_worker,
    ),
    "experiment": OperatorDescriptor(
        name="experiment",
        description="Module H: Execute seeded reproducible symbolic sweeps, numerical evaluations, Monte Carlo trials, bounded exhaustive searches, or asymptotic scaling fits.",
        module_label="Module H",
        input_schema=OPERATOR_INPUT_SCHEMAS["experiment"],
        worker=run_experiment_worker,
    ),
    "generate_intermediate_lemmas": OperatorDescriptor(
        name="generate_intermediate_lemmas",
        description="Deterministic structural goal decomposition producing topologically ordered sub-lemmas with Lean-4-exportable skeletons.",
        module_label="Operator 10",
        input_schema=OPERATOR_INPUT_SCHEMAS["generate_intermediate_lemmas"],
        worker=_run_generate_intermediate_lemmas_worker,
    ),
    "rank_reasoning_paths": OperatorDescriptor(
        name="rank_reasoning_paths",
        description="Deterministic 1-3 step reasoning path ranker combining Module A features, LearningLayer telemetry, synergy, and cost.",
        module_label="Operator 11",
        input_schema=OPERATOR_INPUT_SCHEMAS["rank_reasoning_paths"],
        worker=_run_rank_reasoning_paths_worker,
    ),
}


def get_operator_descriptor(operator_name: str) -> OperatorDescriptor:
    """Return descriptor for ``operator_name`` or raise ``KnowledgeNotFoundError``."""
    desc = OPERATOR_REGISTRY.get(operator_name)
    if desc is None:
        raise KnowledgeNotFoundError(
            f"Unknown reasoning operator {operator_name!r}; expected one of {sorted(OPERATOR_REGISTRY)}"
        )
    return desc


def list_operators() -> list[dict[str, Any]]:
    """Return REST/MCP-ready catalog of all 11 standardized operators."""
    return [
        {
            "name": desc.name,
            "description": desc.description,
            "module": desc.module_label,
            "input_schema": desc.input_schema.model_json_schema(),
        }
        for desc in OPERATOR_REGISTRY.values()
    ]


def _compute_cost_score(output: OperatorOutput) -> float:
    wall_term = min(1.0, output.computational_cost.wall_ms / 5000.0)
    iter_term = min(1.0, output.computational_cost.iterations / 10000.0)
    return round(0.7 * wall_term + 0.3 * iter_term, 6)


def _is_successful_outcome(output: OperatorOutput) -> bool:
    if output.verification_status in (
        VerificationStatus.VERIFIED,
        VerificationStatus.CANDIDATE,
        VerificationStatus.REFUTED,
    ):
        return True
    if output.verification_status == VerificationStatus.EXPERIMENTAL and len(output.candidates) > 0:
        return True
    return False


def invoke_operator(
    operator_name: str,
    input_data: dict[str, Any] | BaseModel,
    *,
    budget: ResourceBudget | None = None,
    cancellation_token: CancellationToken | None = None,
    execution_mode: Literal["subprocess", "in_process"] | None = None,
    seed: int | None = 20261215,
    session: Session | None = None,
    repository: KnowledgeRepository | None = None,
    problem_class: str | None = None,
) -> OperatorOutput:
    """Validate inputs, run operator inside budgeted worker, persist records & telemetry."""
    desc = get_operator_descriptor(operator_name)

    raw_dict = (
        input_data.model_dump()
        if isinstance(input_data, BaseModel)
        else dict(input_data)
    )
    validated = desc.input_schema.model_validate(raw_dict)
    validated_dict = validated.model_dump()

    eff_budget = budget or ResourceBudget()
    active_repo = repository or (KnowledgeRepository(session) if session is not None else None)
    active_session = session or (repository.session if repository is not None else None)

    if problem_class is not None:
        eff_problem_class = problem_class
    elif operator_name == "rank_reasoning_paths" and isinstance(validated_dict.get("problem"), dict):
        eff_problem_class = classify_problem(validated_dict["problem"]).problem_class
    elif operator_name in ("abstract_problem", "refine_abstraction") and isinstance(
        validated_dict.get("problem"), dict
    ):
        eff_problem_class = classify_problem(validated_dict["problem"]).problem_class
    else:
        eff_problem_class = classify_problem(validated_dict).problem_class

    if operator_name == "generate_intermediate_lemmas":
        hits = fetch_knowledge_hits(
            validated_dict["target_statement"],
            validated_dict.get("domain", "algebra"),
            active_repo,
        )
        worker_args: tuple[Any, ...] = (validated_dict, seed, hits)
    elif operator_name == "rank_reasoning_paths":
        p_cls = classify_problem(validated_dict["problem"]).problem_class
        stats_map = (
            LearningLayer(active_session).get_operator_stats_map(p_cls)
            if active_session is not None
            else {"problem_class": p_cls, "total_runs": 0, "by_operator": {}}
        )
        worker_args = (validated_dict, seed, stats_map)
    else:
        worker_args = (
            validated_dict,
            seed,
            eff_budget.max_iterations,
            eff_budget.max_wall_time_s,
        )

    try:
        worker_res = run_with_budget(
            desc.worker,
            args=worker_args,
            budget=eff_budget,
            cancellation_token=cancellation_token,
            execution_mode=execution_mode,
        )
    except CancelledError:
        raise
    except MathMindError as exc:
        if active_session is not None:
            try:
                err_repro = build_reproducibility_metadata(
                    input_data=validated_dict,
                    algorithm=f"operator_{operator_name}",
                    algorithm_version="1.0.0",
                    random_seed=seed,
                    output_data={"error": exc.message},
                    verification_status=VerificationStatus.ERROR,
                    duration_ms=0.0,
                    sandboxed=True,
                )
                LearningLayer(active_session).record_execution(
                    operator_name=operator_name,
                    problem_class=eff_problem_class,
                    verification_status=VerificationStatus.ERROR,
                    success=False,
                    verified_yield=False,
                    refuted=False,
                    duration_ms=0.0,
                    cost_score=0.0,
                    input_summary=f"{operator_name} error: {exc.message[:120]}",
                    reproducibility=err_repro,
                )
            except Exception:
                pass
        raise

    out = OperatorOutput.model_validate(worker_res.value)
    cost = out.computational_cost.model_copy(
        update={
            "wall_ms": round(max(out.computational_cost.wall_ms, worker_res.wall_ms), 4),
            "memory_peak_mb": worker_res.memory_peak_mb,
        }
    )
    out = out.model_copy(update={"computational_cost": cost})

    # Persist ExperimentRecord when `experiment` runs with an attached DB/repository
    if operator_name == "experiment" and active_repo is not None:
        exp_summary = dict(out.reproducibility.output.get("experiment_summary", {}))
        exp_record = active_repo.save_experiment(
            experiment_type=str(validated_dict.get("experiment_type", "symbolic_sweep")),
            expression=str(validated_dict.get("expression", "")),
            parameters=dict(validated_dict.get("parameters", {})),
            predicate=validated_dict.get("predicate"),
            seed=seed,
            verification_status=out.verification_status,
            summary=exp_summary,
            reproducibility=out.reproducibility,
        )
        repro_out = dict(out.reproducibility.output)
        repro_out["experiment_record_id"] = exp_record.id
        out = out.model_copy(
            update={"reproducibility": out.reproducibility.model_copy(update={"output": repro_out})}
        )

    # Record telemetry in operator_executions (LearningLayer). A telemetry
    # failure must never turn a successful operator run into an error: the
    # same defensive handler is used on the error path above.
    if active_session is not None:
        try:
            LearningLayer(active_session).record_execution(
                operator_name=operator_name,
                problem_class=eff_problem_class,
                verification_status=out.verification_status,
                success=_is_successful_outcome(out),
                verified_yield=(out.verification_status == VerificationStatus.VERIFIED),
                refuted=(out.verification_status == VerificationStatus.REFUTED),
                duration_ms=out.computational_cost.wall_ms,
                cost_score=_compute_cost_score(out),
                input_summary=out.input_summary,
                reproducibility=out.reproducibility,
            )
        except Exception:  # noqa: BLE001 - telemetry must never fail the run
            pass

    return out
