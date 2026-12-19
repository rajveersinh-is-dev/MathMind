"""Unit tests for Level 1 AST/SymPy sandbox and Level 2 isolated subprocess sandbox."""

from __future__ import annotations

import pytest
import sympy as sp

from mathmind.core.errors import (
    BudgetExceededError,
    SandboxViolationError,
    UnsupportedNotationError,
)
from mathmind.core.sandbox import (
    parse_safe_equation,
    parse_safe_expression,
    rewrite_postfix_factorial,
    run_sandboxed_predicate,
    split_equation,
)


def test_level1_valid_expressions_and_equations() -> None:
    expr = parse_safe_expression("(x + y)^2 - 2*x*y")
    assert isinstance(expr, sp.Basic)
    assert sp.simplify(expr - (sp.Symbol("x") ** 2 + sp.Symbol("y") ** 2)) == 0

    lhs, rhs = parse_safe_equation("n! + binomial(n, 2) = factorial(n) + n*(n-1)/2")
    assert rhs is not None
    assert "factorial" in rewrite_postfix_factorial("n!")
    assert split_equation("x + 1 = 2") == ("x + 1", "2")


def _balanced_sum(terms: list[str]) -> str:
    if len(terms) == 1:
        return terms[0]
    mid = len(terms) // 2
    return f"({_balanced_sum(terms[:mid])} + {_balanced_sum(terms[mid:])})"


def test_level1_blocks_ast_depth_and_node_count() -> None:
    # Deeply nested BinOp > MAX_AST_DEPTH (32)
    nested = "x"
    for _ in range(36):
        nested = f"(1 + {nested})"
    with pytest.raises(SandboxViolationError, match="depth"):
        parse_safe_expression(nested)

    # Balanced tree of 150 terms: depth ~9 <= 32, node count > MAX_AST_NODES (256)
    many_nodes = _balanced_sum(["x"] * 150)
    with pytest.raises(SandboxViolationError, match="node count"):
        parse_safe_expression(many_nodes)


def test_level1_blocks_pow_and_bitxor_exponents() -> None:
    # BitXor `^` parses as ast.BitXor before SymPy convert_xor converts to **
    with pytest.raises(SandboxViolationError, match="Exponent magnitude"):
        parse_safe_expression("2^10000")

    with pytest.raises(SandboxViolationError, match="Exponent magnitude"):
        parse_safe_expression("x**(500 + 600)")

    # Allowed boundary exponent <= 1000
    ok = parse_safe_expression("x^10")
    assert ok == sp.Pow(sp.Symbol("x"), 10, evaluate=False)


def test_level1_blocks_dunders_imports_attributes_and_unsupported_notation() -> None:
    for bad in (
        "__import__('os').system('dir')",
        "x.__class__",
        "lambda x: x + 1",
        "[x for x in range(5)]",
        "os.getcwd()",
        "open",
        "eval",
    ):
        with pytest.raises(SandboxViolationError):
            parse_safe_expression(bad)

    for bad_call in ("open('secret.txt')", "eval('1+1')"):
        with pytest.raises((SandboxViolationError, UnsupportedNotationError)):
            parse_safe_expression(bad_call)

    for bad_notation in (
        "",
        "x == 1",
        "x = 1 = 2",
        "∫ x dx",
        "∀ x, x = x",
        "x := 5",
    ):
        with pytest.raises(UnsupportedNotationError):
            parse_safe_equation(bad_notation)


def test_level1_post_parse_sympy_op_count_guard() -> None:
    # Construct expression with <= 256 Python AST nodes whose SymPy parse exceeds 512 ops,
    # e.g., factorial/binomial expansion is unevaluated, so use nested calls/binary ops
    # ~110 variables in product/sum stays <256 AST nodes? Wait: 128 terms in sum is 255 AST nodes.
    # Instead test _validate_sympy_expr directly with an expanded SymPy expression > 512 ops
    from mathmind.core.sandbox import _validate_sympy_expr

    x, y, z = sp.symbols("x y z")
    huge_expr = sp.expand((x + y + z + 1) ** 14)
    assert int(sp.count_ops(huge_expr)) > 512
    with pytest.raises(SandboxViolationError, match="operation count"):
        _validate_sympy_expr(huge_expr)


def test_level2_sandboxed_predicate_allows_safe_math_and_blocks_escapes() -> None:
    res = run_sandboxed_predicate(
        "n * (n + 1) // 2 == sum(range(n + 1)) and gcd(n, n + 1) == 1",
        [{"n": 5}, {"n": 10}],
    )
    assert res == [True, True]
    assert run_sandboxed_predicate("x**2 > 4", {"x": 3}) is True

    # Block BitXor exponent bomb in Level 2
    with pytest.raises(SandboxViolationError):
        run_sandboxed_predicate("2^10000 > 0", {"x": 1})

    # Block open, __import__, os, socket, dunder attributes in Level 2
    for malicious in (
        "open('x.txt', 'w')",
        "__import__('os').listdir('.')",
        "os.system('echo hi')",
        "socket.socket()",
        "(1).__class__.__mro__",
        "().__class__.__bases__[0].__subclasses__()",
    ):
        with pytest.raises(SandboxViolationError):
            run_sandboxed_predicate(malicious, {"x": 1})


def test_level2_sandbox_enforces_wall_time_and_output_cap() -> None:
    # Infinite/long CPU loop in isolated python -I -S subprocess
    with pytest.raises(BudgetExceededError) as exc_info:
        run_sandboxed_predicate(
            "sum(i for i in range(10**9))",
            {"x": 1},
            timeout_s=0.3,
        )
    assert exc_info.value.budget_kind == "wall_time"

    # Output byte cap enforced when returning output exceeding max_output_bytes (2500 > 2048, < 4096 Win32 pipe buffer)
    with pytest.raises(BudgetExceededError) as out_exc:
        run_sandboxed_predicate(
            "'A' * 120",
            [{"i": i} for i in range(20)],
            timeout_s=5.0,
            max_output_bytes=2048,
        )
    assert out_exc.value.budget_kind == "output_bytes"
