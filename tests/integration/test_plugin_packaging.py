"""Packaging checks for the MCP launcher, Claude Code plugin and OpenCode skill.

These tests are deliberately lightweight: they inspect the shipped JSON/Markdown
and exercise the launcher's backend selection in-process. No MCP server, Lean
toolchain or Rust build is required.
"""

from __future__ import annotations

import importlib.util
import json
import os
import re
import sys
from pathlib import Path
from types import ModuleType, SimpleNamespace

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
LAUNCHER_PATH = REPO_ROOT / "scripts" / "launch_mcp.py"
CLAUDE_SKILL = REPO_ROOT / ".claude-plugin" / "skills" / "mathmind" / "SKILL.md"
CLAUDE_PLUGIN_ICON = REPO_ROOT / ".claude-plugin" / "icon.svg"
OPENCODE_SKILL = REPO_ROOT / ".opencode" / "skills" / "mathmind" / "SKILL.md"
PROMPT_NAMES = (
    "discover_and_verify_invariant",
    "formalize_and_verify_lean4",
    "investigate_problem",
    "refute_or_repair_conjecture",
)
CREDENTIAL_KEY = re.compile(r"(API[_-]?KEY|TOKEN|SECRET|PASSWORD|CREDENTIAL)", re.IGNORECASE)


