"""Two-level restricted mathematical execution sandbox.

Level 1: AST & SymPy structural guard for symbolic expressions and equations.
Level 2: Isolated ``python -I -S`` subprocess with stripped builtins, scrubbed env,
         Win32 Job Object limits, wall-time cap, and output byte cap.
"""

from __future__ import annotations

import ast
import json
import logging
import os
import re
import subprocess
import sys
import tempfile
import time
from typing import Any

import sympy as sp
from sympy.parsing.sympy_parser import (
    convert_xor,
    parse_expr,
    standard_transformations,
)

from mathmind.core.cancellation import CancellationToken
from mathmind.core.errors import (
    BudgetExceededError,
    CancelledError,
    SandboxViolationError,
    UnsupportedNotationError,
)
from mathmind.core.worker_runner import Win32JobObject, _PipeDrainer, _terminate_process_tree

MAX_INPUT_LENGTH = 4096
MAX_AST_DEPTH = 32
MAX_AST_NODES = 256
MAX_EXPONENT_MAGNITUDE = 1000
MAX_SYMPY_OPS = 512
MAX_SYMPY_DEPTH = 32
DEFAULT_MAX_OUTPUT_BYTES = 262144

_LOGGER = logging.getLogger(__name__)

_ALLOWED_SYMPY_FUNCTIONS: dict[str, Any] = {
    "sin": sp.sin,
    "cos": sp.cos,
    "tan": sp.tan,
    "cot": sp.cot,
    "sec": sp.sec,
    "csc": sp.csc,
    "asin": sp.asin,
    "acos": sp.acos,
    "atan": sp.atan,
    "sinh": sp.sinh,
    "cosh": sp.cosh,
    "tanh": sp.tanh,
    "exp": sp.exp,
    "log": sp.log,
    "ln": sp.log,
    "sqrt": sp.sqrt,
    "cbrt": sp.cbrt,
    "abs": sp.Abs,
    "Abs": sp.Abs,
    "factorial": sp.factorial,
    "binomial": sp.binomial,
    "comb": sp.binomial,
    "floor": sp.floor,
    "ceiling": sp.ceiling,
    "ceil": sp.ceiling,
    "sign": sp.sign,
    "gcd": sp.gcd,
    "lcm": sp.lcm,
    "Mod": sp.Mod,
    "mod": sp.Mod,
    "Min": sp.Min,
    "min": sp.Min,
    "Max": sp.Max,
    "max": sp.Max,
    "fibonacci": sp.fibonacci,
    "lucas": sp.lucas,
    "harmonic": sp.harmonic,
    "gamma": sp.gamma,
    "re": sp.re,
    "im": sp.im,
    "conjugate": sp.conjugate,
    "Rational": sp.Rational,
    "Integer": sp.Integer,
    "Float": sp.Float,
    "pi": sp.pi,
    "E": sp.E,
    "e": sp.E,
    "I": sp.I,
    "oo": sp.oo,
    "inf": sp.oo,
    "true": sp.true,
    "false": sp.false,
    "True": sp.true,
    "False": sp.false,
}

_SYMBOLIC_FUNCTION_NAMES: frozenset[str] = frozenset(
    {"f", "g", "h", "F", "G", "H", "a", "b", "u", "v", "y", "T", "P", "Q"}
)

_FORBIDDEN_NAMES: frozenset[str] = frozenset(
    {
        "eval",
        "exec",
        "compile",
        "open",
        "input",
        "print",
        "getattr",
        "setattr",
        "delattr",
        "hasattr",
        "globals",
        "locals",
        "vars",
        "dir",
        "type",
        "object",
        "breakpoint",
        "exit",
        "quit",
        "help",
        "os",
        "sys",
        "subprocess",
        "socket",
        "pathlib",
        "shutil",
        "importlib",
        "builtins",
        "__import__",
    }
)

