"""Reproducible scientific benchmark runner and BenchmarkServiceProtocol implementation."""

from __future__ import annotations

import argparse
import json
import os
import tempfile
import uuid
from collections import defaultdict
from pathlib import Path
from typing import Any

from sqlalchemy import text

from benchmarks.agents import (
    ABLATION_SPECS,
    AgentTaskOutcome,
    create_non_leaking_knowledge_db,
    run_baseline_agent,
    run_mathmind_agent,
    run_retrieval_agent,
)
from benchmarks.datasets import (
    DATASET_IDS,
    DATASET_METADATA,
    load_dataset,
    verify_zero_fingerprint_overlap,
)
from mathmind.core.registries import BenchmarkServiceProtocol, ServiceRegistry
from mathmind.core.reproducibility import build_execution_environment, utc_now_iso
from mathmind.core.schemas import (
    BenchmarkDatasetSummary,
    BenchmarkReportDTO,
    BenchmarkRunRequest,
)

RESULTS_DIR = Path(__file__).resolve().parent / "results"

_FAILURE_DESCRIPTIONS: dict[str, str] = {
    "missed_counterexample_or_refutation": (
        "Agent failed to discover a counterexample or structural obstruction on a false conjecture / non-field."
    ),
    "unverified_formal_claim": (
        "Agent did not obtain a 4-stage Lean 4 kernel VerificationArtifact (anti-conflation prevented promotion)."
    ),
    "missing_recurrence_solver": (
        "Agent lacked exact Hankel / Berlekamp-Massey / finite-difference solver for sequence tasks."
    ),
    "missing_invariant_discovery": (
        "Agent lacked linear/Vandermonde/matrix/graph invariant discovery."
    ),
    "unsupported_cross_domain_analogy": (
        "Agent lacked cross-domain isomorphism and property-transfer verification."
    ),
    "unsupported_abstraction_engine": (
        "Agent lacked algebraic axiom classification and abstraction refinement."
    ),
    "missing_symbolic_representation": (
        "Agent lacked symbolic representation graph discovery (Module B)."
    ),
    "incomplete_structural_output": (
        "Agent returned candidate status without expected structural characterization."
    ),
    "execution_error": "Runtime exception or budget exhaustion during evaluation.",
}


def _compute_metrics(outcomes: list[AgentTaskOutcome]) -> dict[str, Any]:
    total = len(outcomes)
    if total == 0:
        return {
            "accuracy": 0.0,
            "verified_rate": 0.0,
            "refutation_accuracy": 0.0,
            "false_promotion_rate": 0.0,
            "avg_duration_ms": 0.0,
            "total_tasks": 0,
            "solved_count": 0,
            "verified_count": 0,
        }

    solved_count = sum(1 for o in outcomes if o.solved)
    verified_count = sum(1 for o in outcomes if o.lean_verified)
    false_promo_count = sum(1 for o in outcomes if o.false_promotion)
    refutable = [o for o in outcomes if o.expected_status == "REFUTED"]
    refuted_correct = sum(1 for o in refutable if o.solved)
    avg_ms = sum(o.duration_ms for o in outcomes) / total

    return {
        "accuracy": round(solved_count / total, 4),
        "verified_rate": round(verified_count / total, 4),
        "refutation_accuracy": round(refuted_correct / len(refutable), 4) if refutable else 0.0,
        "false_promotion_rate": round(false_promo_count / total, 4),
        "avg_duration_ms": round(avg_ms, 3),
        "total_tasks": total,
        "solved_count": solved_count,
        "verified_count": verified_count,
    }


def _build_failure_analysis(
    outcomes_by_config: dict[str, list[AgentTaskOutcome]],
) -> list[dict[str, Any]]:
    """Aggregate real observed failures across evaluated configurations."""
    grouped: dict[tuple[str, str], list[str]] = defaultdict(list)
    for cfg_id, items in outcomes_by_config.items():
        for out in items:
            if not out.solved:
                cat = out.failure_category or "unclassified_failure"
                grouped[(cfg_id, cat)].append(out.task_id)

    analysis: list[dict[str, Any]] = []
    for (cfg_id, cat), task_ids in sorted(
        grouped.items(), key=lambda kv: (-len(kv[1]), kv[0][0], kv[0][1])
    ):
        desc = _FAILURE_DESCRIPTIONS.get(
            cat,
            f"Ablation or operator capability omission ({cat}).",
        )
        analysis.append(
            {
                "config": cfg_id,
                "category": cat,
                "count": len(task_ids),
                "example_task_ids": task_ids[:6],
                "description": desc,
            }
        )
    return analysis


