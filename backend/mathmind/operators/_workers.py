"""Top-level picklable worker functions for operators 1-9 (Modules A-H).

Every function here is module-level and takes/returns plain JSON-serializable dicts
so ``core.worker_runner.run_with_budget`` executes identically in ``subprocess``
(Win32 Job Object) and ``in_process`` modes.

Engine modules are imported lazily inside each worker: a worker process only pays
for the engine (and its heavy dependencies) of the operator it actually runs.
"""

from __future__ import annotations

import hashlib
import time
import uuid
from typing import Any

from mathmind.core.enums import VerificationStatus
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.schemas import (
    AbstractProblemInput,
    AnalyzeStructureInput,
    AttackConjectureInput,
    CandidateResult,
    ComputationalCost,
    DiscoverInvariantsInput,
    ExperimentInput,
    FindRecursiveStructureInput,
    OperatorOutput,
    RefineAbstractionInput,
    SearchRepresentationsInput,
    SuggestedOperation,
    TransferAnalogyInput,
)


def _with_seed(out: OperatorOutput, seed: int | None) -> OperatorOutput:
    if seed is not None and out.reproducibility.random_seed != seed:
        repro = out.reproducibility.model_copy(update={"random_seed": seed})
        return out.model_copy(update={"reproducibility": repro})
    return out


def run_analyze_structure_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    max_iterations: int = 5000,
    max_wall_time_s: float = 15.0,
) -> dict[str, Any]:
    from mathmind.engines.structure import run_structure_analysis

    parsed = AnalyzeStructureInput.model_validate(input_dict)
    res = run_structure_analysis(parsed)
    out = res.to_operator_output(operator_name="analyze_structure")
    # Attach structural AST/DAG summary into reproducibility.output for downstream consumers
    repro_out = dict(out.reproducibility.output)
    repro_out.update(
        {
            "domain": res.domain,
            "variables": res.variables,
            "operation_histogram": res.operation_histogram,
            "symmetry_group_generators": res.symmetry_group_generators,
            "dependency_dag": res.dependency_dag,
            "ast_tokens": res.ast_tokens,
        }
    )
    out = out.model_copy(
        update={"reproducibility": out.reproducibility.model_copy(update={"output": repro_out})}
    )
    return _with_seed(out, seed).model_dump(mode="json")


def run_search_representations_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    max_iterations: int = 5000,
    max_wall_time_s: float = 15.0,
) -> dict[str, Any]:
    from mathmind.engines.representation import run_representation_search

    parsed = SearchRepresentationsInput.model_validate(input_dict)
    res = run_representation_search(parsed)
    out = res.to_operator_output(operator_name="search_representations")
    repro_out = dict(out.reproducibility.output)
    repro_out["representation_graph"] = res.representation_graph.to_dict()
    out = out.model_copy(
        update={"reproducibility": out.reproducibility.model_copy(update={"output": repro_out})}
    )
    return _with_seed(out, seed).model_dump(mode="json")


def run_discover_invariants_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    max_iterations: int = 5000,
    max_wall_time_s: float = 15.0,
) -> dict[str, Any]:
    from mathmind.engines.invariant import discover_invariants as engine_discover_invariants

    parsed = DiscoverInvariantsInput.model_validate(input_dict)
    res = engine_discover_invariants(parsed)
    out = res.to_operator_output(operator_name="discover_invariants")
    return _with_seed(out, seed).model_dump(mode="json")


def run_transfer_analogy_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    max_iterations: int = 5000,
    max_wall_time_s: float = 15.0,
) -> dict[str, Any]:
    from mathmind.engines.analogy import transfer_analogy as engine_transfer_analogy

    parsed = TransferAnalogyInput.model_validate(input_dict)
    res = engine_transfer_analogy(parsed)
    out = res.to_operator_output(operator_name="transfer_analogy")
    repro_out = dict(out.reproducibility.output)
    repro_out.update(
        {
            "classification": res.classification,
            "similarity_score": res.similarity_score,
            "mapping": res.mapping,
        }
    )
    out = out.model_copy(
        update={"reproducibility": out.reproducibility.model_copy(update={"output": repro_out})}
    )
    return _with_seed(out, seed).model_dump(mode="json")