_UNSUPPORTED_CHARS_RE = re.compile(r"[∫∑∏∀∃∈∉⊂⊆∪∩⇒⇔¬∧∨λ∇∂∞±×÷√°$@#;\\`~]")
_FORBIDDEN_AST_TYPES: tuple[type[ast.AST], ...] = (
    ast.Attribute,
    ast.Lambda,
    ast.ListComp,
    ast.SetComp,
    ast.DictComp,
    ast.GeneratorExp,
    ast.Import,
    ast.ImportFrom,
    ast.Global,
    ast.Nonlocal,
    ast.Yield,
    ast.YieldFrom,
    ast.Await,
    ast.Subscript,
    ast.Slice,
    ast.Starred,
    ast.NamedExpr,
    ast.JoinedStr,
    ast.FormattedValue,
    ast.Dict,
    ast.Set,
    ast.List,
)


def _check_notation_tokens(text: str) -> None:
    if not isinstance(text, str) or not text.strip():
        raise UnsupportedNotationError("Expression cannot be empty")
    if len(text) > MAX_INPUT_LENGTH:
        raise SandboxViolationError(
            f"Expression length ({len(text)}) exceeds maximum ({MAX_INPUT_LENGTH})"
        )
    if any(ord(ch) < 32 and ch not in ("\t",) for ch in text):
        raise UnsupportedNotationError("Control characters are not allowed in expressions")
    if m := _UNSUPPORTED_CHARS_RE.search(text):
        raise UnsupportedNotationError(
            f"Unsupported mathematical symbol {m.group(0)!r}",
            token=m.group(0),
            position=m.start(),
        )
    if ":=" in text:
        idx = text.index(":=")
        raise UnsupportedNotationError(
            "Assignment operator ':=' is not supported",
            token=":=",
            position=idx,
        )
    if "&&" in text or "||" in text:
        tok = "&&" if "&&" in text else "||"
        raise UnsupportedNotationError(
            f"Unsupported logical operator {tok!r}",
            token=tok,
            position=text.index(tok),
        )


def _find_postfix_factorial_bang(s: str) -> int:
    """Return the index of the next ``!`` outside string literals and not part of ``!=``.

    String literals (including f-strings) are skipped so that conversion
    specifiers such as ``f"{x!r}"`` are not mistaken for postfix factorials.
    """
    quote: str | None = None
    escaped = False
    for i, ch in enumerate(s):
        if quote is not None:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == quote:
                quote = None
            continue
        if ch in ("'", '"'):
            quote = ch
        elif ch == "!" and (i + 1 >= len(s) or s[i + 1] != "="):
            return i
    return -1


def rewrite_postfix_factorial(expr_str: str) -> str:
    """Rewrite postfix factorial notation such as ``n!`` or ``(n + 1)!`` to ``factorial(...)``."""
    s = expr_str
    while True:
        # Find next '!' outside string literals that is NOT '!='
        idx = _find_postfix_factorial_bang(s)
        if idx == -1:
            return s
        if idx == 0:
            raise UnsupportedNotationError(
                "Malformed postfix '!' at start of expression",
                token="!",
                position=0,
            )
        prev = s[idx - 1]
        if prev == ")":
            depth = 0
            start = idx - 1
            while start >= 0:
                if s[start] == ")":
                    depth += 1
                elif s[start] == "(":
                    depth -= 1
                    if depth == 0:
                        break
                start -= 1
            if depth != 0:
                raise UnsupportedNotationError(
                    "Unbalanced parentheses before '!'",
                    token="!",
                    position=idx,
                )
            # Include function identifier immediately preceding '(' if present
            fn_start = start
            while fn_start > 0 and (s[fn_start - 1].isalnum() or s[fn_start - 1] == "_"):
                fn_start -= 1
            operand = s[fn_start:idx]
            s = f"{s[:fn_start]}factorial({operand}){s[idx + 1:]}"
        elif prev.isalnum() or prev == "_":
            start = idx - 1
            while start > 0 and (s[start - 1].isalnum() or s[start - 1] in ("_", ".")):
                start -= 1
            operand = s[start:idx]
            s = f"{s[:start]}factorial({operand}){s[idx + 1:]}"
        else:
            raise UnsupportedNotationError(
                "Malformed postfix '!' operator",
                token="!",
                position=idx,
            )