class BenchmarkService:
    """Implements ``BenchmarkServiceProtocol`` for REST API and CLI execution."""

    def __init__(self, results_dir: Path | None = None) -> None:
        self.results_dir = results_dir or RESULTS_DIR

    def list_datasets(self) -> list[BenchmarkDatasetSummary]:
        summaries: list[BenchmarkDatasetSummary] = []
        for ds_id in DATASET_IDS:
            meta = DATASET_METADATA[ds_id]
            tasks = load_dataset(ds_id)
            domains = sorted({str(t.get("domain", "general")) for t in tasks})
            summaries.append(
                BenchmarkDatasetSummary(
                    dataset_id=ds_id,
                    name=meta["name"],
                    description=meta["description"],
                    task_count=len(tasks),
                    domains=domains,
                )
            )
        return summaries

    def run_benchmark(self, request: BenchmarkRunRequest) -> BenchmarkReportDTO:
        overlap_report = verify_zero_fingerprint_overlap(request.dataset_ids)
        if not overlap_report["disjoint"]:
            raise RuntimeError(
                f"Refusing benchmark run due to seed/dataset fingerprint overlap: {overlap_report}"
            )

        tasks: list[dict[str, Any]] = []
        for ds_id in request.dataset_ids:
            tasks.extend(load_dataset(ds_id))
        if request.max_tasks is not None:
            tasks = tasks[: request.max_tasks]

        outcomes_by_config: dict[str, list[AgentTaskOutcome]] = {}
        all_task_results: list[dict[str, Any]] = []
        seeded_count = 0

        with tempfile.TemporaryDirectory(prefix="mathmind_bench_") as tmp_str:
            tmp_dir = Path(tmp_str)
            engine, session, repo, seeded_ids = create_non_leaking_knowledge_db(tmp_dir)
            seeded_count = len(seeded_ids)
            try:
                for cfg in request.configurations:
                    cfg_outcomes: list[AgentTaskOutcome] = []
                    for task in tasks:
                        if cfg == "A":
                            out = run_baseline_agent(task)
                        elif cfg == "B":
                            out = run_retrieval_agent(task, repo=repo)
                        else:
                            session.execute(text("DELETE FROM operator_executions"))
                            session.commit()
                            out = run_mathmind_agent(
                                task,
                                session=session,
                                repo=repo,
                                config_id="C",
                                seed=request.seed,
                            )
                        cfg_outcomes.append(out)
                        all_task_results.append(out.to_dict())
                    outcomes_by_config[cfg] = cfg_outcomes

                ablation_outcomes: dict[str, list[AgentTaskOutcome]] = {}
                if request.include_ablations:
                    for abl_id, spec in ABLATION_SPECS.items():
                        abl_list: list[AgentTaskOutcome] = []
                        for task in tasks:
                            session.execute(text("DELETE FROM operator_executions"))
                            session.commit()
                            out = run_mathmind_agent(
                                task,
                                session=session,
                                repo=repo,
                                config_id=abl_id,
                                seed=request.seed,
                                disabled_operators=spec["disabled_operators"],
                                disable_lean=bool(spec["disable_lean"]),
                            )
                            abl_list.append(out)
                            all_task_results.append(out.to_dict())
                        ablation_outcomes[abl_id] = abl_list
            finally:
                session.close()
                engine.dispose()

        summary_metrics: dict[str, Any] = {
            cfg: _compute_metrics(outcomes_by_config[cfg])
            for cfg in request.configurations
        }

        ablation_metrics: dict[str, Any] = {}
        if request.include_ablations:
            c_metrics = summary_metrics.get("C")
            for abl_id, abl_list in ablation_outcomes.items():
                m = _compute_metrics(abl_list)
                if c_metrics is not None:
                    m["delta_accuracy_vs_C"] = round(m["accuracy"] - c_metrics["accuracy"], 4)
                    m["delta_verified_vs_C"] = round(
                        m["verified_rate"] - c_metrics["verified_rate"], 4
                    )
                m["description"] = ABLATION_SPECS[abl_id]["description"]
                ablation_metrics[abl_id] = m

        combined_for_failures = dict(outcomes_by_config)
        combined_for_failures.update(ablation_outcomes)
        failure_analysis = _build_failure_analysis(combined_for_failures)

        env = build_execution_environment()
        has_llm_key = bool(os.environ.get("OPENAI_API_KEY", "").strip())
        llm_enabled = has_llm_key and os.environ.get("MATHMIND_BENCHMARK_ENABLE_LLM") == "1"
        notes = [
            (
                f"Isolated SQLite Knowledge DB seeded exclusively with prior_knowledge_seed.json "
                f"({seeded_count} items); verified zero structural_fingerprint overlap with evaluation splits."
            ),
            (
                f"External LLM API evaluation enabled={llm_enabled} (OPENAI_API_KEY present={has_llm_key}); "
                "deterministic algorithmic local agents executed with zero fabricated scores."
            ),
            (
                f"Lean 4 verification backend: lean_version={env.lean_version!r}, "
                f"mathlib_available={env.mathlib_available}; VERIFIED requires all 4 Lean kernel stages."
            ),
            (
                "Lean benchmark tasks are formalized and proved by the agent from the problem "
                "statement; dataset-provided lean_source is never forwarded. A Lean task counts "
                "as VERIFIED only when the 4-stage kernel audit accepts the synthesized proof."
            ),
        ]

        report = BenchmarkReportDTO(
            report_id=f"rep_{uuid.uuid4().hex[:12]}",
            created_at=utc_now_iso(),
            seed=request.seed,
            datasets=list(request.dataset_ids),
            configurations=list(request.configurations),
            summary_metrics=summary_metrics,
            ablation_metrics=ablation_metrics,
            failure_analysis=failure_analysis,
            task_results=all_task_results,
            environment=env,
            notes=notes,
        )
        self._persist_report(report)
        return report

    def _persist_report(
        self,
        report: BenchmarkReportDTO,
        *,
        output_path: Path | None = None,
    ) -> Path:
        self.results_dir.mkdir(parents=True, exist_ok=True)
        payload_text = report.model_dump_json(indent=2) + "\n"
        report_file = self.results_dir / f"{report.report_id}.json"
        report_file.write_text(payload_text, encoding="utf-8")

        latest_file = self.results_dir / "latest_report.json"
        latest_file.write_text(payload_text, encoding="utf-8")

        if output_path is not None and output_path.resolve() not in {
            report_file.resolve(),
            latest_file.resolve(),
        }:
            output_path.parent.mkdir(parents=True, exist_ok=True)
            output_path.write_text(payload_text, encoding="utf-8")
        return report_file

    def list_reports(self) -> list[BenchmarkReportDTO]:
        if not self.results_dir.exists():
            return []
        by_id: dict[str, BenchmarkReportDTO] = {}
        for json_file in sorted(self.results_dir.glob("*.json")):
            try:
                dto = BenchmarkReportDTO.model_validate_json(
                    json_file.read_text(encoding="utf-8")
                )
                by_id[dto.report_id] = dto
            except Exception:
                continue
        reports = list(by_id.values())
        reports.sort(key=lambda r: r.created_at, reverse=True)
        return reports


