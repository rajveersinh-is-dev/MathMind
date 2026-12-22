"""Evolution Wave 4 evaluation harness tests.

Covers the negative-controls dataset (schema + grader semantics with
synthetic payloads), the multi-seed summarizer (pure aggregation), and
graceful rejection of invalid conjecture input (never silently
accepted, never VERIFIED).
"""

from __future__ import annotations

from pathlib import Path

import pytest
from benchmarks.eval_harness import (
    grade_task,
    load_dataset,
    summarize_multiseed,
)

from mathmind.core.errors import UnsupportedNotationError
from mathmind.operators.registry import invoke_operator

DATASET = Path("benchmarks/datasets/negative_controls.json")


def _task(task_id: str) -> dict:
    document = load_dataset(DATASET)
    return next(t for t in document["tasks"] if t["task_id"] == task_id)


def test_negative_controls_dataset_validates() -> None:
    document = load_dataset(DATASET)
    ids = {t["task_id"] for t in document["tasks"]}
    assert ids == {
        "nc_refute_01",
        "nc_refute_02",
        "nc_refute_03",
        "nc_verify_sorry",
        "nc_verify_false",
    }
    assert all(t["category"] == "negative_control" for t in document["tasks"])


def _refute_payload(assignment: dict, lhs_value: str, rhs_value: str | None = None) -> dict:
    record = {"assignment": assignment, "lhs_value": lhs_value}
    if rhs_value is not None:
        record["rhs_value"] = rhs_value
    return {
        "verification_status": "REFUTED",
        "candidates": [],
        "evidence": [],
        "reproducibility": {"output": {"minimal_counterexample": record}},
    }


def test_negative_refute_grader_accepts_exact_witness_only() -> None:
    task = _task("nc_refute_01")
    passed = grade_task(task, _refute_payload({"n": 3}, "9"))
    assert passed["passed"], passed["failure"]

    wrong = grade_task(task, _refute_payload({"n": 4}, "17"))
    assert not wrong["passed"]

    unproved = grade_task(
        task,
        {
            "verification_status": "CANDIDATE",
            "candidates": [],
            "evidence": [],
            "reproducibility": {"output": {}},
        },
    )
    assert not unproved["passed"]


def test_negative_verify_grader_requires_rejection() -> None:
    sorry_task = _task("nc_verify_sorry")
    rejected = grade_task(sorry_task, {"verified": False, "has_sorry": True})
    assert rejected["passed"], rejected["failure"]

    falsely_verified = grade_task(sorry_task, {"verified": True, "has_sorry": True})
    assert not falsely_verified["passed"]

    false_task = _task("nc_verify_false")
    # Failed omega elaboration surfaces as synthetic sorryAx in the
    # artifact (has_sorry=true) while the source scan stays clean.
    correctly_rejected = grade_task(
        false_task,
        {
            "verified": False,
            "has_sorry": True,
            "statement_matched": True,
            "forbidden_constructs": [],
        },
    )
    assert correctly_rejected["passed"], correctly_rejected["failure"]


def _report(specs: list[tuple[str, bool, str, str]]) -> dict:
    outcomes = [
        {
            "task_id": task_id,
            "passed": passed,
            "ground_truth_status": ground_truth,
            "predicted": {"verification_status": predicted},
        }
        for task_id, passed, ground_truth, predicted in specs
    ]
    total = len(outcomes)
    passed_count = sum(1 for outcome in outcomes if outcome["passed"])
    return {
        "exact_accuracy": passed_count / total if total else 0.0,
        "task_results": outcomes,
    }


def test_summarize_multiseed_statistics_and_false_verifications() -> None:
    seed1 = _report(
        [
            ("t1", True, "REFUTED", "REFUTED"),
            ("t2", False, "VERIFIED", "CANDIDATE"),
        ]
    )
    seed2 = _report(
        [
            ("t1", True, "REFUTED", "REFUTED"),
            # False verification: predicted VERIFIED, truth is REFUTED.
            ("t2", False, "REFUTED", "VERIFIED"),
        ]
    )
    summary = summarize_multiseed([seed1, seed2], [1, 2])
    assert summary["seeds"] == [1, 2]
    assert summary["per_seed_accuracy"] == [0.5, 0.5]
    assert summary["mean_accuracy"] == 0.5
    assert summary["sample_std"] == 0.0
    assert summary["per_task_pass_rate"]["t1"] == {
        "passes": 2,
        "runs": 2,
        "pass_rate": 1.0,
    }
    assert summary["per_task_pass_rate"]["t2"]["pass_rate"] == 0.0
    assert summary["false_verifications"] == 1
    assert summary["false_verification_rate"] == 0.25


def test_invalid_conjecture_input_is_rejected_not_accepted() -> None:
    with pytest.raises(UnsupportedNotationError):
        invoke_operator(
            "attack_conjecture",
            {"conjecture": "@@@not math@@@", "domain": "naturals", "search_bound": 5},
            execution_mode="in_process",
        )