def split_equation(text: str) -> tuple[str, str | None]:
    """Split an equation string on a single top-level ``=``.

    Rejects ``==`` ambiguity, nested ``=``, or multiple top-level ``=`` signs.
    Returns ``(lhs, rhs)`` where ``rhs`` is ``None`` if no top-level ``=`` exists.
    """
    _check_notation_tokens(text)
    if "==" in text:
        raise UnsupportedNotationError(
            "Ambiguous '==' operator; use single '=' for mathematical equations",
            token="==",
            position=text.index("=="),
        )

    depth = 0
    eq_positions: list[int] = []
    for i, ch in enumerate(text):
        if ch in ("(", "["):
            depth += 1
        elif ch in (")", "]"):
            depth -= 1
            if depth < 0:
                raise UnsupportedNotationError(
                    "Unbalanced closing bracket", token=ch, position=i
                )
        elif ch == "=":
            prev_ch = text[i - 1] if i > 0 else ""
            next_ch = text[i + 1] if i + 1 < len(text) else ""
            if prev_ch in ("<", ">", "!") or next_ch == "=":
                continue
            if depth != 0:
                raise UnsupportedNotationError(
                    "Equation '=' cannot appear inside parentheses or brackets",
                    token="=",
                    position=i,
                )
            eq_positions.append(i)

    if depth != 0:
        raise UnsupportedNotationError("Unclosed opening bracket or parenthesis")

    if len(eq_positions) > 1:
        raise UnsupportedNotationError(
            "Multiple '=' signs in equation are not supported",
            token="=",
            position=eq_positions[1],
        )

    if not eq_positions:
        return text.strip(), None

    pos = eq_positions[0]
    lhs = text[:pos].strip()
    rhs = text[pos + 1 :].strip()
    if not lhs or not rhs:
        raise UnsupportedNotationError(
            "Both sides of '=' equation must be non-empty",
            token="=",
            position=pos,
        )
    return lhs, rhs


def _extract_constant_number(node: ast.AST) -> int | float | None:
    if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)):
        return node.value
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.UAdd, ast.USub)):
        inner = _extract_constant_number(node.operand)
        if inner is not None:
            return -inner if isinstance(node.op, ast.USub) else inner
    if isinstance(node, ast.BinOp) and isinstance(
        node.op, (ast.Add, ast.Sub, ast.Mult, ast.Div, ast.Pow)
    ):
        left = _extract_constant_number(node.left)
        right = _extract_constant_number(node.right)
        if left is not None and right is not None:
            if isinstance(node.op, ast.Add):
                return left + right
            if isinstance(node.op, ast.Sub):
                return left - right
            if isinstance(node.op, ast.Mult):
                return left * right
            if isinstance(node.op, ast.Div) and right != 0:
                return left / right
            if isinstance(node.op, ast.Pow):
                # Never materialise the power just to bound-check it: callers
                # only compare its magnitude with a small limit, so a cheap
                # float estimate is sufficient and cannot become a memory
                # bomb itself (unlike computing left**right exactly).
                if right == 0:
                    return 1
                try:
                    magnitude = float(abs(left)) ** right
                except (OverflowError, ValueError, ZeroDivisionError):
                    return float("inf")
                if isinstance(magnitude, complex) or magnitude != magnitude:
                    return None
                return magnitude
    return None


