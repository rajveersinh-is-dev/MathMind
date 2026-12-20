# MathMind MCP installer for Windows.
#
# One-liner (latest release):
#   irm https://raw.githubusercontent.com/rajveersinh-is-dev/MathMind/main/scripts/install.ps1 | iex
#
# Optional environment variables:
#   MATHMIND_VERSION      release tag to install (default: latest)
#   MATHMIND_INSTALL_DIR  install directory (default: %LOCALAPPDATA%\MathMind\bin)
#
# The script downloads the matching mathmind-mcp.exe and SHA256SUMS.txt from the
# GitHub Release, verifies the SHA-256 checksum, installs the binary, runs
# `mathmind-mcp health`, and prints MCP client snippets.
[CmdletBinding()]
param(
    [string]$Version = $env:MATHMIND_VERSION,
    [string]$InstallDir = $env:MATHMIND_INSTALL_DIR
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$Repo = 'rajveersinh-is-dev/MathMind'
$BinName = 'mathmind-mcp'
if (-not $Version) { $Version = 'latest' }
if (-not $InstallDir) { $InstallDir = Join-Path $env:LOCALAPPDATA 'MathMind\bin' }

function Write-Info([string]$Message) { Write-Host "[mathmind] $Message" -ForegroundColor Cyan }
function Stop-Install([string]$Message) { throw "[mathmind] error: $Message" }

# Older Windows PowerShell defaults to TLS 1.0, which GitHub rejects.
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {
    Write-Verbose "Could not force TLS 1.2: $_"
}

$arch = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture
switch ($arch) {
    'X64' { $target = 'x86_64-pc-windows-msvc' }
    'Arm64' {
        # Only an x64 build is published; Windows 11 on ARM runs it emulated.
        Write-Info "ARM64 Windows detected; installing the x64 build (runs under emulation)."
        $target = 'x86_64-pc-windows-msvc'
    }
    default { Stop-Install "unsupported architecture: $arch (only x86_64-pc-windows-msvc is published)" }
}

$Asset = "$BinName-$target.exe"
if ($Version -eq 'latest') {
    $Base = "https://github.com/$Repo/releases/latest/download"
} else {
    $Base = "https://github.com/$Repo/releases/download/$Version"
}

$Temp = Join-Path ([IO.Path]::GetTempPath()) ("mathmind-install-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $Temp -Force | Out-Null
try {
    $AssetPath = Join-Path $Temp $Asset
    $SumsPath = Join-Path $Temp 'SHA256SUMS.txt'

    Write-Info "downloading $Asset ($Version)"
    Invoke-WebRequest -Uri "$Base/$Asset" -OutFile $AssetPath -UseBasicParsing
    Invoke-WebRequest -Uri "$Base/SHA256SUMS.txt" -OutFile $SumsPath -UseBasicParsing

    $line = Select-String -Path $SumsPath -Pattern ('\s\*?' + [regex]::Escape($Asset) + '$') | Select-Object -First 1
    if (-not $line) { Stop-Install "$Asset is not listed in SHA256SUMS.txt" }
    $Expected = ($line.Line -split '\s+')[0].ToLowerInvariant()
    $Actual = (Get-FileHash -Algorithm SHA256 -Path $AssetPath).Hash.ToLowerInvariant()
    if ($Actual -ne $Expected) {
        Stop-Install "checksum mismatch for $Asset (expected $Expected, got $Actual)"
    }
    Write-Info 'SHA-256 checksum verified'

    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    $Destination = Join-Path $InstallDir "$BinName.exe"
    Copy-Item -Path $AssetPath -Destination $Destination -Force
    Write-Info "installed $Destination"

    Write-Info 'running health check'
    $Health = (& $Destination health 2>&1 | Out-String)
    if ($LASTEXITCODE -ne 0) { Stop-Install "health check failed: $Health" }
    if ($Health -notmatch '"status"\s*:\s*"ok"') { Stop-Install "unexpected health output: $Health" }
    Write-Info 'health check passed'
} finally {
    Remove-Item -Recurse -Force $Temp -ErrorAction SilentlyContinue
}

if (($env:Path -split ';') -notcontains $InstallDir) {
    Write-Info "adding $InstallDir to PATH for this session"
    $env:Path = "$InstallDir;$env:Path"
    Write-Info "to make it permanent: [Environment]::SetEnvironmentVariable('Path', [Environment]::GetEnvironmentVariable('Path','User') + ';$InstallDir', 'User')"
}

$Bin = Join-Path $InstallDir "$BinName.exe"
$BinJson = $Bin.Replace('\', '\\')
$VersionLine = $null
try { $VersionLine = (& $Bin --version 2>$null | Out-String).Trim() } catch { }
if (-not $VersionLine) { $VersionLine = $Bin }

Write-Host ''
Write-Host "MathMind MCP server ready: $VersionLine" -ForegroundColor Green
Write-Host "Binary: $Bin"
Write-Host @"

Claude Code (CLI):
  claude mcp add --transport stdio mathmind -- "$Bin" serve

Claude Code (.mcp.json):
  {
    "mcpServers": {
      "mathmind": { "type": "stdio", "command": "$BinJson", "args": ["serve"] }
    }
  }

OpenCode (opencode.json):
  {
    "`$schema": "https://opencode.ai/config.json",
    "mcp": {
      "mathmind": { "type": "local", "command": ["$BinJson", "serve"], "enabled": true }
    }
  }

Cursor (%USERPROFILE%\.cursor\mcp.json):
  {
    "mcpServers": {
      "mathmind": { "command": "$BinJson", "args": ["serve"] }
    }
  }

Antigravity (mcp_config.json, usually %USERPROFILE%\.gemini\antigravity\mcp_config.json):
  {
    "mcpServers": {
      "mathmind": { "command": "$BinJson", "args": ["serve"] }
    }
  }

"@
