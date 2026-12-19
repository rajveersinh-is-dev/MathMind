"""End-to-end tests for non-leaking benchmark datasets, 5 live demos, BenchmarkService, and latest_report.json."""

from __future__ import annotations

from pathlib import Path

from benchmarks.datasets import (
    load_dataset,
    load_prior_knowledge_seed,
    verify_zero_fingerprint_overlap,
)
from benchmarks.runner import RESULTS_DIR, BenchmarkService
from demos.registry import DemoRegistry

from mathmind.core.schemas import BenchmarkReportDTO, BenchmarkRunRequest


def test_non_leaking_dataset_zero_fingerprint_overlap() -> None:
    seed_items = load_prior_knowledge_seed()
    public_tasks = load_dataset("public_core")
    heldout_tasks = load_dataset("synthetic_heldout")

    assert len(seed_items) >= 1
    assert len(public_tasks) >= 10
    assert len(heldout_tasks) >= 10

    overlap = verify_zero_fingerprint_overlap(["public_core", "synthetic_heldout"])
    assert overlap["disjoint"] is True
    assert overlap["overlap_count"] == 0
    assert overlap["overlaps"] == []


def test_all_5_live_demos_execute_and_succeed() -> None:
    registry = DemoRegistry()
    descriptors = registry.list_demos()
    assert len(descriptors) == 5

    for desc in descriptors:
        res = registry.run_demo(desc.demo_id)
        assert res.demo_id == desc.demo_id
        assert res.success is True, f"Demo {desc.demo_id} failed: {res.summary}"
        assert res.duration_ms >= 0.0
        assert res.summary


def test_benchmark_service_abc_and_ablations_fast_e2e(tmp_path: Path) -> None:
    service = BenchmarkService(results_dir=tmp_path / "bench_results")
    req = BenchmarkRunRequest(
        dataset_ids=["public_core"],
        configurations=["A", "B", "C"],
        include_ablations=True,
        seed=20261215,
        max_tasks=5,
    )
    report = service.run_benchmark(req)
    assert isinstance(report, BenchmarkReportDTO)
    assert set(report.summary_metrics.keys()) == {"A", "B", "C"}
    assert report.summary_metrics["C"]["total_tasks"] == 5
    assert report.summary_metrics["C"]["false_promotion_rate"] == 0.0
    assert len(report.ablation_metrics) >= 1
    assert (tmp_path / "bench_results" / "latest_report.json").is_file()


def test_existing_latest_report_json_matches_schema() -> None:
    latest_path = RESULTS_DIR / "latest_report.json"
    assert latest_path.is_file()
    report = BenchmarkReportDTO.model_validate_json(latest_path.read_text(encoding="utf-8"))
    assert set(report.configurations) == {"A", "B", "C"}
    assert set(report.datasets) == {"public_core", "synthetic_heldout"}
    assert report.summary_metrics["C"]["accuracy"] >= report.summary_metrics["B"]["accuracy"]
    assert report.summary_metrics["C"]["false_promotion_rate"] == 0.0
    assert len(report.ablation_metrics) >= 1