def _inspect_python_ast(
    expr_str: str,
    *,
    allow_symbolic_functions: bool = True,
) -> None:
    try:
        tree = ast.parse(expr_str, mode="eval")
    except SyntaxError as exc:
        raise UnsupportedNotationError(
            f"Invalid mathematical syntax: {exc.msg}",
            token=exc.text.strip() if exc.text else None,
            position=exc.offset,
        ) from exc

    node_count = 0

    def _visit(node: ast.AST, depth: int) -> None:
        nonlocal node_count
        node_count += 1
        if depth > MAX_AST_DEPTH:
            raise SandboxViolationError(
                f"Expression AST depth exceeds limit ({MAX_AST_DEPTH})"
            )
        if node_count > MAX_AST_NODES:
            raise SandboxViolationError(
                f"Expression AST node count exceeds limit ({MAX_AST_NODES})"
            )
        if isinstance(node, _FORBIDDEN_AST_TYPES):
            raise SandboxViolationError(
                f"Forbidden construct in mathematical expression: {type(node).__name__}"
            )

        if isinstance(node, ast.Name):
            if node.id.startswith("_") or "__" in node.id:
                raise SandboxViolationError(
                    f"Dunder or private identifier not permitted: {node.id!r}"
                )
            if node.id in _FORBIDDEN_NAMES:
                raise SandboxViolationError(
                    f"Forbidden identifier in mathematical expression: {node.id!r}"
                )

        if isinstance(node, ast.Call):
            if not isinstance(node.func, ast.Name):
                raise SandboxViolationError("Only direct named function calls are allowed")
            fn_name = node.func.id
            if fn_name not in _ALLOWED_SYMPY_FUNCTIONS and not (
                allow_symbolic_functions and fn_name in _SYMBOLIC_FUNCTION_NAMES
            ):
                raise UnsupportedNotationError(
                    f"Unsupported function call {fn_name!r}",
                    token=fn_name,
                )
            if node.keywords:
                raise SandboxViolationError("Keyword arguments are not permitted in expressions")

        if isinstance(node, ast.BinOp) and isinstance(node.op, (ast.Pow, ast.BitXor)):
            exp_val = _extract_constant_number(node.right)
            if exp_val is not None and abs(exp_val) > MAX_EXPONENT_MAGNITUDE:
                raise SandboxViolationError(
                    f"Exponent magnitude {abs(exp_val)} exceeds limit ({MAX_EXPONENT_MAGNITUDE})"
                )

        for child in ast.iter_child_nodes(node):
            _visit(child, depth + 1)

    _visit(tree, 0)


def _sympy_expr_depth(expr: sp.Basic) -> int:
    if not expr.args:
        return 1
    return 1 + max(_sympy_expr_depth(arg) for arg in expr.args)


def _validate_sympy_expr(expr: sp.Basic) -> None:
    if _sympy_expr_depth(expr) > MAX_SYMPY_DEPTH:
        raise SandboxViolationError(
            f"SymPy expression tree depth exceeds limit ({MAX_SYMPY_DEPTH})"
        )
    ops = int(sp.count_ops(expr))
    if ops > MAX_SYMPY_OPS:
        raise SandboxViolationError(
            f"SymPy operation count ({ops}) exceeds limit ({MAX_SYMPY_OPS})"
        )
    for pow_node in expr.atoms(sp.Pow):
        exp = pow_node.exp
        if exp.is_number and getattr(exp, "is_real", False):
            try:
                if abs(float(exp)) > MAX_EXPONENT_MAGNITUDE:
                    raise SandboxViolationError(
                        f"Post-parse exponent magnitude exceeds limit ({MAX_EXPONENT_MAGNITUDE})"
                    )
            except (TypeError, ValueError):
                pass


