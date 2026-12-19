"""Operator 10: Deterministic non-LLM Intermediate Lemma Generator."""

from __future__ import annotations

import hashlib
import re
import time
import uuid
from typing import Any

import sympy as sp

from mathmind.core.cancellation import CancellationToken
from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import MathMindError, UnsupportedNotationError
from mathmind.core.reproducibility import build_reproducibility_metadata
from mathmind.core.sandbox import parse_safe_equation
from mathmind.core.schemas import (
    CandidateResult,
    ComputationalCost,
    EvidenceItem,
    GenerateIntermediateLemmasInput,
    KnowledgeSearchRequest,
    OperatorOutput,
    ResourceBudget,
    SuggestedOperation,
)
from mathmind.core.worker_runner import run_with_budget
from mathmind.knowledge.repository import KnowledgeRepository

_REC_HINT_RE = re.compile(r"\b[A-Za-z][A-Za-z0-9_]*\s*\(\s*[A-Za-z]\w*\s*(?:[+-]\s*\d+)?\s*\)")
_IMP_HINT_RE = re.compile(r"(=>|->|\bif\b.+\bthen\b)", re.IGNORECASE)


def _to_lean_ident(raw: str) -> str:
    cleaned = re.sub(r"[^A-Za-z0-9_]", "_", raw.strip())
    if not cleaned or cleaned[0].isdigit():
        cleaned = f"l_{cleaned}"
    return cleaned[:48]


def _expr_to_lean(expr_str: str) -> str:
    return (
        expr_str.replace("**", "^")
        .replace("==", "=")
        .replace("!=", "≠")
    )


def _lean_skeleton(
    lemma_name: str,
    variables: list[str],
    statement: str,
    domain: str,
    assumptions: list[str] | None = None,
) -> str:
    lean_type = "Nat" if domain in ("naturals", "combinatorics", "sequence", "recurrence") else "Int"
    vars_clean = [v for v in variables if v.isidentifier()][:6]
    binders = " ".join(f"({v} : {lean_type})" for v in vars_clean)
    asm_binders = ""
    if assumptions:
        valid_asms = [a.strip() for a in assumptions if a.strip()][:3]
        if valid_asms:
            asm_binders = " " + " ".join(
                f"(h_{idx + 1} : {_expr_to_lean(a)})" for idx, a in enumerate(valid_asms)
            )
    body = _expr_to_lean(statement)
    prefix = f"theorem {_to_lean_ident(lemma_name)}"
    if binders or asm_binders:
        return f"{prefix} {binders}{asm_binders} : {body}".replace("  ", " ").strip()
    return f"{prefix} : {body}"


def _make_lemma_id(title: str, expr: str, idx: int) -> str:
    digest = hashlib.sha256(f"{idx}::{title}::{expr}".encode("utf-8")).hexdigest()[:10]
    return f"lemma_{idx + 1}_{digest}"