def run_find_recursive_structure_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    max_iterations: int = 5000,
    max_wall_time_s: float = 15.0,
) -> dict[str, Any]:
    from mathmind.engines.recursion import (
        find_recursive_structure as engine_find_recursive_structure,
    )

    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    parsed = FindRecursiveStructureInput.model_validate(input_dict)
    res = engine_find_recursive_structure(
        sequence=parsed.sequence,
        expression=parsed.expression,
        matrix=parsed.matrix,
        max_order=parsed.max_order,
    )

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0

    suggested: list[SuggestedOperation] = []
    if res.linear_recurrence is not None:
        suggested.append(
            SuggestedOperation(
                operator_name="search_representations",
                reason="Derive companion matrix and rational generating function representation",
                suggested_parameters={
                    "domain": "recurrence",
                    "payload": {
                        "coefficients": res.linear_recurrence.coefficients,
                    },
                },
            )
        )
        if res.linear_recurrence.closed_form:
            suggested.append(
                SuggestedOperation(
                    operator_name="experiment",
                    reason="Numerically cross-check closed form against extended sequence terms",
                    suggested_parameters={
                        "experiment_type": "symbolic_sweep",
                        "expression": res.linear_recurrence.closed_form,
                    },
                )
            )
    elif res.circular_detected:
        suggested.append(
            SuggestedOperation(
                operator_name="analyze_structure",
                reason="Inspect base cases and recursive structure for missing grounding",
                suggested_parameters={"expression": parsed.expression, "domain": "recurrence"},
            )
        )

    limitations = list(res.limitations)
    limitations.append(
        "Discovered recurrences and closed forms are CANDIDATE/REFUTED (never VERIFIED without Lean 4)."
    )

    output_summary: dict[str, Any] = {
        "circular_detected": res.circular_detected,
        "well_founded": res.well_founded,
        "base_cases_verified": res.base_cases_verified,
        "candidate_count": len(res.candidates),
    }
    if res.linear_recurrence is not None:
        output_summary["linear_recurrence"] = res.linear_recurrence.model_dump()
    if res.finite_differences is not None:
        output_summary["finite_differences"] = res.finite_differences.model_dump()

    repro = build_reproducibility_metadata(
        input_data=parsed.model_dump(),
        algorithm="module_e_recursive_structure",
        algorithm_version="1.0.0",
        parameters={"max_order": parsed.max_order},
        random_seed=seed,
        output_data=output_summary,
        verification_status=res.verification_status,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    summary_parts = []
    if parsed.sequence:
        summary_parts.append(f"sequence(len={len(parsed.sequence)})")
    if parsed.expression:
        summary_parts.append(f"expr={parsed.expression[:60]}")
    if parsed.matrix is not None:
        summary_parts.append(f"matrix({len(parsed.matrix)}x{len(parsed.matrix[0]) if parsed.matrix else 0})")

    out = OperatorOutput(
        operation_id=str(uuid.uuid4()),
        operator_name="find_recursive_structure",
        input_summary="recursion analysis: " + (", ".join(summary_parts) or "empty"),
        candidates=res.candidates,
        mathematical_explanations=res.explanations,
        verification_status=res.verification_status,
        evidence=res.evidence,
        computational_cost=ComputationalCost(
            wall_ms=round(wall_ms, 4),
            cpu_ms=round(cpu_ms, 4),
            iterations=res.iterations,
            memory_peak_mb=0.0,
        ),
        known_limitations=limitations,
        reproducibility=repro,
        suggested_next_operations=suggested,
    )
    return out.model_dump(mode="json")


def run_attack_conjecture_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    max_iterations: int = 5000,
    max_wall_time_s: float = 15.0,
) -> dict[str, Any]:
    from mathmind.engines.counterexample import (
        attack_conjecture as engine_attack_conjecture,
    )

    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    parsed = AttackConjectureInput.model_validate(input_dict)
    eff_trials = min(parsed.trials, max_iterations)
    res = engine_attack_conjecture(
        conjecture=parsed.conjecture,
        domain=parsed.domain,
        variables=parsed.variables,
        assumptions=parsed.assumptions,
        search_bound=parsed.search_bound,
        trials=eff_trials,
        seed=seed,
    )

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0

    suggested: list[SuggestedOperation] = []
    if res.refuted:
        if res.suggested_restrictions:
            sug = res.suggested_restrictions[0]
            suggested.append(
                SuggestedOperation(
                    operator_name="experiment",
                    reason=f"Probe restricted conjecture under weakest condition '{sug.condition}'",
                    suggested_parameters={
                        "experiment_type": "bounded_exhaustive",
                        "expression": parsed.conjecture,
                    },
                )
            )
        suggested.append(
            SuggestedOperation(
                operator_name="generate_intermediate_lemmas",
                reason="Inspect structural decomposition or refined lemma obligations",
                suggested_parameters={
                    "target_statement": (
                        res.suggested_restrictions[0].restricted_conjecture
                        if res.suggested_restrictions
                        else parsed.conjecture
                    ),
                    "domain": parsed.domain,
                },
            )
        )
    else:
        suggested.append(
            SuggestedOperation(
                operator_name="generate_intermediate_lemmas",
                reason="Decompose unrefuted conjecture into Lean-4-exportable proof obligations",
                suggested_parameters={
                    "target_statement": parsed.conjecture,
                    "domain": parsed.domain,
                    "assumptions": parsed.assumptions,
                },
            )
        )

    limitations = list(res.limitations)
    limitations.append(
        "Bounded search and symbolic simplification never emit VERIFIED; formal proof requires Lean 4."
    )

    output_summary: dict[str, Any] = {
        "refuted": res.refuted,
        "symbolic_identity": res.symbolic_identity,
        "exhaustive_checked": res.exhaustive_checked,
        "tested_instances": res.tested_instances,
        "counterexamples_found": res.counterexamples_found,
        "minimal_counterexample": (
            res.minimal_counterexample.model_dump() if res.minimal_counterexample else None
        ),
        "suggested_restrictions": [s.model_dump() for s in res.suggested_restrictions],
    }

    repro = build_reproducibility_metadata(
        input_data=parsed.model_dump(),
        algorithm="module_f_conjecture_attack",
        algorithm_version="1.0.0",
        parameters={"domain": parsed.domain, "search_bound": parsed.search_bound, "trials": eff_trials},
        random_seed=seed,
        output_data=output_summary,
        verification_status=res.verification_status,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    out = OperatorOutput(
        operation_id=str(uuid.uuid4()),
        operator_name="attack_conjecture",
        input_summary=f"conjecture attack ({parsed.domain}): {parsed.conjecture[:120]}",
        candidates=res.candidates,
        mathematical_explanations=res.explanations,
        verification_status=res.verification_status,
        evidence=res.evidence,
        computational_cost=ComputationalCost(
            wall_ms=round(wall_ms, 4),
            cpu_ms=round(cpu_ms, 4),
            iterations=res.tested_instances,
            memory_peak_mb=0.0,
        ),
        known_limitations=limitations,
        reproducibility=repro,
        suggested_next_operations=suggested,
    )
    return out.model_dump(mode="json")


def run_abstract_problem_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    max_iterations: int = 5000,
    max_wall_time_s: float = 15.0,
) -> dict[str, Any]:
    from mathmind.engines.abstraction import abstract_problem as engine_abstract_problem

    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    parsed = AbstractProblemInput.model_validate(input_dict)
    res = engine_abstract_problem(
        problem=parsed.problem,
        target_structures=parsed.target_structures,
    )

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0

    suggested = [
        SuggestedOperation(
            operator_name="refine_abstraction",
            reason=f"Tighten or repair abstraction '{res.chosen_abstraction}' if additional axioms are needed",
            suggested_parameters={
                "problem": parsed.problem,
                "current_abstraction": res.chosen_abstraction,
            },
        )
    ]
    limitations = list(res.limitations)
    limitations.append(
        "Finite axiom checking classifies concrete structures as CANDIDATE/REFUTED (not formal Lean VERIFIED)."
    )

    repro = build_reproducibility_metadata(
        input_data=parsed.model_dump(),
        algorithm="module_g_abstraction",
        algorithm_version="1.0.0",
        parameters={"target_structures": parsed.target_structures},
        random_seed=seed,
        output_data={
            "detected_kind": res.detected_kind,
            "chosen_abstraction": res.chosen_abstraction,
            "matching_structures": res.matching_structures,
            "preserved_properties": res.preserved_properties,
            "lost_properties": res.lost_properties,
        },
        verification_status=res.verification_status,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    out = OperatorOutput(
        operation_id=str(uuid.uuid4()),
        operator_name="abstract_problem",
        input_summary=f"abstraction ({res.detected_kind}) -> {res.chosen_abstraction}",
        candidates=res.candidates,
        mathematical_explanations=res.explanations,
        verification_status=res.verification_status,
        evidence=res.evidence,
        computational_cost=ComputationalCost(
            wall_ms=round(wall_ms, 4),
            cpu_ms=round(cpu_ms, 4),
            iterations=len(res.classifications),
            memory_peak_mb=0.0,
        ),
        known_limitations=limitations,
        reproducibility=repro,
        suggested_next_operations=suggested,
    )
    return out.model_dump(mode="json")


def run_refine_abstraction_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    max_iterations: int = 5000,
    max_wall_time_s: float = 15.0,
) -> dict[str, Any]:
    from mathmind.engines.abstraction import refine_abstraction as engine_refine_abstraction

    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    parsed = RefineAbstractionInput.model_validate(input_dict)
    res = engine_refine_abstraction(
        problem=parsed.problem,
        current_abstraction=parsed.current_abstraction,
        counterexample=parsed.counterexample,
        required_properties=parsed.required_properties,
    )

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0

    cid = hashlib.sha256(
        f"{res.previous_abstraction}->{res.refined_abstraction}".encode("utf-8")
    ).hexdigest()[:16]
    candidates = [
        CandidateResult(
            id=f"refined_{cid}",
            title=f"Refined Abstraction: {res.refined_abstraction}",
            domain="abstraction",
            expression=f"{res.previous_abstraction} -> {res.refined_abstraction}",
            canonical_form=res.refined_abstraction,
            score=0.95 if res.satisfied_in_concrete else 0.35,
            verification_status=res.verification_status,
            holding_conditions=res.added_axioms,
            metadata={
                "previous_abstraction": res.previous_abstraction,
                "refined_abstraction": res.refined_abstraction,
                "missing_axioms": res.missing_axioms,
                "added_axioms": res.added_axioms,
                "satisfied_in_concrete": res.satisfied_in_concrete,
                "counterexample_eliminated": res.counterexample_eliminated,
                "newly_preserved_properties": res.newly_preserved_properties,
            },
        )
    ]

    suggested = [
        SuggestedOperation(
            operator_name="abstract_problem",
            reason=f"Verify full axiom profile of refined target '{res.refined_abstraction}'",
            suggested_parameters={
                "problem": parsed.problem,
                "target_structures": [res.refined_abstraction],
            },
        )
    ]
    limitations = [
        "Refinement checks finite axiom hierarchy chains; infinite structures require symbolic or Lean 4 proofs."
    ]

    repro = build_reproducibility_metadata(
        input_data=parsed.model_dump(),
        algorithm="module_g_refine_abstraction",
        algorithm_version="1.0.0",
        parameters={"current_abstraction": parsed.current_abstraction},
        random_seed=seed,
        output_data={
            "previous_abstraction": res.previous_abstraction,
            "refined_abstraction": res.refined_abstraction,
            "added_axioms": res.added_axioms,
            "satisfied_in_concrete": res.satisfied_in_concrete,
            "counterexample_eliminated": res.counterexample_eliminated,
        },
        verification_status=res.verification_status,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    out = OperatorOutput(
        operation_id=str(uuid.uuid4()),
        operator_name="refine_abstraction",
        input_summary=f"refine {res.previous_abstraction} -> {res.refined_abstraction}",
        candidates=candidates,
        mathematical_explanations=res.explanations,
        verification_status=res.verification_status,
        evidence=res.evidence,
        computational_cost=ComputationalCost(
            wall_ms=round(wall_ms, 4),
            cpu_ms=round(cpu_ms, 4),
            iterations=max(1, len(res.added_axioms)),
            memory_peak_mb=0.0,
        ),
        known_limitations=limitations,
        reproducibility=repro,
        suggested_next_operations=suggested,
    )
    return out.model_dump(mode="json")


def run_experiment_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    max_iterations: int = 5000,
    max_wall_time_s: float = 15.0,
) -> dict[str, Any]:
    from mathmind.engines.experiment import run_experiment as engine_run_experiment

    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    parsed = ExperimentInput.model_validate(input_dict)
    res = engine_run_experiment(
        experiment_type=parsed.experiment_type,
        expression=parsed.expression,
        parameters=parsed.parameters,
        predicate=parsed.predicate,
        trials=parsed.trials,
        seed=seed,
        max_iterations=max_iterations,
        timeout_s=min(max_wall_time_s, 15.0),
    )

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0

    # Strictly enforce EXPERIMENTAL/CANDIDATE (never VERIFIED)
    status = (
        res.verification_status
        if res.verification_status != VerificationStatus.VERIFIED
        else VerificationStatus.CANDIDATE
    )

    suggested = [
        SuggestedOperation(
            operator_name="attack_conjecture",
            reason="Test empirical hypothesis against boundary and adversarial counterexamples",
            suggested_parameters={"conjecture": parsed.expression},
        )
    ]

    summary_dict = res.summary.model_dump(mode="json")
    repro = build_reproducibility_metadata(
        input_data=parsed.model_dump(),
        algorithm="module_h_experimentation",
        algorithm_version="1.0.0",
        parameters={"experiment_type": parsed.experiment_type, "trials": parsed.trials},
        random_seed=seed,
        output_data={"experiment_summary": summary_dict},
        verification_status=status,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    out = OperatorOutput(
        operation_id=str(uuid.uuid4()),
        operator_name="experiment",
        input_summary=f"experiment ({parsed.experiment_type}): {parsed.expression[:120]}",
        candidates=res.candidates,
        mathematical_explanations=res.explanations,
        verification_status=status,
        evidence=res.evidence,
        computational_cost=ComputationalCost(
            wall_ms=round(wall_ms, 4),
            cpu_ms=round(cpu_ms, 4),
            iterations=res.summary.total_evaluations,
            memory_peak_mb=0.0,
        ),
        known_limitations=res.limitations,
        reproducibility=repro,
        suggested_next_operations=suggested,
    )
    return out.model_dump(mode="json")