def parse_safe_expression(
    expr_str: str,
    *,
    allow_symbolic_functions: bool = True,
) -> sp.Expr:
    """Parse a single mathematical expression safely through Level 1 guards."""
    _check_notation_tokens(expr_str)
    if "=" in expr_str:
        lhs, rhs = split_equation(expr_str)
        if rhs is not None:
            raise UnsupportedNotationError(
                "Expected expression, received equation with '='",
                token="=",
            )
    normalized = rewrite_postfix_factorial(expr_str.strip())
    _inspect_python_ast(normalized, allow_symbolic_functions=allow_symbolic_functions)

    local_dict: dict[str, Any] = dict(_ALLOWED_SYMPY_FUNCTIONS)
    if allow_symbolic_functions:
        for fn_name in _SYMBOLIC_FUNCTION_NAMES:
            if fn_name not in local_dict:
                # Only bind as Function if actually called as fn_name(
                if re.search(rf"\b{re.escape(fn_name)}\s*\(", normalized):
                    local_dict[fn_name] = sp.Function(fn_name)

    global_dict: dict[str, Any] = {
        "__builtins__": {},
        "Symbol": sp.Symbol,
        "Integer": sp.Integer,
        "Float": sp.Float,
        "Rational": sp.Rational,
        "Function": sp.Function,
        "Add": sp.Add,
        "Mul": sp.Mul,
        "Pow": sp.Pow,
        "Tuple": sp.Tuple,
        "Eq": sp.Eq,
        "Ne": sp.Ne,
        "Lt": sp.Lt,
        "Le": sp.Le,
        "Gt": sp.Gt,
        "Ge": sp.Ge,
        "And": sp.And,
        "Or": sp.Or,
        "Not": sp.Not,
    }
    try:
        parsed = parse_expr(
            normalized,
            local_dict=local_dict,
            global_dict=global_dict,
            transformations=standard_transformations + (convert_xor,),
            evaluate=False,
        )
    except Exception as exc:
        raise UnsupportedNotationError(
            f"Could not parse expression: {exc}",
        ) from exc

    if not isinstance(parsed, sp.Basic):
        raise UnsupportedNotationError("Parsed object is not a valid symbolic expression")

    _validate_sympy_expr(parsed)
    return parsed  # type: ignore[return-value]


def parse_safe_equation(
    text: str,
    *,
    allow_symbolic_functions: bool = True,
) -> tuple[sp.Expr, sp.Expr | None]:
    """Parse an equation ``lhs = rhs`` or expression safely through Level 1 guards."""
    lhs_str, rhs_str = split_equation(text)
    lhs_expr = parse_safe_expression(
        lhs_str, allow_symbolic_functions=allow_symbolic_functions
    )
    if rhs_str is None:
        return lhs_expr, None
    rhs_expr = parse_safe_expression(
        rhs_str, allow_symbolic_functions=allow_symbolic_functions
    )
    return lhs_expr, rhs_expr


# ---------------------------------------------------------------------------
# Level 2 — Isolated python -I -S Predicate Subprocess Sandbox
# ---------------------------------------------------------------------------

_LEVEL2_FORBIDDEN_AST: tuple[type[ast.AST], ...] = (
    ast.Import,
    ast.ImportFrom,
    ast.Lambda,
    ast.Global,
    ast.Nonlocal,
    ast.Yield,
    ast.YieldFrom,
    ast.Await,
    ast.NamedExpr,
)

# Names the Level-2 child exposes as *pure functions/constants*. No module
# objects are ever injected, so there is no public attribute chain (for
# example ``fractions.sys.modules["builtins"]``) for a predicate to walk.
_LEVEL2_SAFE_BUILTIN_NAMES: tuple[str, ...] = (
    "abs",
    "all",
    "any",
    "bool",
    "divmod",
    "enumerate",
    "filter",
    "float",
    "int",
    "len",
    "list",
    "map",
    "max",
    "min",
    "pow",
    "range",
    "round",
    "set",
    "sorted",
    "sum",
    "tuple",
    "zip",
)

_LEVEL2_MATH_FUNCTION_NAMES: tuple[str, ...] = (
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "sinh",
    "cosh",
    "tanh",
    "exp",
    "log",
    "log10",
    "sqrt",
    "factorial",
    "gcd",
    "lcm",
    "comb",
    "perm",
    "floor",
    "ceil",
    "isqrt",
    "fabs",
)

_LEVEL2_MATH_CONSTANT_NAMES: tuple[str, ...] = ("pi", "e", "inf")

_LEVEL2_CALLABLE_NAMES: frozenset[str] = frozenset(
    _LEVEL2_SAFE_BUILTIN_NAMES
    + _LEVEL2_MATH_FUNCTION_NAMES
    + ("Fraction", "Decimal")
)

