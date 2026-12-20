#!/usr/bin/env python3
"""Launch the MathMind MCP server, preferring the native Rust binary.

Resolution order:

1. ``rust/target/release/mathmind-mcp[.exe]`` when it already exists.
2. The same binary after a bounded ``cargo build --release -p mathmind-mcp``
   when ``cargo`` is on ``PATH``. Build output is streamed to stderr so it can
   never corrupt the JSON-RPC stream on stdout, and the build is abandoned
   after ``--build-timeout`` seconds (default 20) so a cold compile cannot
   stall the MCP handshake.
3. The Python server ``python -m mathmind.mcp.server`` as a portable fallback.

Extra arguments are forwarded verbatim to the MCP server, so the script is a
drop-in replacement for ``mathmind-mcp``::

    uv run python scripts/launch_mcp.py --transport stdio

If no release binary exists and it cannot be built in time, the launcher falls
back to the Python server, so the MCP integration always starts. Use
``--no-build`` to skip the optional cargo build entirely, and
``--print-command`` to inspect the resolved backend without starting the
server.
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
from subprocess import TimeoutExpired

REPO_ROOT = Path(__file__).resolve().parents[1]
RUST_DIR = REPO_ROOT / "rust"
PYTHON_MODULE = "mathmind.mcp.server"
#: Seconds the optional cargo build may take before falling back to Python.
DEFAULT_BUILD_TIMEOUT_SECONDS = 20.0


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


def build_rust_binary(timeout: float = DEFAULT_BUILD_TIMEOUT_SECONDS) -> Path | None:
    """Try to build the Rust MCP server; return the binary only if it appears.

    The build is bounded by ``timeout`` seconds. Cargo's output is streamed to
    stderr (never stdout), so the MCP JSON-RPC stream stays clean even while a
    cold build is running; on timeout or failure the caller falls back to the
    Python server instead of blocking the MCP handshake.
    """
    cargo = _cargo()
    if cargo is None or not (RUST_DIR / "Cargo.toml").is_file():
        return None
    print(
        f"[launch_mcp] building the Rust MCP server (timeout {timeout:g}s); "
        "progress is written to stderr...",
        file=sys.stderr,
    )
    try:
        completed = subprocess.run(
            [cargo, "build", "--release", "-p", "mathmind-mcp"],
            cwd=RUST_DIR,
            stdout=sys.stderr,
            stderr=None,
            text=True,
            check=False,
            timeout=timeout,
        )
    except TimeoutExpired:
        print(
            f"[launch_mcp] cargo build exceeded {timeout:g}s; falling back to Python.",
            file=sys.stderr,
        )
        return None
    except OSError as exc:  # cargo vanished or is not runnable
        print(f"[launch_mcp] cargo could not start: {exc}", file=sys.stderr)
        return None

    if completed.returncode != 0:
        print(
            f"[launch_mcp] cargo build failed (exit {completed.returncode}); "
            "falling back to Python.",
            file=sys.stderr,
        )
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


def resolve_launch(
    server_args: list[str],
    *,
    allow_build: bool = True,
    build_timeout: float = DEFAULT_BUILD_TIMEOUT_SECONDS,
) -> LaunchPlan:
    """Choose the Rust binary when usable, otherwise the Python server."""
    binary = rust_binary_path()
    if not _is_executable(binary) and allow_build:
        binary = build_rust_binary(build_timeout)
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
    parser.add_argument(
        "--build-timeout",
        type=float,
        default=DEFAULT_BUILD_TIMEOUT_SECONDS,
        metavar="SECONDS",
        help=(
            "Abandon the optional cargo build after SECONDS and fall back to "
            f"the Python server (default {DEFAULT_BUILD_TIMEOUT_SECONDS:g})."
        ),
    )
    options, server_args = parser.parse_known_args(argv)
    if options.build_timeout <= 0:
        parser.error("--build-timeout must be a positive number of seconds")

    plan = resolve_launch(
        server_args,
        allow_build=not options.no_build,
        build_timeout=options.build_timeout,
    )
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
