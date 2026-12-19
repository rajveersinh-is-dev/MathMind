"""Dynamic environment probing and reproducibility metadata builders."""

from __future__ import annotations

import importlib.metadata
import os
import platform as py_platform
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from functools import lru_cache
from pathlib import Path
from typing import Any

from mathmind.core.config import get_settings
from mathmind.core.enums import VerificationStatus
from mathmind.core.schemas import ExecutionEnvironment, ReproducibilityMetadata


def utc_now_iso() -> str:
    """Return current UTC timestamp formatted as ISO-8601 string."""
    return datetime.now(timezone.utc).isoformat()


def _pkg_version(name: str) -> str:
    try:
        return importlib.metadata.version(name)
    except importlib.metadata.PackageNotFoundError:
        return "unavailable"


def resolve_lean_executable(elan_bin: Path | None = None) -> str | None:
    """Locate `lean` binary on PATH or in the configured elan bin directory."""
    found = shutil.which("lean")
    if found:
        return found
    candidate_dir = elan_bin or get_settings().elan_bin
    for exe_name in ("lean.exe", "lean"):
        candidate = candidate_dir / exe_name
        if candidate.is_file():
            return str(candidate)
    return None


def resolve_lake_executable(elan_bin: Path | None = None) -> str | None:
    """Locate `lake` binary on PATH or in the configured elan bin directory."""
    found = shutil.which("lake")
    if found:
        return found
    candidate_dir = elan_bin or get_settings().elan_bin
    for exe_name in ("lake.exe", "lake"):
        candidate = candidate_dir / exe_name
        if candidate.is_file():
            return str(candidate)
    return None


def probe_lean_version(elan_bin: Path | None = None) -> str | None:
    """Run `lean --version` with a short timeout and return the version string or None."""
    lean_exe = resolve_lean_executable(elan_bin)
    if not lean_exe:
        return None
    env = os.environ.copy()
    bin_dir = str(Path(lean_exe).parent)
    if bin_dir not in env.get("PATH", ""):
        env["PATH"] = f"{bin_dir}{os.pathsep}{env.get('PATH', '')}"
    try:
        proc = subprocess.run(
            [lean_exe, "--version"],
            capture_output=True,
            text=True,
            timeout=5.0,
            env=env,
            check=False,
        )
        if proc.returncode == 0:
            line = proc.stdout.strip().splitlines()[0] if proc.stdout.strip() else ""
            return line or None
    except (OSError, subprocess.SubprocessError):
        return None
    return None


def probe_mathlib_available(lean_workspace: Path | None = None) -> bool:
    """Check honestly whether Mathlib is locally cached/configured in lean_workspace."""
    ws = lean_workspace or get_settings().lean_workspace
    if not ws.exists():
        return False
    mathlib_dir = ws / ".lake" / "packages" / "mathlib"
    return mathlib_dir.is_dir()


@lru_cache(maxsize=4)
def _cached_versions(elan_bin_str: str, lean_ws_str: str) -> tuple[str | None, bool]:
    lean_ver = probe_lean_version(Path(elan_bin_str))
    mathlib_ok = probe_mathlib_available(Path(lean_ws_str))
    return lean_ver, mathlib_ok


def clear_environment_probe_cache() -> None:
    """Reset cached Lean/Mathlib probe results."""
    _cached_versions.cache_clear()


def build_execution_environment(*, sandboxed: bool = False) -> ExecutionEnvironment:
    """Probe and return the current ExecutionEnvironment dynamically."""
    settings = get_settings()
    lean_ver, mathlib_ok = _cached_versions(
        str(settings.elan_bin), str(settings.lean_workspace)
    )
    return ExecutionEnvironment(
        python_version=sys.version.split()[0],
        platform=py_platform.platform(),
        sympy_version=_pkg_version("sympy"),
        numpy_version=_pkg_version("numpy"),
        scipy_version=_pkg_version("scipy"),
        networkx_version=_pkg_version("networkx"),
        lean_version=lean_ver,
        mathlib_available=mathlib_ok,
        sandboxed=sandboxed,
    )


def build_reproducibility_metadata(
    *,
    input_data: dict[str, Any],
    algorithm: str,
    algorithm_version: str = "1.0.0",
    parameters: dict[str, Any] | None = None,
    random_seed: int | None = None,
    output_data: dict[str, Any] | None = None,
    verification_status: VerificationStatus = VerificationStatus.CANDIDATE,
    intermediate_artifacts: list[dict[str, Any]] | None = None,
    duration_ms: float = 0.0,
    sandboxed: bool = False,
) -> ReproducibilityMetadata:
    """Construct a complete ReproducibilityMetadata record."""
    return ReproducibilityMetadata(
        input=input_data,
        algorithm=algorithm,
        algorithm_version=algorithm_version,
        parameters=parameters or {},
        random_seed=random_seed,
        output=output_data or {},
        execution_environment=build_execution_environment(sandboxed=sandboxed),
        verification_status=verification_status,
        intermediate_artifacts=intermediate_artifacts or [],
        timestamp=utc_now_iso(),
        duration_ms=round(float(duration_ms), 4),
    )