_LEVEL2_RUNNER_SCRIPT = r"""
import decimal
import fractions
import json
import math
import sys

payload = json.loads(sys.stdin.read())
expr = payload["predicate"]
bindings_list = payload["bindings_list"]

safe_builtins = {
    "abs": abs,
    "all": all,
    "any": any,
    "bool": bool,
    "divmod": divmod,
    "enumerate": enumerate,
    "filter": filter,
    "float": float,
    "int": int,
    "len": len,
    "list": list,
    "map": map,
    "max": max,
    "min": min,
    "pow": pow,
    "range": range,
    "round": round,
    "set": set,
    "sorted": sorted,
    "sum": sum,
    "tuple": tuple,
    "zip": zip,
    "True": True,
    "False": False,
    "None": None,
}

def _sanitize_binding(value):
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    if isinstance(value, (list, tuple)):
        return [_sanitize_binding(v) for v in value]
    if isinstance(value, dict):
        return {str(k): _sanitize_binding(v) for k, v in value.items()}
    raise ValueError(
        "Unsupported binding value type: " + type(value).__name__
    )

# Pure functions/constants only: module objects are deliberately absent.
base_env = {
    "__builtins__": safe_builtins,
__MATH_BINDINGS__
    "Fraction": fractions.Fraction,
    "Decimal": decimal.Decimal,
}

code = compile(expr, "<sandbox_predicate>", "eval")
results = []
for row in bindings_list:
    local_ns = _sanitize_binding(row)
    val = eval(code, base_env, local_ns)
    if isinstance(val, (bool, int, float, str)) or val is None:
        results.append(val)
    else:
        results.append(bool(val))

sys.stdout.write(json.dumps({"ok": True, "results": results}))
""".replace(
    "__MATH_BINDINGS__",
    "\n".join(
        f"    {name!r}: math.{name},"
        for name in _LEVEL2_MATH_FUNCTION_NAMES + _LEVEL2_MATH_CONSTANT_NAMES
    ),
)

# A format field such as ``{0.__class__}`` is invisible to the AST as an
# Attribute node. Attribute access is banned outright below, but reject such
# fields inside string literals too as defence in depth.
_LEVEL2_FORMAT_FIELD_RE = re.compile(r"\{([^{}]*)\}")


def _check_level2_string_literal(value: str) -> None:
    for match in _LEVEL2_FORMAT_FIELD_RE.finditer(value):
        field = match.group(1).split("!", 1)[0].split(":", 1)[0].strip()
        if not field:
            continue
        if "." in field or "[" in field or "]" in field:
            raise SandboxViolationError(
                f"Format field attribute/index traversal is not permitted: {{{field}}}"
            )


