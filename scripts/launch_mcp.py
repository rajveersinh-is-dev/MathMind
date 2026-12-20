#!/usr/bin/env python3
"""Launch the MathMind MCP server, preferring the native Rust binary.

Resolution order:

1. ``rust/target/release/mathmind-mcp[.exe]`` when it already exists.
2. The same binary after ``cargo build --release -p mathmind-mcp`` when
   ``cargo`` is on ``PATH``. Build output is captured so it can never corrupt
   the JSON-RPC stream on stdout.
3. The Python server ``python -m mathmind.mcp.server`` as a portable fallback.

Extra arguments are forwarded verbatim to the MCP server, so the script is a
drop-in replacement for ``mathmind-mcp``::

    uv run python scripts/launch_mcp.py --transport stdio

If no release binary exists and it cannot be built, the launcher falls back to
the Python server, so the MCP integration always starts. Use ``--no-build`` to
skip the optional cargo build, and ``--print-command`` to inspect the resolved
backend without starting the server.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
RUST_DIR = REPO_ROOT / "rust"
PYTHON_MODULE = "mathmind.mcp.server"


@dataclass(frozen=True)
class LaunchPlan:
    """The backend chosen by the launcher and the command it will execute."""

    backend: str
    argv: list[str]
    env: dict[str, str]


def rust_binary_path() -> Path:
    """Return the expected release binary path for the current platform."""
    name = "mathmind-mcp.exe" if os.name == "nt" else "mathmind-mcp"
    return RUST_DIR / "target" / "release" / name


def _is_executable(path: Path) -> bool:
    if not path.is_file():
        return False
    return os.name == "nt" or os.access(path, os.X_OK)


def _cargo() -> str | None:
    return shutil.which("cargo")


def build_rust_binary() -> Path | None:
    """Try to build the Rust MCP server; return the binary only if it appears."""
    cargo = _cargo()
    if cargo is None or not (RUST_DIR / "Cargo.toml").is_file():
        return None
    try:
        completed = subprocess.run(
            [cargo, "build", "--release", "-p", "mathmind-mcp"],
            cwd=RUST_DIR,
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError as exc:  # cargo vanished or is not runnable
        print(f"[launch_mcp] cargo could not start: {exc}", file=sys.stderr)
        return None

    if completed.returncode != 0:
        detail = (completed.stderr or completed.stdout or "").strip()
        message = "[launch_mcp] cargo build failed; falling back to Python."
        print(f"{message}\n{detail}" if detail else message, file=sys.stderr)
        return None

    binary = rust_binary_path()
    if not _is_executable(binary):
        print(
            "[launch_mcp] cargo succeeded but produced no MCP binary; "
            "falling back to Python.",
            file=sys.stderr,
        )
        return None
    return binary


def python_env() -> dict[str, str]:
    """Environment for the Python fallback, with the backend importable."""
    env = dict(os.environ)
    backend = str(REPO_ROOT / "backend")
    existing = env.get("PYTHONPATH")
    env["PYTHONPATH"] = backend + (os.pathsep + existing if existing else "")
    return env


def resolve_launch(server_args: list[str], *, allow_build: bool = True) -> LaunchPlan:
    """Choose the Rust binary when usable, otherwise the Python server."""
    binary = rust_binary_path()
    if not _is_executable(binary) and allow_build:
        binary = build_rust_binary()
    if binary is not None and _is_executable(binary):
        return LaunchPlan("rust", [str(binary), *server_args], dict(os.environ))
    return LaunchPlan(
        "python",
        [sys.executable, "-m", PYTHON_MODULE, *server_args],
        python_env(),
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Launch the MathMind MCP server (native Rust binary when available)."
    )
    parser.add_argument(
        "--print-command",
        action="store_true",
        help="Print the resolved backend and command as JSON, then exit.",
    )
    parser.add_argument(
        "--no-build",
        action="store_true",
        help="Do not build the Rust binary; use it only if it already exists.",
    )
    options, server_args = parser.parse_known_args(argv)

    plan = resolve_launch(server_args, allow_build=not options.no_build)
    if options.print_command:
        print(json.dumps({"backend": plan.backend, "command": plan.argv}))
        return 0

    os.chdir(REPO_ROOT)
    if os.name == "nt":
        # Windows keeps the wrapper alive so the child's stdio handles stay
        # inherited; closing stdin still shuts the MCP server down cleanly.
        return subprocess.call(plan.argv, cwd=REPO_ROOT, env=plan.env)
    os.execvpe(plan.argv[0], plan.argv, plan.env)
    return 1  # pragma: no cover - execvpe only returns when it fails


if __name__ == "__main__":
    raise SystemExit(main())
