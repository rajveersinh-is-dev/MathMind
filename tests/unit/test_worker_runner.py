"""Unit tests for budgeted worker execution, Win32 Job Object, timeouts, and cancellation."""

from __future__ import annotations

import threading
import time

import pytest

from mathmind.core.cancellation import CancellationToken
from mathmind.core.errors import BudgetExceededError, CancelledError
from mathmind.core.schemas import ResourceBudget
from mathmind.core.worker_runner import run_with_budget


def test_worker_runner_subprocess_success() -> None:
    res = run_with_budget(
        "mathmind.operators._workers:run_analyze_structure_worker",
        args=({"expression": "(x + 1)^2", "domain": "expression"}, 20261215, 100, 10.0),
        budget=ResourceBudget(max_wall_time_s=10.0, max_memory_mb=512),
        execution_mode="subprocess",
    )
    assert isinstance(res.value, dict)
    assert res.value["operator_name"] == "analyze_structure"
    assert res.wall_ms >= 0.0
    assert res.memory_peak_mb >= 0.0


def test_worker_runner_subprocess_timeout_enforces_budget_exceeded() -> None:
    with pytest.raises(BudgetExceededError) as exc_info:
        run_with_budget(
            "time:sleep",
            args=(5.0,),
            budget=ResourceBudget(max_wall_time_s=0.25, max_memory_mb=256),
            execution_mode="subprocess",
        )
    assert exc_info.value.budget_kind == "wall_time"


def test_worker_runner_subprocess_cancellation_token() -> None:
    token = CancellationToken()

    def _cancel_soon() -> None:
        time.sleep(0.15)
        token.cancel("user requested abort")

    t = threading.Thread(target=_cancel_soon, daemon=True)
    t.start()
    try:
        with pytest.raises(CancelledError, match="user requested abort"):
            run_with_budget(
                "time:sleep",
                args=(5.0,),
                budget=ResourceBudget(max_wall_time_s=10.0, max_memory_mb=256),
                cancellation_token=token,
                execution_mode="subprocess",
            )
    finally:
        t.join(timeout=2.0)


def test_worker_runner_in_process_timeout_and_marker_cancellation(tmp_path) -> None:
    # Pre-cancelled via marker file
    marker = tmp_path / "cancel.flag"
    tok_pre = CancellationToken(marker_file=marker)
    tok_pre.cancel("marker abort")
    tok_check = CancellationToken(marker_file=marker)
    with pytest.raises(CancelledError, match="marker abort"):
        run_with_budget(
            lambda: 42,
            budget=ResourceBudget(max_wall_time_s=2.0),
            cancellation_token=tok_check,
            execution_mode="in_process",
        )

    # Timeout in_process
    with pytest.raises(BudgetExceededError):
        run_with_budget(
            lambda: time.sleep(1.5),
            budget=ResourceBudget(max_wall_time_s=0.15),
            execution_mode="in_process",
        )