def _validate_level2_predicate(predicate: str) -> str:
    if not isinstance(predicate, str) or not predicate.strip():
        raise SandboxViolationError("Predicate cannot be empty")
    if len(predicate) > MAX_INPUT_LENGTH:
        raise SandboxViolationError("Predicate exceeds maximum length")
    norm = rewrite_postfix_factorial(predicate.strip())
    # Convert '^' only if not bitwise intent? Keep Python syntax valid, convert '^' -> '**'
    # wait: inspect BitXor and Pow before converting
    try:
        tree = ast.parse(norm, mode="eval")
    except SyntaxError as exc:
        raise SandboxViolationError(f"Invalid predicate syntax: {exc.msg}") from exc

    node_count = 0

    def _visit(node: ast.AST, depth: int) -> None:
        nonlocal node_count
        node_count += 1
        if depth > MAX_AST_DEPTH or node_count > MAX_AST_NODES:
            raise SandboxViolationError("Predicate AST exceeds complexity limits")
        if isinstance(node, _LEVEL2_FORBIDDEN_AST):
            raise SandboxViolationError(
                f"Forbidden construct in predicate: {type(node).__name__}"
            )
        # Attribute access is rejected outright: even "public" attributes lead
        # to escape hatches (module objects, class hierarchies, str.format
        # field traversal), and no legitimate predicate needs one.
        if isinstance(node, ast.Attribute):
            raise SandboxViolationError(
                f"Attribute access is not permitted in predicates: {node.attr!r}"
            )
        if isinstance(node, ast.Name):
            if node.id.startswith("_") or "__" in node.id:
                raise SandboxViolationError(
                    f"Private or dunder identifier denied: {node.id!r}"
                )
            if node.id in _FORBIDDEN_NAMES:
                raise SandboxViolationError(
                    f"Forbidden identifier in predicate: {node.id!r}"
                )
        if isinstance(node, ast.Call):
            if not isinstance(node.func, ast.Name):
                raise SandboxViolationError(
                    "Only direct calls to whitelisted functions are permitted in predicates"
                )
            if node.func.id not in _LEVEL2_CALLABLE_NAMES:
                raise SandboxViolationError(
                    f"Function {node.func.id!r} is not permitted in predicates"
                )
            if node.func.id == "pow":
                # ``pow`` is whitelisted, so the ``**`` exponent guard above
                # must also cover its exponent argument or it becomes an
                # unbounded-computation bypass: pow(10, 10 ** 9).
                exponent_node = node.args[1] if len(node.args) >= 2 else None
                for keyword in node.keywords:
                    if keyword.arg == "exp":
                        exponent_node = keyword.value
                exp_val = (
                    _extract_constant_number(exponent_node)
                    if exponent_node is not None
                    else None
                )
                if exp_val is not None and abs(exp_val) > MAX_EXPONENT_MAGNITUDE:
                    raise SandboxViolationError(
                        f"Exponent magnitude {abs(exp_val)} exceeds limit "
                        f"({MAX_EXPONENT_MAGNITUDE})"
                    )
            for keyword in node.keywords:
                if keyword.arg is not None and "_" in keyword.arg:
                    raise SandboxViolationError(
                        f"Keyword argument {keyword.arg!r} is not permitted in predicates"
                    )
        if isinstance(node, ast.Constant) and isinstance(node.value, str):
            _check_level2_string_literal(node.value)
        if isinstance(node, ast.BinOp) and isinstance(node.op, (ast.Pow, ast.BitXor)):
            exp_val = _extract_constant_number(node.right)
            if exp_val is not None and abs(exp_val) > MAX_EXPONENT_MAGNITUDE:
                raise SandboxViolationError(
                    f"Exponent magnitude {abs(exp_val)} exceeds limit ({MAX_EXPONENT_MAGNITUDE})"
                )
        for child in ast.iter_child_nodes(node):
            _visit(child, depth + 1)

    _visit(tree, 0)
    return norm


def _level2_python_executable() -> str:
    """Return an interpreter that can be the sole process in the job object.

    On Windows a venv ``python.exe`` is a launcher that spawns the base
    interpreter, which would immediately hit an ``ActiveProcessLimit`` of one.
    Prefer the real base interpreter when it is available.
    """
    if sys.platform == "win32":
        base = getattr(sys, "_base_executable", None)
        if base and os.path.isfile(base):
            return base
    return sys.executable