def _topological_sort_lemmas(items: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Topologically order sub-lemma dicts by their ``depends_on`` IDs."""
    by_id = {item["id"]: item for item in items}
    visited: set[str] = set()
    ordered: list[dict[str, Any]] = []

    def _visit(lid: str, stack: set[str]) -> None:
        if lid in visited or lid in stack:
            return
        stack.add(lid)
        node = by_id[lid]
        valid_deps: list[str] = []
        for dep_id in node.get("depends_on", []):
            if dep_id in by_id and dep_id != lid:
                _visit(dep_id, stack)
                valid_deps.append(dep_id)
        node["depends_on"] = valid_deps
        stack.remove(lid)
        visited.add(lid)
        ordered.append(node)

    for item in items:
        _visit(item["id"], set())

    for order_idx, item in enumerate(ordered):
        item["topo_order"] = order_idx
    return ordered


def _run_generate_intermediate_lemmas_worker(
    input_dict: dict[str, Any],
    seed: int | None = 20261215,
    knowledge_hits: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """Top-level picklable worker executing deterministic structural lemma decomposition."""
    # Lazy engine imports: importing the engines at module load would be paid by
    # every worker subprocess even for operators that never use them (ARCH-03).
    from mathmind.engines.counterexample import attack_conjecture
    from mathmind.engines.invariant import discover_invariants
    from mathmind.engines.recursion import find_recursive_structure
    from mathmind.engines.representation import discover_representations
    from mathmind.engines.structure import parse_and_analyze, rewrite_combinatorics_notation

    t_wall0 = time.perf_counter()
    t_cpu0 = time.process_time()

    parsed = GenerateIntermediateLemmasInput.model_validate(input_dict)
    target = parsed.target_statement.strip()
    if not target:
        raise UnsupportedNotationError("target_statement cannot be empty")

    domain = parsed.domain.strip().lower() or "algebra"
    assumptions = [a.strip() for a in parsed.assumptions if a and a.strip()]
    max_lemmas = parsed.max_lemmas
    hits = list(knowledge_hits or [])

    raw_lemmas: list[dict[str, Any]] = []
    evidence: list[EvidenceItem] = []
    explanations: list[str] = []
    limitations: list[str] = [
        "Generated sub-lemmas are structural decompositions tagged CANDIDATE until formally proven in Lean 4."
    ]
    overall_status = VerificationStatus.CANDIDATE

    # 1. Knowledge Memory matches as foundational supporting lemmas (topologically first)
    prior_ids: list[str] = []
    for hit in hits[:2]:
        stmt_text = str(hit.get("statement_text") or hit.get("canonical_form") or "")
        if not stmt_text:
            continue
        lid = _make_lemma_id(f"prior_{hit.get('title', 'knowledge')}", stmt_text, len(raw_lemmas))
        prior_ids.append(lid)
        raw_lemmas.append(
            {
                "id": lid,
                "title": f"Prior Knowledge Lemma: {hit.get('title', 'Matched Item')}",
                "domain": str(hit.get("domain", domain)),
                "expression": stmt_text,
                "canonical_form": str(hit.get("canonical_form") or stmt_text),
                "score": round(min(0.99, 0.75 + 0.2 * float(hit.get("score", 0.5))), 4),
                "status": VerificationStatus.CANDIDATE,
                "holding_conditions": [f"tier={hit.get('tier', 'CANDIDATE_KNOWLEDGE')}"],
                "formalizable_lean": _lean_skeleton(
                    f"prior_lemma_{len(raw_lemmas) + 1}",
                    [],
                    stmt_text,
                    domain,
                ),
                "depends_on": [],
                "role": "knowledge_memory_premise",
                "metadata": {
                    "knowledge_item_id": hit.get("id"),
                    "similarity_score": hit.get("score"),
                },
            }
        )
    if prior_ids:
        evidence.append(
            EvidenceItem(
                kind="knowledge_memory_match",
                description=f"Retrieved {len(prior_ids)} related item(s) from Knowledge Memory as prerequisite lemmas.",
                symbolic_check=None,
                data={"matched_ids": [h.get("id") for h in hits[: len(prior_ids)]]},
            )
        )

    is_recurrence = bool(_REC_HINT_RE.search(target)) or domain in ("recurrence", "sequence")
    is_invariant_goal = domain in ("invariant", "transition", "dynamical") or "invariant" in target.lower()
    has_implication = bool(_IMP_HINT_RE.search(target)) or any(
        op in target for op in ("<=", ">=", "<", ">", "!=")
    )

    # 2. Recurrence decomposition (Modules A, B, E)
    if is_recurrence:
        try:
            struct_res = parse_and_analyze(expression=target, domain="auto")
            vars_list = struct_res.variables or ["n"]
            explanations.append(
                f"Module A parsed recurrence statement '{struct_res.canonical_form}'."
            )
        except Exception:
            vars_list = ["n"]

        base_id = _make_lemma_id("recurrence_base_case", target, len(raw_lemmas))
        raw_lemmas.append(
            {
                "id": base_id,
                "title": "Recurrence Base-Case Grounding",
                "domain": "recurrence",
                "expression": f"Base cases of '{target}' satisfy well-founded initialization",
                "canonical_form": "base_cases_grounded",
                "score": 0.88,
                "status": VerificationStatus.CANDIDATE,
                "holding_conditions": assumptions or ["n >= 0"],
                "formalizable_lean": _lean_skeleton(
                    "recurrence_base_case", vars_list, target, "recurrence", assumptions
                ),
                "depends_on": list(prior_ids),
                "role": "base_case",
                "metadata": {},
            }
        )

        # Module B companion / generating function
        try:
            rep_res = discover_representations(expression=target, domain="recurrence", max_depth=2)
            for cand in rep_res.candidates:
                fname = cand.metadata.get("form_name", "")
                if fname in ("recurrence_companion_matrix", "generating_function_rational"):
                    rep_id = _make_lemma_id(fname, cand.expression, len(raw_lemmas))
                    raw_lemmas.append(
                        {
                            "id": rep_id,
                            "title": f"Structural Reformulation ({fname})",
                            "domain": cand.domain,
                            "expression": cand.expression,
                            "canonical_form": cand.canonical_form,
                            "score": cand.score,
                            "status": VerificationStatus.CANDIDATE,
                            "holding_conditions": cand.holding_conditions or assumptions,
                            "formalizable_lean": _lean_skeleton(
                                fname, vars_list, cand.expression, "recurrence"
                            ),
                            "depends_on": [base_id],
                            "role": "representation_bridge",
                            "metadata": {"form_name": fname},
                        }
                    )
        except Exception:
            pass

        # Module E well-foundedness / closed-form step
        try:
            rec_res = find_recursive_structure(expression=target)
            if rec_res.circular_detected:
                overall_status = VerificationStatus.REFUTED
                limitations.append("Module E detected circular or ungrounded recurrence.")
            for cand in rec_res.candidates[:2]:
                rec_id = _make_lemma_id(cand.title, cand.expression, len(raw_lemmas))
                raw_lemmas.append(
                    {
                        "id": rec_id,
                        "title": cand.title,
                        "domain": "recurrence",
                        "expression": cand.expression,
                        "canonical_form": cand.canonical_form,
                        "score": cand.score,
                        "status": cand.verification_status,
                        "holding_conditions": cand.holding_conditions,
                        "formalizable_lean": _lean_skeleton(
                            "recurrence_inductive_step", vars_list, cand.expression, "recurrence"
                        ),
                        "depends_on": [raw_lemmas[-1]["id"]],
                        "role": "inductive_step",
                        "metadata": cand.metadata,
                    }
                )
        except Exception:
            pass

    # 3. Invariant decomposition (Module C)
    elif is_invariant_goal and "=" in target:
        try:
            inv_res = discover_invariants({"system_type": "algebraic", "expression": target})
            vars_list = inv_res.metadata.get("variables", ["x", "y"])
        except Exception:
            vars_list = ["x", "y"]
            inv_res = None

        base_id = _make_lemma_id("invariant_base", target, len(raw_lemmas))
        raw_lemmas.append(
            {
                "id": base_id,
                "title": "Invariant Base-State Verification",
                "domain": domain,
                "expression": f"Initial state satisfies: {target}",
                "canonical_form": target,
                "score": 0.88,
                "status": VerificationStatus.CANDIDATE,
                "holding_conditions": assumptions or ["step = 0"],
                "formalizable_lean": _lean_skeleton("inv_base", vars_list, target, domain, assumptions),
                "depends_on": list(prior_ids),
                "role": "base_case",
                "metadata": {},
            }
        )
        pres_id = _make_lemma_id("invariant_preservation", target, len(raw_lemmas))
        raw_lemmas.append(
            {
                "id": pres_id,
                "title": "Single-Step Preservation Lemma I(next) - I(curr) = 0",
                "domain": domain,
                "expression": f"Step preservation of ({target})",
                "canonical_form": f"delta({target}) = 0",
                "score": 0.91,
                "status": VerificationStatus.CANDIDATE,
                "holding_conditions": assumptions or ["step >= 0"],
                "formalizable_lean": _lean_skeleton("inv_step", vars_list, target, domain, assumptions),
                "depends_on": [base_id],
                "role": "preservation_step",
                "metadata": {},
            }
        )
        if inv_res is not None:
            for cand in inv_res.candidates[:2]:
                cid = _make_lemma_id(cand.title, cand.expression, len(raw_lemmas))
                raw_lemmas.append(
                    {
                        "id": cid,
                        "title": cand.title,
                        "domain": domain,
                        "expression": cand.expression,
                        "canonical_form": cand.canonical_form,
                        "score": cand.score,
                        "status": cand.verification_status,
                        "holding_conditions": cand.holding_conditions,
                        "formalizable_lean": cand.formalizable_lean
                        or _lean_skeleton("inv_prop", vars_list, cand.expression, domain),
                        "depends_on": [pres_id],
                        "role": "auxiliary_symmetry",
                        "metadata": cand.metadata,
                    }
                )

    # 4. Algebraic / Equation / Implication decomposition (Modules A, B, F)
    else:
        # Check boundary cases and validity via Module F first
        attack_domain = (
            domain
            if domain in ("integers", "naturals", "reals", "algebra", "graph", "matrix")
            else "integers"
        )
        ce_res = None
        try:
            ce_res = attack_conjecture(
                conjecture=target,
                domain=attack_domain,  # type: ignore[arg-type]
                assumptions=assumptions,
                search_bound=8,
                trials=60,
                seed=seed,
            )
            evidence.extend(ce_res.evidence[:2])
            if ce_res.refuted:
                overall_status = VerificationStatus.REFUTED
                explanations.append(
                    f"Boundary/counterexample check (Module F) REFUTED '{target}' at {ce_res.minimal_counterexample.assignment if ce_res.minimal_counterexample else 'witness'}."
                )
        except Exception as exc:
            limitations.append(f"Module F boundary check skipped: {exc}")

        if not has_implication:
            # Parse equation or expression via Module A
            prepared = rewrite_combinatorics_notation(target)
            lhs_expr, rhs_expr = parse_safe_equation(prepared)
            diff_expr = (lhs_expr - rhs_expr) if rhs_expr is not None else lhs_expr
            vars_syms = sorted(
                (s for s in diff_expr.free_symbols if isinstance(s, sp.Symbol)),
                key=lambda s: s.name,
            )
            vars_list = [s.name for s in vars_syms]

            struct_res = parse_and_analyze(expression=target, domain="auto")
            dag_nodes = struct_res.dependency_dag.get("nodes", [])
            explanations.append(
                f"Module A extracted {len(dag_nodes)} subexpression DAG node(s) across {len(vars_list)} variable(s)."
            )

            # Sub-lemma 1: Boundary evaluation (0, 1) via Module F / substitution
            b_status = (
                VerificationStatus.REFUTED
                if (ce_res is not None and ce_res.refuted)
                else VerificationStatus.CANDIDATE
            )
            b_expr = (
                f"Boundary specialization ({', '.join(f'{v} in {{0, 1}}' for v in vars_list[:3])}) of {target}"
                if vars_list
                else f"Ground evaluation of {target}"
            )
            boundary_id = _make_lemma_id("boundary_cases", b_expr, len(raw_lemmas))
            raw_lemmas.append(
                {
                    "id": boundary_id,
                    "title": "Boundary Case Specialization (0, 1)",
                    "domain": domain,
                    "expression": b_expr,
                    "canonical_form": str(diff_expr.subs({s: 0 for s in vars_syms}) == 0)
                    if vars_syms
                    else target,
                    "score": 0.9 if b_status == VerificationStatus.CANDIDATE else 0.1,
                    "status": b_status,
                    "holding_conditions": assumptions or ["Boundary values 0, 1"],
                    "formalizable_lean": _lean_skeleton(
                        "boundary_check", vars_list, target, domain, assumptions
                    ),
                    "depends_on": list(prior_ids),
                    "role": "boundary_case",
                    "metadata": {
                        "counterexample": (
                            ce_res.minimal_counterexample.assignment
                            if (ce_res and ce_res.minimal_counterexample)
                            else None
                        )
                    },
                }
            )

            # Sub-lemma 2..k: Module B representations (expanded, factored, symmetry, variable changes)
            prev_dep = boundary_id
            if rhs_expr is not None:
                lhs_rep = discover_representations(expression=str(lhs_expr), domain="expression", max_depth=2)
                for cand in lhs_rep.candidates:
                    fname = cand.metadata.get("form_name", "")
                    if fname in ("expanded", "factored", "symmetric_elementary_basis", "variable_change_sum_product"):
                        step_stmt = f"{lhs_expr} = {cand.expression}"
                        lid = _make_lemma_id(f"lhs_{fname}", step_stmt, len(raw_lemmas))
                        raw_lemmas.append(
                            {
                                "id": lid,
                                "title": f"LHS Reformulation ({fname})",
                                "domain": domain,
                                "expression": step_stmt,
                                "canonical_form": cand.canonical_form,
                                "score": cand.score,
                                "status": VerificationStatus.CANDIDATE,
                                "holding_conditions": cand.holding_conditions or assumptions,
                                "formalizable_lean": _lean_skeleton(
                                    f"lhs_{fname}", vars_list, step_stmt, domain, assumptions
                                ),
                                "depends_on": [prev_dep],
                                "role": "algebraic_rewrite",
                                "metadata": {"form_name": fname, "side": "lhs"},
                            }
                        )
                        prev_dep = lid
                        if len(raw_lemmas) >= max_lemmas - 1:
                            break

            # Residual difference lemma: lhs - rhs = 0
            if rhs_expr is not None and len(raw_lemmas) < max_lemmas:
                simplified_diff = sp.simplify(diff_expr)
                diff_stmt = f"({lhs_expr}) - ({rhs_expr}) = {simplified_diff}"
                diff_status = (
                    VerificationStatus.CANDIDATE
                    if simplified_diff == 0
                    else VerificationStatus.REFUTED
                )
                if diff_status == VerificationStatus.REFUTED:
                    overall_status = VerificationStatus.REFUTED
                diff_id = _make_lemma_id("residual_difference", diff_stmt, len(raw_lemmas))
                raw_lemmas.append(
                    {
                        "id": diff_id,
                        "title": "Residual Difference Reduction (LHS - RHS)",
                        "domain": domain,
                        "expression": diff_stmt,
                        "canonical_form": str(simplified_diff),
                        "score": 0.96 if simplified_diff == 0 else 0.15,
                        "status": diff_status,
                        "holding_conditions": assumptions,
                        "formalizable_lean": _lean_skeleton(
                            "residual_zero", vars_list, diff_stmt, domain, assumptions
                        ),
                        "depends_on": [prev_dep],
                        "role": "residual_reduction",
                        "metadata": {"simplified_difference": str(simplified_diff)},
                    }
                )
                prev_dep = diff_id

            # Final assembly lemma
            if len(raw_lemmas) < max_lemmas:
                goal_id = _make_lemma_id("target_assembly", target, len(raw_lemmas))
                raw_lemmas.append(
                    {
                        "id": goal_id,
                        "title": "Target Goal Assembly",
                        "domain": domain,
                        "expression": target,
                        "canonical_form": str(sp.expand(diff_expr)),
                        "score": 0.95 if overall_status == VerificationStatus.CANDIDATE else 0.1,
                        "status": overall_status,
                        "holding_conditions": assumptions,
                        "formalizable_lean": _lean_skeleton(
                            "target_theorem", vars_list, target, domain, assumptions
                        ),
                        "depends_on": [prev_dep],
                        "role": "target_conclusion",
                        "metadata": {},
                    }
                )
        else:
            # Implication / inequality decomposition
            vars_list = sorted(
                {tok for tok in re.findall(r"\b[a-zA-Z]\w*\b", target) if tok not in ("if", "then", "and", "or", "prime", "even", "odd")}
            )[:6]
            prem_id = _make_lemma_id("premise_normalization", target, len(raw_lemmas))
            raw_lemmas.append(
                {
                    "id": prem_id,
                    "title": "Premise & Hypothesis Normalization",
                    "domain": domain,
                    "expression": " and ".join(assumptions) if assumptions else f"Hypotheses of ({target})",
                    "canonical_form": "normalized_premises",
                    "score": 0.85,
                    "status": VerificationStatus.CANDIDATE,
                    "holding_conditions": assumptions,
                    "formalizable_lean": _lean_skeleton(
                        "premise_norm", vars_list, target, domain, assumptions
                    ),
                    "depends_on": list(prior_ids),
                    "role": "premise_setup",
                    "metadata": {},
                }
            )
            bound_id = _make_lemma_id("boundary_probe", target, len(raw_lemmas))
            raw_lemmas.append(
                {
                    "id": bound_id,
                    "title": "Boundary & Critical-Point Lemma",
                    "domain": domain,
                    "expression": f"Boundary verification of '{target}'",
                    "canonical_form": target,
                    "score": 0.86 if overall_status != VerificationStatus.REFUTED else 0.1,
                    "status": VerificationStatus.REFUTED if overall_status == VerificationStatus.REFUTED else VerificationStatus.CANDIDATE,
                    "holding_conditions": assumptions,
                    "formalizable_lean": _lean_skeleton(
                        "boundary_probe", vars_list, target, domain, assumptions
                    ),
                    "depends_on": [prem_id],
                    "role": "boundary_case",
                    "metadata": {
                        "refuted": bool(ce_res and ce_res.refuted),
                        "counterexample": (
                            ce_res.minimal_counterexample.assignment
                            if (ce_res and ce_res.minimal_counterexample)
                            else None
                        ),
                    },
                }
            )
            if ce_res and ce_res.suggested_restrictions and len(raw_lemmas) < max_lemmas:
                sug = ce_res.suggested_restrictions[0]
                sug_id = _make_lemma_id("suggested_restriction", sug.restricted_conjecture, len(raw_lemmas))
                raw_lemmas.append(
                    {
                        "id": sug_id,
                        "title": f"Restricted Domain Lemma ({sug.condition})",
                        "domain": domain,
                        "expression": sug.restricted_conjecture,
                        "canonical_form": sug.restricted_conjecture,
                        "score": 0.82,
                        "status": VerificationStatus.CANDIDATE,
                        "holding_conditions": [sug.condition],
                        "formalizable_lean": _lean_skeleton(
                            "restricted_goal", vars_list, sug.restricted_conjecture, domain, [sug.condition]
                        ),
                        "depends_on": [bound_id],
                        "role": "domain_refinement",
                        "metadata": sug.model_dump(),
                    }
                )

    # Trim to max_lemmas preserving topological prefix
    ordered = _topological_sort_lemmas(raw_lemmas)[:max_lemmas]
    kept_ids = {item["id"] for item in ordered}

    candidates: list[CandidateResult] = []
    for idx, item in enumerate(ordered):
        deps = [d for d in item.get("depends_on", []) if d in kept_ids]
        candidates.append(
            CandidateResult(
                id=item["id"],
                title=item["title"],
                domain=item["domain"],
                expression=item["expression"],
                canonical_form=item["canonical_form"],
                score=float(item["score"]),
                verification_status=item["status"],
                holding_conditions=item["holding_conditions"],
                formalizable_lean=item["formalizable_lean"],
                metadata={
                    "topo_order": idx,
                    "depends_on": deps,
                    "role": item["role"],
                    **item.get("metadata", {}),
                },
            )
        )

    evidence.append(
        EvidenceItem(
            kind="structural_lemma_decomposition",
            description=f"Decomposed target statement into {len(candidates)} topologically ordered sub-lemma(s).",
            symbolic_check=(overall_status == VerificationStatus.CANDIDATE),
            data={
                "lemma_count": len(candidates),
                "topological_ids": [c.id for c in candidates],
            },
        )
    )
    explanations.append(
        f"Produced {len(candidates)} topologically ordered sub-lemmas for '{target[:80]}'."
    )

    suggested: list[SuggestedOperation] = []
    if overall_status == VerificationStatus.REFUTED:
        suggested.append(
            SuggestedOperation(
                operator_name="experiment",
                reason="Explore counterexample structure and empirical holding domain",
                suggested_parameters={"expression": target, "experiment_type": "symbolic_sweep"},
            )
        )
    else:
        suggested.append(
            SuggestedOperation(
                operator_name="attack_conjecture",
                reason="Stress-test generated sub-lemmas against boundary and randomized counterexamples",
                suggested_parameters={"conjecture": target},
            )
        )

    wall_ms = (time.perf_counter() - t_wall0) * 1000.0
    cpu_ms = (time.process_time() - t_cpu0) * 1000.0
    repro = build_reproducibility_metadata(
        input_data=parsed.model_dump(),
        algorithm="operator_generate_intermediate_lemmas",
        algorithm_version="1.0.0",
        parameters={"domain": domain, "max_lemmas": max_lemmas},
        random_seed=seed,
        output_data={
            "lemma_count": len(candidates),
            "topological_ids": [c.id for c in candidates],
        },
        verification_status=overall_status,
        duration_ms=wall_ms,
        sandboxed=True,
    )

    output = OperatorOutput(
        operation_id=str(uuid.uuid4()),
        operator_name="generate_intermediate_lemmas",
        input_summary=f"lemma decomposition ({domain}): {target[:120]}",
        candidates=candidates,
        mathematical_explanations=explanations,
        verification_status=overall_status,
        evidence=evidence,
        computational_cost=ComputationalCost(
            wall_ms=round(wall_ms, 4),
            cpu_ms=round(cpu_ms, 4),
            iterations=len(candidates),
            memory_peak_mb=0.0,
        ),
        known_limitations=limitations,
        reproducibility=repro,
        suggested_next_operations=suggested,
    )
    return output.model_dump(mode="json")


def fetch_knowledge_hits(
    target_statement: str,
    domain: str,
    repository: KnowledgeRepository | None,
) -> list[dict[str, Any]]:
    """Query Knowledge Memory for relevant prerequisite lemmas."""
    if repository is None:
        return []
    try:
        resp = repository.search_knowledge(
            KnowledgeSearchRequest(query=target_statement, limit=3)
        )
        hits: list[dict[str, Any]] = []
        for m in resp.results:
            if m.score >= 0.15:
                hits.append(
                    {
                        "id": m.item.id,
                        "title": m.item.title,
                        "domain": m.item.domain,
                        "tier": m.item.tier.value,
                        "statement_text": m.item.statement_text,
                        "canonical_form": m.item.canonical_form,
                        "score": m.score,
                    }
                )
        return hits
    except Exception:
        return []


def generate_intermediate_lemmas(
    inp: GenerateIntermediateLemmasInput | dict[str, Any],
    *,
    budget: ResourceBudget | None = None,
    cancellation_token: CancellationToken | None = None,
    execution_mode: str | None = None,
    seed: int | None = 20261215,
    repository: KnowledgeRepository | None = None,
) -> OperatorOutput:
    """Invoke ``generate_intermediate_lemmas`` safely inside budgeted worker execution."""
    try:
        parsed = (
            inp
            if isinstance(inp, GenerateIntermediateLemmasInput)
            else GenerateIntermediateLemmasInput.model_validate(inp)
        )
    except MathMindError:
        raise

    hits = fetch_knowledge_hits(parsed.target_statement, parsed.domain, repository)
    mode = execution_mode if execution_mode in ("subprocess", "in_process") else None
    worker_res = run_with_budget(
        _run_generate_intermediate_lemmas_worker,
        args=(parsed.model_dump(), seed, hits),
        budget=budget,
        cancellation_token=cancellation_token,
        execution_mode=mode,  # type: ignore[arg-type]
    )
    out = OperatorOutput.model_validate(worker_res.value)
    cost = out.computational_cost.model_copy(
        update={
            "wall_ms": round(max(out.computational_cost.wall_ms, worker_res.wall_ms), 4),
            "memory_peak_mb": worker_res.memory_peak_mb,
        }
    )
    return out.model_copy(update={"computational_cost": cost})