_DEFAULT_SERVICE = BenchmarkService()


def get_benchmark_service() -> BenchmarkServiceProtocol:
    """Lazy service accessor discovered by ``mathmind.api.app``."""
    return _DEFAULT_SERVICE


def register_benchmark_service(registry: ServiceRegistry) -> None:
    """Register the benchmark service into ``ServiceRegistry``."""
    registry.register_benchmark_service(_DEFAULT_SERVICE)


def main(argv: list[str] | None = None) -> None:
    parser = argparse.ArgumentParser(
        description="Run reproducible MathMind scientific benchmarks (Configs A, B, C + ablations)."
    )
    parser.add_argument(
        "--datasets",
        nargs="+",
        default=list(DATASET_IDS),
        choices=list(DATASET_IDS),
        help="Benchmark dataset IDs to evaluate (default: public_core synthetic_heldout).",
    )
    parser.add_argument(
        "--configs",
        nargs="+",
        default=["A", "B", "C"],
        choices=["A", "B", "C"],
        help="Agent configurations to run (default: A B C).",
    )
    parser.add_argument(
        "--include-ablations",
        "--ablations",
        dest="include_ablations",
        action="store_true",
        help="Run Module B/C/D/F/G and Lean 4 ablations on Config C.",
    )
    parser.add_argument(
        "--seed",
        type=int,
        default=20261215,
        help="Random seed for reproducible evaluation (default: 20261215).",
    )
    parser.add_argument(
        "--max-tasks",
        type=int,
        default=None,
        help="Optional cap on total tasks evaluated.",
    )
    parser.add_argument(
        "--output",
        type=str,
        default=str(RESULTS_DIR / "latest_report.json"),
        help="Output JSON report path (default: benchmarks/results/latest_report.json).",
    )
    args = parser.parse_args(argv)

    service = BenchmarkService()
    req = BenchmarkRunRequest(
        dataset_ids=args.datasets,
        configurations=args.configs,
        include_ablations=args.include_ablations,
        seed=args.seed,
        max_tasks=args.max_tasks,
    )
    report = service.run_benchmark(req)
    out_path = Path(args.output)
    if out_path.resolve() != (service.results_dir / "latest_report.json").resolve():
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(report.model_dump_json(indent=2) + "\n", encoding="utf-8")

    print(f"Benchmark Report {report.report_id} saved to {out_path}")
    print(json.dumps({"summary_metrics": report.summary_metrics, "ablation_metrics": report.ablation_metrics}, indent=2))


if __name__ == "__main__":
    main()
