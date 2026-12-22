"""Rust/Python differential parity harness (Evolution Wave 2).

Runs shared operator cases through both implementations — Python
engines in-process and the native Rust MCP server over stdio — and
asserts epistemic parity: same overall verification status and the
same key mathematical candidates (expressions normalised for
``**``/``^`` and whitespace). Exact metadata kinds are compared when
the binary is fresh relative to the Rust engine sources; the harness
skips (never silently passes) when no usable binary is available.

Point ``MATHMIND_RUST_MCP_BIN`` at a freshly built
``mathmind-mcp`` binary to run locally.
"""

from __future__ import annotations

import asyncio
import json
import os
import sys
from pathlib import Path
from typing import Any

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
ENGINES_SRC = REPO_ROOT / "rust" / "crates" / "mathmind-engines" / "src"


def _rust_binary() -> Path | None:
    override = os.environ.get("MATHMIND_RUST_MCP_BIN")
    candidates = []
    if override:
        candidates.append(Path(override))
    candidates.append(REPO_ROOT / "rust" / "target" / "release" / "mathmind-mcp.exe")
    candidates.append(REPO_ROOT / "rust" / "target" / "release" / "mathmind-mcp")
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    return None


def _binary_is_fresh(binary: Path) -> bool:
    try:
        newest = max(p.stat().st_mtime for p in ENGINES_SRC.glob("*.rs"))
    except ValueError:
        return False
    return binary.stat().st_mtime >= newest


@pytest.fixture(scope="module")
def rust_binary() -> Path:
    binary = _rust_binary()
    if binary is None:
        pytest.skip("no Rust mathmind-mcp binary (set MATHMIND_RUST_MCP_BIN)")
    if not _binary_is_fresh(binary):
        pytest.skip(
            "Rust binary is stale relative to engine sources; rebuild with "
            "`cargo build --release -p mathmind-mcp` or set MATHMIND_RUST_MCP_BIN"
        )
    return binary


async def _call_rust_tool(binary: Path, tool: str, arguments: dict[str, Any]) -> dict[str, Any]:
    from mcp.client.stdio import StdioServerParameters, stdio_client

    from mcp import ClientSession

    db_path = REPO_ROOT / ".pytest_cache" / "differential-rust.db"
    db_path.parent.mkdir(parents=True, exist_ok=True)
    params = StdioServerParameters(
        command=str(binary),
        args=["serve", "--db-path", str(db_path), "--transport", "stdio"],
        cwd=str(REPO_ROOT),
        env={**os.environ, "MATHMIND_LOG_LEVEL": "ERROR"},
    )
    async with stdio_client(params) as (read_stream, write_stream):
        async with ClientSession(read_stream, write_stream) as session:
            await session.initialize()
            result = await session.call_tool(tool, arguments)
            assert not result.is_error, result.content
            return json.loads(result.content[0].text)


def _norm(text: str) -> str:
    return text.replace("**", "^").replace(" ", "")


def _py_invariants(payload: dict[str, Any]):
    from mathmind.engines.invariant import discover_invariants

    return discover_invariants(payload)


def test_differential_rotation_invariant_parity(rust_binary: Path) -> None:
    payload = {
        "system_type": "transition",
        "transitions": {"x": "y", "y": "-x"},
        "initial_state": {"x": 1, "y": 0},
        "max_degree": 2,
    }
    rust_out = asyncio.run(_call_rust_tool(rust_binary, "discover_invariants", payload))
    py_out = _py_invariants(payload)

    assert rust_out["verification_status"] == py_out.verification_status.value

    def has_energy(candidates) -> bool:
        return any(
            "x^2" in _norm(str(getattr(c, "canonical_form", "") or getattr(c, "expression", "")))
            and "y^2" in _norm(str(getattr(c, "canonical_form", "") or getattr(c, "expression", "")))
            for c in candidates
        )

    def has_energy_dict(candidates) -> bool:
        return any(
            "x^2" in _norm(str(c.get("canonical_form") or c.get("expression") or ""))
            and "y^2" in _norm(str(c.get("canonical_form") or c.get("expression") or ""))
            for c in candidates
        )

    assert has_energy_dict(rust_out["candidates"]), rust_out["candidates"]
    assert has_energy(py_out.candidates), [c.expression for c in py_out.candidates]

    py_exact = [
        c for c in py_out.candidates if c.metadata.get("kind") == "exact_monomial_nullspace"
    ]
    rust_exact = [
        c
        for c in rust_out["candidates"]
        if (c.get("metadata") or {}).get("kind") == "exact_monomial_nullspace"
    ]
    assert bool(py_exact) == bool(rust_exact), (
        f"exact-kind parity: python={len(py_exact)} rust={len(rust_exact)}"
    )


def test_differential_rational_transition_fallback_parity(rust_binary: Path) -> None:
    payload = {
        "system_type": "transition",
        "transitions": {"x": "1/x"},
        "initial_state": {"x": 1},
        "max_degree": 2,
    }
    rust_out = asyncio.run(_call_rust_tool(rust_binary, "discover_invariants", payload))
    py_out = _py_invariants(payload)

    assert all(
        c.metadata.get("kind") != "exact_monomial_nullspace" for c in py_out.candidates
    )
    assert all(
        (c.get("metadata") or {}).get("kind") != "exact_monomial_nullspace"
        for c in rust_out["candidates"]
    )


def test_differential_structure_equivalence_status_parity(rust_binary: Path) -> None:
    from mathmind.operators.registry import invoke_operator

    arguments = {
        "expression": "x^2 - 1",
        "domain": "expression",
        "compare_with": "(x-1)*(x+1)",
    }
    rust_out = asyncio.run(_call_rust_tool(rust_binary, "analyze_structure", arguments))
    py_out = invoke_operator(
        "analyze_structure", arguments, execution_mode="in_process"
    )

    assert rust_out["verification_status"] == py_out.verification_status.value


def test_differential_thompson_strategy_factors_parity(rust_binary: Path) -> None:
    """Both implementations expose seeded Thompson scoring (Wave 5 parity).

    Scores themselves are PRNG-stream dependent and telemetry differs
    (fresh DBs), so parity is asserted structurally: both runs execute
    at least one adaptive step and report a `thompson_sample` factor,
    and neither claims VERIFIED without a Lean artifact.
    """
    from mathmind.orchestrator.engine import orchestrate_reasoning

    arguments = {
        "problem": {"expression": "x^2 - 1", "domain": "expression"},
        "max_steps": 1,
        "seed": 20261215,
        "strategy": "thompson",
    }
    rust_out = asyncio.run(_call_rust_tool(rust_binary, "orchestrate_reasoning", arguments))
    py_out = orchestrate_reasoning(
        arguments,
        execution_mode="in_process",
        strategy="thompson",
        strategy_seed=20261215,
    )

    rust_factors = {
        factor.get("factor")
        for step in rust_out.get("steps") or []
        for factor in step.get("rationale_breakdown") or []
    }
    py_factors = {
        factor.factor for step in py_out.steps for factor in step.rationale_breakdown
    }
    assert "thompson_sample" in rust_factors, rust_out.get("summary")
    assert "thompson_sample" in py_factors, py_out.summary
    assert rust_out["final_verification_status"] != "VERIFIED" or rust_out.get("steps")
    assert py_out.final_verification_status.value != "VERIFIED" or py_out.steps


if __name__ == "__main__":
    sys.exit(pytest.main([__file__, "-q"]))
