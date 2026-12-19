"""Environment-driven runtime configuration for MathMind."""

from __future__ import annotations

import ipaddress
import os
from functools import lru_cache
from pathlib import Path
from typing import Literal

from pydantic import BaseModel, Field


def _default_project_root() -> Path:
    # backend/mathmind/core/config.py -> repo root is 3 parents up from backend/mathmind/core
    return Path(__file__).resolve().parents[3]


def is_loopback_host(host: str) -> bool:
    """Return True when *host* denotes a loopback interface (localhost/127.0.0.0/8/::1)."""
    normalized = host.strip().strip("[]").lower()
    if normalized == "localhost":
        return True
    try:
        return ipaddress.ip_address(normalized).is_loopback
    except ValueError:
        return False


def enforce_bind_security(
    host: str,
    *,
    api_token: str | None,
    allow_unauthenticated_remote: bool,
    interface: str,
) -> bool:
    """Fail closed when a network-exposed service would bind without authentication.

    Loopback binds are the default trust boundary and always pass. A non-loopback
    bind passes only when a bearer token is configured or when the explicit
    ``MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1`` override is set.

    Returns True when the bind is permitted solely by that explicit override so
    the caller can log a prominent warning. Raises RuntimeError otherwise.
    """
    if is_loopback_host(host):
        return False
    if api_token:
        return False
    if allow_unauthenticated_remote:
        return True
    raise RuntimeError(
        f"Refusing to bind the {interface} to non-loopback host {host!r} without "
        "authentication. Set MATHMIND_API_TOKEN to require a bearer token, bind to "
        "127.0.0.1/localhost, or set MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE=1 to "
        "explicitly accept an unauthenticated network-exposed server."
    )


class Settings(BaseModel):
    """Runtime settings loaded from environment variables with sensible defaults."""

    project_root: Path = Field(default_factory=_default_project_root)
    db_path: Path = Field(default_factory=lambda: _default_project_root() / "data" / "mathmind.db")
    lean_workspace: Path = Field(
        default_factory=lambda: _default_project_root() / "lean_workspace"
    )
    elan_bin: Path = Field(default_factory=lambda: Path(r"C:\Users\davea\.elan\bin"))
    execution_mode: Literal["subprocess", "in_process"] = "subprocess"
    # Loopback bind is the default trust boundary; only bind elsewhere with a token.
    host: str = "127.0.0.1"
    port: int = 8000
    # Optional bearer token; when set, /api/v1/* (except /api/v1/health) requires it.
    api_token: str | None = Field(default=None, repr=False)
    # Explicit opt-out from the fail-closed remote-bind check. Only for trusted
    # networks: it exposes an unauthenticated server to every reachable client.
    allow_unauthenticated_remote: bool = False
    mcp_host: str = "127.0.0.1"
    mcp_port: int = 8001
    log_level: str = "INFO"
    default_lean_timeout_s: float = 30.0

    model_config = {"frozen": True}

    @property
    def sqlalchemy_database_url(self) -> str:
        """Return SQLite SQLAlchemy URL for the configured db_path."""
        resolved = self.db_path.resolve()
        return f"sqlite:///{resolved.as_posix()}"


def load_settings_from_env() -> Settings:
    """Construct Settings from current OS environment variables."""
    root = _default_project_root()
    if env_root := os.environ.get("MATHMIND_PROJECT_ROOT"):
        root = Path(env_root)

    raw_db = os.environ.get("MATHMIND_DB_PATH")
    db_path = Path(raw_db) if raw_db else root / "data" / "mathmind.db"
    if not db_path.is_absolute():
        db_path = root / db_path

    raw_lean = os.environ.get("MATHMIND_LEAN_WORKSPACE")
    lean_ws = Path(raw_lean) if raw_lean else root / "lean_workspace"
    if not lean_ws.is_absolute():
        lean_ws = root / lean_ws

    raw_elan = os.environ.get("MATHMIND_ELAN_BIN")
    elan_bin = Path(raw_elan) if raw_elan else Path(r"C:\Users\davea\.elan\bin")

    exec_mode = os.environ.get("MATHMIND_EXECUTION_MODE", "subprocess").strip().lower()
    if exec_mode not in ("subprocess", "in_process"):
        exec_mode = "subprocess"

    api_token = os.environ.get("MATHMIND_API_TOKEN", "").strip() or None
    allow_unauthenticated_remote = (
        os.environ.get("MATHMIND_ALLOW_UNAUTHENTICATED_REMOTE", "").strip() == "1"
    )

    return Settings(
        project_root=root,
        db_path=db_path,
        lean_workspace=lean_ws,
        elan_bin=elan_bin,
        execution_mode=exec_mode,  # type: ignore[arg-type]
        host=os.environ.get("MATHMIND_HOST", "127.0.0.1"),
        port=int(os.environ.get("MATHMIND_PORT", "8000")),
        api_token=api_token,
        allow_unauthenticated_remote=allow_unauthenticated_remote,
        mcp_host=os.environ.get("MATHMIND_MCP_HOST", "127.0.0.1"),
        mcp_port=int(os.environ.get("MATHMIND_MCP_PORT", "8001")),
        log_level=os.environ.get("MATHMIND_LOG_LEVEL", "INFO"),
        default_lean_timeout_s=float(os.environ.get("MATHMIND_LEAN_TIMEOUT_S", "30.0")),
    )


@lru_cache(maxsize=1)
def get_settings() -> Settings:
    """Return cached runtime Settings."""
    return load_settings_from_env()


def reset_settings_cache() -> None:
    """Clear cached settings (useful in tests when modifying env vars)."""
    get_settings.cache_clear()