def run_sandboxed_predicate(
    predicate: str,
    bindings: dict[str, Any] | list[dict[str, Any]],
    *,
    timeout_s: float = 5.0,
    max_memory_mb: int = 256,
    max_output_bytes: int = DEFAULT_MAX_OUTPUT_BYTES,
    cancellation_token: CancellationToken | None = None,
) -> list[Any] | Any:
    """Evaluate an untrusted predicate inside an isolated ``python -I -S`` subprocess.

    If ``bindings`` is a single dict, returns the single evaluated result.
    If ``bindings`` is a list of dicts, returns a list of results in order.
    """
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    single_mode = isinstance(bindings, dict)
    bindings_list = [bindings] if single_mode else list(bindings)
    clean_predicate = _validate_level2_predicate(predicate)

    scrubbed_env: dict[str, str] = {
        "PYTHONNOUSERSITE": "1",
        "PYTHONDONTWRITEBYTECODE": "1",
        "PYTHONIOENCODING": "utf-8",
    }
    if sys.platform == "win32":
        for key in ("SYSTEMROOT", "WINDIR"):
            if val := os.environ.get(key):
                scrubbed_env[key] = val

    payload_bytes = json.dumps(
        {"predicate": clean_predicate, "bindings_list": bindings_list}
    ).encode("utf-8")

    with tempfile.TemporaryDirectory(
        prefix="mathmind_l2_", ignore_cleanup_errors=True
    ) as tmp_dir:
        started = time.perf_counter()
        job: Win32JobObject | None = None
        proc: subprocess.Popen[bytes] | None = None
        drainer: _PipeDrainer | None = None
        try:
            job = Win32JobObject(max_memory_mb=max_memory_mb, max_processes=1)
            proc = subprocess.Popen(
                [_level2_python_executable(), "-I", "-S", "-c", _LEVEL2_RUNNER_SCRIPT],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                cwd=tmp_dir,
                env=scrubbed_env,
            )
            if not job.assign_pid(proc.pid) and sys.platform == "win32":
                # Without job assignment the memory cap and process limit are
                # silently unenforced for this child; surface that loudly.
                _LOGGER.warning(
                    "Failed to assign sandbox PID %d to the Win32 Job Object; "
                    "memory and process limits are not enforced for this run",
                    proc.pid,
                )

            drainer = _PipeDrainer(
                proc.stdout,
                proc.stderr,
                max_output_bytes=max_output_bytes,
            )
            drainer.start()

            if proc.stdin is not None:
                try:
                    proc.stdin.write(payload_bytes)
                    proc.stdin.close()
                except OSError:
                    pass

            while proc.poll() is None:
                if cancellation_token is not None and cancellation_token.is_cancelled():
                    _terminate_process_tree(proc, job)
                    raise CancelledError("Sandboxed predicate cancelled")
                if drainer.exceeded:
                    _terminate_process_tree(proc, job)
                    raise BudgetExceededError(
                        f"Sandboxed predicate output exceeded {max_output_bytes} bytes",
                        budget_kind="output_bytes",
                        limit=max_output_bytes,
                    )
                if time.perf_counter() - started > timeout_s:
                    _terminate_process_tree(proc, job)
                    raise BudgetExceededError(
                        f"Sandboxed predicate timed out after {timeout_s}s",
                        budget_kind="wall_time",
                        limit=timeout_s,
                    )
                drainer.wait(0.02)

            drainer.join(timeout=2.0)
            stdout_bytes, stderr_bytes = drainer.output()
            if (
                drainer.exceeded
                or len(stdout_bytes) + len(stderr_bytes) > max_output_bytes
            ):
                raise BudgetExceededError(
                    f"Sandboxed predicate output exceeded {max_output_bytes} bytes",
                    budget_kind="output_bytes",
                    limit=max_output_bytes,
                )

            if proc.returncode != 0:
                err_msg = stderr_bytes.decode("utf-8", errors="replace").strip()
                raise SandboxViolationError(
                    f"Sandboxed predicate execution failed: {err_msg or f'exit {proc.returncode}'}"
                )

            parsed = json.loads(stdout_bytes.decode("utf-8"))
            results = parsed.get("results", [])
            return results[0] if single_mode else results
        finally:
            if proc is not None:
                if proc.poll() is None:
                    _terminate_process_tree(proc, job)
                else:
                    try:
                        proc.wait(timeout=2.0)
                    except (OSError, subprocess.TimeoutExpired):
                        pass
            if drainer is not None:
                drainer.join(timeout=1.0)
            if proc is not None:
                if proc.stdin is not None:
                    try:
                        proc.stdin.close()
                    except OSError:
                        pass
                for pipe, alive in (
                    (proc.stdout, drainer.stdout_alive() if drainer else False),
                    (proc.stderr, drainer.stderr_alive() if drainer else False),
                ):
                    if pipe is not None and not alive:
                        try:
                            pipe.close()
                        except OSError:
                            pass
            if job is not None:
                job.close()
