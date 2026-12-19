"""Regression tests for critical MathMind invariants and resolved bug reproducers."""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

import pytest

from mathmind.core.enums import VerificationStatus
from mathmind.core.errors import BudgetExceededError, SandboxViolationError
from mathmind.core.sandbox import parse_safe_expression, run_sandboxed_predicate
from mathmind.core.schemas import ResourceBudget
from mathmind.core.worker_runner import run_with_budget
from mathmind.engines.counterexample import attack_conjecture
from mathmind.knowledge.db import init_db, reconcile_orphaned_jobs
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.verification.lean_backend import scan_forbidden_constructs


def test_regression_is_prime_even_odd_shorthand_preserves_original_conjecture() -> None:
    for conj, dom, expected_key, expected_val in (
        ("n^2 + n + 41 is prime", "naturals", "n", 40),
        ("2*n + 1 is even", "integers", "n", 0),
        ("2*n is odd", "integers", "n", 0),
    ):
        res = attack_conjecture(conjecture=conj, domain=dom, search_bound=45, trials=40)
        assert res.original_conjecture == conj
        assert res.refuted is True
        assert res.verification_status == VerificationStatus.REFUTED
        assert res.minimal_counterexample is not None
        assert res.minimal_counterexample.assignment[expected_key] == expected_val


def test_regression_mcp_server_cli_help_zero_runtime_warning() -> None:
    repo_root = Path(__file__).resolve().parents[2]
    env = os.environ.copy()
    backend_dir = str(repo_root / "backend")
    existing_pp = env.get("PYTHONPATH", "")
    env["PYTHONPATH"] = os.pathsep.join(p for p in [backend_dir, str(repo_root), existing_pp] if p)

    proc = subprocess.run(
        [sys.executable, "-W", "error", "-m", "mathmind.mcp.server", "--help"],
        cwd=str(repo_root),
        env=env,
        capture_output=True,
        text=True,
        timeout=15.0,
        check=False,
    )
    assert proc.returncode == 0, f"stderr: {proc.stderr}"
    assert "RuntimeWarning" not in proc.stderr
    assert "--transport" in proc.stdout


def test_regression_bitxor_2_pow_10000_exponent_blocked() -> None:
    with pytest.raises(SandboxViolationError, match="Exponent magnitude"):
        parse_safe_expression("2^10000")

    with pytest.raises(SandboxViolationError, match="Exponent magnitude"):
        run_sandboxed_predicate("2^10000 > 0", {"x": 1})


def test_regression_nested_lean_block_comment_detection() -> None:
    # Nested comment containing sorry only inside comment must NOT trigger false positive
    clean_src = (
        "/- outer comment /- sorry -/ still in outer comment -/\n"
        "theorem clean_id (n : Nat) : n = n := rfl\n"
    )
    has_sorry_clean, found_clean = scan_forbidden_constructs(clean_src)
    assert has_sorry_clean is False
    assert found_clean == []

    # Active sorry immediately after properly closed nested comment MUST be detected
    sneaky_src = (
        "/- outer /- inner sorry -/ closed -/ theorem sneaky : 1 = 2 := by sorry\n"
    )
    has_sorry_sneaky, found_sneaky = scan_forbidden_constructs(sneaky_src)
    assert has_sorry_sneaky is True
    assert "sorry" in found_sneaky


def test_regression_reconcile_orphaned_jobs_on_startup(tmp_path: Path) -> None:
    db_path = tmp_path / "orphan_jobs.db"
    engine, session_factory = init_db(db_path)
    try:
        with session_factory() as session:
            repo = KnowledgeRepository(session)
            j_pending = repo.create_job(kind="operator:experiment", request_data={}, status="PENDING")
            j_running = repo.create_job(kind="orchestrate", request_data={}, status="RUNNING")
            j_done = repo.create_job(kind="operator:analyze_structure", request_data={}, status="COMPLETED")

            reconciled = reconcile_orphaned_jobs(session)
            assert reconciled == 2

            assert repo.get_job(j_pending.job_id).status == "FAILED"
            assert "Orphaned" in (repo.get_job(j_pending.job_id).error or "")
            assert repo.get_job(j_running.job_id).status == "FAILED"
            assert repo.get_job(j_done.job_id).status == "COMPLETED"
    finally:
        engine.dispose()


def test_regression_iss007_sandbox_pipe_drain_over_4kb() -> None:
    bindings = [{"i": i} for i in range(25)]
    res = run_sandboxed_predicate(
        "'A' * 200",
        bindings,
        timeout_s=5.0,
        max_output_bytes=262144,
    )
    assert isinstance(res, list)
    assert len(res) == 25
    assert all(item == "A" * 200 for item in res)

    with pytest.raises(BudgetExceededError) as exc_info:
        run_sandboxed_predicate(
            "'A' * 200",
            bindings,
            timeout_s=5.0,
            max_output_bytes=1024,
        )
    assert exc_info.value.budget_kind == "output_bytes"


def test_regression_iss007_worker_runner_pipe_drain_over_4kb() -> None:
    res = run_with_budget(
        "builtins:print",
        args=("X" * 6000,),
        budget=ResourceBudget(max_wall_time_s=10.0, max_output_bytes=262144),
        execution_mode="subprocess",
    )
    assert res.value is None

    with pytest.raises(BudgetExceededError) as exc_info:
        run_with_budget(
            "builtins:print",
            args=("X" * 6000,),
            budget=ResourceBudget(max_wall_time_s=10.0, max_output_bytes=1024),
            execution_mode="subprocess",
        )
    assert exc_info.value.budget_kind == "output_bytes"
