"""Integration tests against the real Lean 4.37.0 4-stage formal verification backend."""

from __future__ import annotations

import pytest
from sqlalchemy.orm import Session

from mathmind.core.reproducibility import resolve_lean_executable
from mathmind.core.schemas import LeanVerifyRequest
from mathmind.knowledge.repository import KnowledgeRepository
from mathmind.verification.lean_backend import verify_lean_code


@pytest.fixture(autouse=True)
def _require_lean4() -> None:
    if resolve_lean_executable() is None:
        pytest.skip("Lean 4 executable not installed on host")


def test_real_lean4_valid_nat_theorem_passes_all_4_stages(db_session: Session) -> None:
    src = (
        "theorem test_nat_add_comm (a b : Nat) : a + b = b + a := by\n"
        "  exact Nat.add_comm a b\n"
    )
    art = verify_lean_code(
        LeanVerifyRequest(
            lean_source=src,
            theorem_name="test_nat_add_comm",
            expected_statement="forall (a b : Nat), a + b = b + a",
            timeout_s=30.0,
        ),
        session=db_session,
    )
    assert art.exit_code == 0
    assert art.has_sorry is False
    assert art.forbidden_constructs == []
    assert art.unintended_axioms == []
    assert art.statement_matched is True
    assert art.verified is True

    # Persisted to SQLite verification_artifacts
    fetched = KnowledgeRepository(db_session).get_verification_artifact(art.id)
    assert fetched.id == art.id
    assert fetched.verified is True


def test_real_lean4_rejects_sorry_and_custom_axiom(db_session: Session) -> None:
    sorry_art = verify_lean_code(
        LeanVerifyRequest(
            lean_source="theorem bad_sorry (n : Nat) : n + 1 = n := by\n  sorry\n",
            theorem_name="bad_sorry",
            expected_statement="forall (n : Nat), n + 1 = n",
        ),
        session=db_session,
    )
    assert sorry_art.verified is False
    assert sorry_art.has_sorry is True
    assert "sorry" in sorry_art.forbidden_constructs

    axiom_art = verify_lean_code(
        LeanVerifyRequest(
            lean_source=(
                "axiom custom_false : 1 = 2\n"
                "theorem bad_ax : 1 = 2 := custom_false\n"
            ),
            theorem_name="bad_ax",
            expected_statement="1 = 2",
        ),
        session=db_session,
    )
    assert axiom_art.verified is False
    assert "axiom" in axiom_art.forbidden_constructs


def test_real_lean4_rejects_statement_mismatch_and_trivial_true_proof(
    db_session: Session,
) -> None:
    mismatch_art = verify_lean_code(
        LeanVerifyRequest(
            lean_source="theorem actual_rfl (n : Nat) : n = n := rfl\n",
            theorem_name="actual_rfl",
            expected_statement="forall (n : Nat), n + 1 = n",
        ),
        session=db_session,
    )
    assert mismatch_art.exit_code == 0
    assert mismatch_art.statement_matched is False
    assert mismatch_art.verified is False

    # C4T-02: a genuine `True` theorem is accepted only against the literal
    # claim `True`; the same proof can never certify a substantive statement.
    true_art = verify_lean_code(
        LeanVerifyRequest(
            lean_source="theorem trivial_claim : True := trivial\n",
            theorem_name="trivial_claim",
            expected_statement="True",
        ),
        session=db_session,
    )
    assert true_art.exit_code == 0
    assert true_art.statement_matched is True
    assert true_art.verified is True

    spoofed_art = verify_lean_code(
        LeanVerifyRequest(
            lean_source="theorem trivial_claim : True := trivial\n",
            theorem_name="trivial_claim",
            expected_statement="1 = 1",
        ),
        session=db_session,
    )
    assert spoofed_art.exit_code == 0
    assert spoofed_art.statement_matched is False
    assert spoofed_art.verified is False
