"""Unit tests for Lean 4 Stage-1 comment-aware lexical pre-check and mandatory metadata guards."""

from __future__ import annotations

import pytest

from mathmind.core.schemas import LeanVerifyRequest
from mathmind.verification.lean_backend import (
    normalize_lean_statement,
    scan_forbidden_constructs,
    strip_lean_comments,
    verify_lean_code,
)


def test_strip_lean_comments_handles_nested_blocks_line_comments_and_strings() -> None:
    src = (
        "-- sorry in line comment\n"
        'def msg : String := "sorry inside string"\n'
        "/- outer comment /- nested sorry -/ still inside comment axiom foo -/\n"
        "theorem ok (n : Nat) : n = n := rfl\n"
    )
    stripped = strip_lean_comments(src)
    assert "axiom foo" not in stripped
    assert "nested sorry" not in stripped
    assert '"sorry inside string"' in stripped
    assert "theorem ok" in stripped


@pytest.mark.parametrize(
    "construct,snippet",
    [
        ("sorry", "theorem t : 1 = 1 := by sorry"),
        ("admit", "theorem t : 1 = 1 := by admit"),
        ("axiom", "axiom fake_ax : 1 = 2\ntheorem t : 1 = 2 := fake_ax"),
        ("unsafe", "unsafe def f : Nat := 0\ntheorem t : 1 = 1 := rfl"),
        ("partial", "partial def loop : Nat := loop\ntheorem t : 1 = 1 := rfl"),
        ("opaque", "opaque x : Nat\ntheorem t : 1 = 1 := rfl"),
        ("native_decide", "theorem t : 1 + 1 = 2 := by native_decide"),
        ("Lean.ofReduceBool", "theorem t : True := by exact Lean.ofReduceBool true"),
        ("Lean.trustCompiler", "theorem t : True := by exact Lean.trustCompiler"),
        ("unauthorized_import:Mathlib.Tactic", "import Mathlib.Tactic\ntheorem t : 1 = 1 := rfl"),
    ],
)
def test_scan_forbidden_constructs_detects_all_bypasses(construct: str, snippet: str) -> None:
    has_sorry, found = scan_forbidden_constructs(snippet)
    assert construct in found
    if construct in ("sorry", "admit"):
        assert has_sorry is True


def test_scan_allows_safe_imports_and_comments_only_sorry() -> None:
    src = (
        "import Init.Data.Nat.Basic\n"
        "/- /- sorry -/ safe nested comment -/\n"
        "-- admit in line comment\n"
        "theorem safe_thm (n : Nat) : n + 0 = n := Nat.add_zero n\n"
    )
    has_sorry, found = scan_forbidden_constructs(src)
    assert has_sorry is False
    assert found == []


def test_scan_detects_active_sorry_after_nested_comment() -> None:
    src = "/- /- inner -/ -/\ntheorem sneak : 1 = 2 := by sorry\n"
    has_sorry, found = scan_forbidden_constructs(src)
    assert has_sorry is True
    assert "sorry" in found


def test_verify_lean_code_rejects_missing_theorem_name_example_or_expected_statement() -> None:
    art_empty_name = verify_lean_code(
        LeanVerifyRequest(
            lean_source="theorem t : 1 = 1 := rfl",
            theorem_name="   ",
            expected_statement="1 = 1",
        )
    )
    assert art_empty_name.verified is False
    assert "theorem_name" in art_empty_name.stderr

    art_example = verify_lean_code(
        LeanVerifyRequest(
            lean_source="example : 1 = 1 := rfl",
            theorem_name="example",
            expected_statement="1 = 1",
        )
    )
    assert art_example.verified is False
    assert "example" in art_example.stderr

    art_empty_stmt = verify_lean_code(
        LeanVerifyRequest(
            lean_source="theorem t : 1 = 1 := rfl",
            theorem_name="t",
            expected_statement="   ",
        )
    )
    assert art_empty_stmt.verified is False
    assert "expected_statement" in art_empty_stmt.stderr


def test_normalize_lean_statement_unicode_and_binders() -> None:
    s1 = normalize_lean_statement("∀ (a b : ℕ), a + b = b + a")
    s2 = normalize_lean_statement("(a b : Nat) : a + b = b + a")
    assert s1 == s2