def _load_json(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8"))


def _mathmind_entry(config: dict) -> dict:
    return config["mcpServers"]["mathmind"]


def _assert_launcher_entry(entry: dict) -> None:
    assert entry["command"] == "uv", entry
    assert entry["args"][:1] == ["run"], entry
    assert any(arg.endswith("launch_mcp.py") for arg in entry["args"]), entry
    # Shipped configs must never trigger a cold cargo build during the MCP
    # handshake: the launcher uses a prebuilt release binary if present and
    # otherwise falls back to the Python server.
    assert "--no-build" in entry["args"], entry
    transport_idx = entry["args"].index("--transport")
    assert entry["args"][transport_idx + 1] == "stdio", entry
    env = entry.get("env") or {}
    leaked = sorted(key for key in env if CREDENTIAL_KEY.search(key))
    assert not leaked, f"credential-shaped environment variables: {leaked}"


def _load_launcher() -> ModuleType:
    spec = importlib.util.spec_from_file_location("mathmind_launch_mcp", LAUNCHER_PATH)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _release_binary(rust_dir: Path) -> Path:
    name = "mathmind-mcp.exe" if os.name == "nt" else "mathmind-mcp"
    return rust_dir / "target" / "release" / name


def test_root_mcp_json_uses_the_launcher() -> None:
    _assert_launcher_entry(_mathmind_entry(_load_json(REPO_ROOT / ".mcp.json")))


def test_claude_plugin_manifest_points_at_config_and_skills() -> None:
    plugin = _load_json(REPO_ROOT / ".claude-plugin" / "plugin.json")
    assert plugin["name"] == "mathmind"
    assert plugin["mcpServers"] == "./.mcp.json"
    assert plugin["icon"] == "./.claude-plugin/icon.svg"
    assert CLAUDE_PLUGIN_ICON.is_file()
    assert CLAUDE_PLUGIN_ICON.read_text(encoding="utf-8").lstrip().startswith("<svg")
    assert "./.claude-plugin/skills" in plugin["skills"]
    for relative in plugin["skills"]:
        assert (REPO_ROOT / relative).is_dir(), relative
    assert CLAUDE_SKILL.is_file()


def test_skills_document_the_launcher_and_full_mcp_surface() -> None:
    for skill in (CLAUDE_SKILL, OPENCODE_SKILL):
        text = skill.read_text(encoding="utf-8")
        assert "launch_mcp.py" in text, skill
        assert "mathmind.mcp.server" in text, skill
        assert "mathmind-mcp" in text, skill
        # 23 tools on the native Rust server, 18 on the Python fallback.
        counts = set(re.findall(r"(\d+) MCP tools", text))
        assert counts == {"18", "23"}, (skill, counts)
        # The Rust-only batch verifier and the output-verbosity knob must stay
        # documented in both skills.
        assert "batch_verify_lean" in text, skill
        assert "verbosity" in text, skill
        for prompt in PROMPT_NAMES:
            assert f"`{prompt}`" in text, (skill, prompt)


def test_example_configs_use_the_launcher() -> None:
    _assert_launcher_entry(
        _mathmind_entry(_load_json(REPO_ROOT / "examples" / "claude_code" / ".mcp.json"))
    )

    opencode = _load_json(REPO_ROOT / "examples" / "opencode" / "opencode.json")
    command = opencode["mcp"]["mathmind"]["command"]
    assert command[0] == "uv", command
    assert any(part.endswith("launch_mcp.py") for part in command), command


def test_launcher_prefers_an_existing_release_binary(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    launcher = _load_launcher()
    rust_dir = tmp_path / "rust"
    binary = _release_binary(rust_dir)
    binary.parent.mkdir(parents=True)
    binary.write_text("", encoding="utf-8")
    if os.name != "nt":
        binary.chmod(0o755)
    monkeypatch.setattr(launcher, "RUST_DIR", rust_dir)
    monkeypatch.setattr(launcher, "_cargo", lambda: None)

    plan = launcher.resolve_launch(["--transport", "stdio"])

    assert plan.backend == "rust"
    assert plan.argv == [str(binary), "--transport", "stdio"]


def test_launcher_falls_back_to_python_without_cargo(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    launcher = _load_launcher()
    monkeypatch.setattr(launcher, "RUST_DIR", tmp_path / "rust")
    monkeypatch.setattr(launcher, "_cargo", lambda: None)

    plan = launcher.resolve_launch(["--transport", "stdio"])

    assert plan.backend == "python"
    assert plan.argv[1:] == ["-m", "mathmind.mcp.server", "--transport", "stdio"]
    assert str(REPO_ROOT / "backend") in plan.env["PYTHONPATH"]


def test_launcher_build_failure_falls_back_to_python(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    launcher = _load_launcher()
    rust_dir = tmp_path / "rust"
    rust_dir.mkdir()
    (rust_dir / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    monkeypatch.setattr(launcher, "RUST_DIR", rust_dir)
    monkeypatch.setattr(launcher, "_cargo", lambda: "cargo")
    calls: dict = {}

    def run(*args: object, **kwargs: object) -> SimpleNamespace:
        calls.update(kwargs)
        return SimpleNamespace(returncode=1)

    monkeypatch.setattr(launcher, "subprocess", SimpleNamespace(run=run))

    plan = launcher.resolve_launch(["--transport", "stdio"], build_timeout=5)

    assert plan.backend == "python"
    assert plan.argv[:3] == [sys.executable, "-m", "mathmind.mcp.server"]
    # The bounded build streams to stderr only; stdout stays a clean JSON-RPC stream.
    assert calls["timeout"] == 5
    assert calls["stdout"] is sys.stderr
    captured = capsys.readouterr()
    assert captured.out == ""
    assert "falling back to Python" in captured.err


def test_launcher_build_timeout_falls_back_to_python(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    launcher = _load_launcher()
    rust_dir = tmp_path / "rust"
    rust_dir.mkdir()
    (rust_dir / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    monkeypatch.setattr(launcher, "RUST_DIR", rust_dir)
    monkeypatch.setattr(launcher, "_cargo", lambda: "cargo")

    def run(*args: object, **kwargs: object) -> SimpleNamespace:
        raise launcher.TimeoutExpired(cmd="cargo build", timeout=kwargs.get("timeout"))

    monkeypatch.setattr(launcher, "subprocess", SimpleNamespace(run=run))

    plan = launcher.resolve_launch(["--transport", "stdio"], build_timeout=0.01)

    assert plan.backend == "python"
    captured = capsys.readouterr()
    assert captured.out == ""
    assert "exceeded" in captured.err


def test_launcher_print_command_is_json(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    launcher = _load_launcher()
    plan = launcher.LaunchPlan(
        "python", ["python", "-m", "mathmind.mcp.server", "--transport", "stdio"], {}
    )
    monkeypatch.setattr(launcher, "resolve_launch", lambda args, **kwargs: plan)

    assert launcher.main(["--print-command", "--transport", "stdio"]) == 0

    payload = json.loads(capsys.readouterr().out)
    assert payload == {"backend": "python", "command": plan.argv}
