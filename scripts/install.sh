#!/usr/bin/env bash
# MathMind MCP installer for Linux and macOS.
#
# One-liner (latest release):
#   curl -fsSL https://raw.githubusercontent.com/rajveersinh-is-dev/MathMind/main/scripts/install.sh | bash
#
# Optional environment variables:
#   MATHMIND_VERSION      release tag to install (default: latest)
#   MATHMIND_INSTALL_DIR  install directory (default: ~/.local/bin)
#
# The script downloads the matching mathmind-mcp binary and SHA256SUMS.txt
# from the GitHub Release, verifies the SHA-256 checksum, installs the binary,
# runs `mathmind-mcp health`, and prints MCP client snippets.
set -euo pipefail

REPO="rajveersinh-is-dev/MathMind"
BIN_NAME="mathmind-mcp"
VERSION="${MATHMIND_VERSION:-latest}"
INSTALL_DIR="${MATHMIND_INSTALL_DIR:-$HOME/.local/bin}"

info() { printf '[mathmind] %s\n' "$*" >&2; }
die() { printf '[mathmind] error: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

download() { # download URL DEST
  if have curl; then
    curl -fsSL "$1" -o "$2"
  elif have wget; then
    wget -qO "$2" "$1"
  else
    die "curl or wget is required to download MathMind"
  fi
}

case "$(uname -s)" in
  Linux) os="linux" ;;
  Darwin) os="macos" ;;
  *) die "unsupported operating system: $(uname -s) (on Windows use scripts/install.ps1)" ;;
esac

case "$(uname -m)" in
  x86_64 | amd64)
    if [ "$os" = "macos" ]; then target="x86_64-apple-darwin"; else target="x86_64-unknown-linux-gnu"; fi
    ;;
  arm64 | aarch64)
    if [ "$os" = "macos" ]; then
      target="aarch64-apple-darwin"
    else
      die "no Linux arm64 release is published yet; build from source with 'cargo build --release -p mathmind-mcp' in rust/"
    fi
    ;;
  *) die "unsupported architecture: $(uname -m)" ;;
esac

asset="$BIN_NAME-$target"
if [ "$VERSION" = "latest" ]; then
  base="https://github.com/$REPO/releases/latest/download"
else
  base="https://github.com/$REPO/releases/download/$VERSION"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

info "downloading $asset ($VERSION)"
download "$base/$asset" "$tmp/$asset"
download "$base/SHA256SUMS.txt" "$tmp/SHA256SUMS.txt"

expected="$(awk -v asset="$asset" '{ name = $2; sub(/^\*/, "", name); if (name == asset) { print $1; exit } }' "$tmp/SHA256SUMS.txt")"
[ -n "$expected" ] || die "$asset is not listed in SHA256SUMS.txt"
if have sha256sum; then
  actual="$(sha256sum "$tmp/$asset" | awk '{print $1}')"
elif have shasum; then
  actual="$(shasum -a 256 "$tmp/$asset" | awk '{print $1}')"
else
  die "sha256sum or shasum is required to verify the download"
fi
if [ "$actual" != "$expected" ]; then
  die "checksum mismatch for $asset (expected $expected, got $actual)"
fi
info "SHA-256 checksum verified"

mkdir -p "$INSTALL_DIR"
dest="$INSTALL_DIR/$BIN_NAME"
cp "$tmp/$asset" "$dest.tmp"
chmod 755 "$dest.tmp"
mv -f "$dest.tmp" "$dest"
info "installed $dest"

info "running health check"
health="$("$dest" health 2>&1)" || die "health check failed: $health"
printf '%s\n' "$health" | grep -Eq '"status"[[:space:]]*:[[:space:]]*"ok"' \
  || die "unexpected health output: $health"
info "health check passed"

case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) info "add $INSTALL_DIR to PATH, for example: export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac

version_line="$("$dest" --version 2>/dev/null || printf '%s' "$dest")"

cat <<EOF

MathMind MCP server ready: $version_line
Binary: $dest

Claude Code (CLI):
  claude mcp add --transport stdio mathmind -- "$dest" serve

Claude Code (.mcp.json):
  {
    "mcpServers": {
      "mathmind": { "type": "stdio", "command": "$dest", "args": ["serve"] }
    }
  }

OpenCode (opencode.json):
  {
    "\$schema": "https://opencode.ai/config.json",
    "mcp": {
      "mathmind": { "type": "local", "command": ["$dest", "serve"], "enabled": true }
    }
  }

Cursor (~/.cursor/mcp.json):
  {
    "mcpServers": {
      "mathmind": { "command": "$dest", "args": ["serve"] }
    }
  }

Antigravity (mcp_config.json, usually ~/.gemini/antigravity/mcp_config.json):
  {
    "mcpServers": {
      "mathmind": { "command": "$dest", "args": ["serve"] }
    }
  }

EOF
