<#
.SYNOPSIS
    Starts the MathMind FastAPI REST API backend server (PowerShell 5.1 compatible).
#>
[CmdletBinding()]
param(
    [string]$HostAddress = "127.0.0.1",
    [int]$Port = 8000,
    [string]$ElanBin = "C:\Users\davea\.elan\bin"
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$EffectiveElanBin = if ($env:MATHMIND_ELAN_BIN) { $env:MATHMIND_ELAN_BIN } else { $ElanBin }

if (Test-Path -LiteralPath $EffectiveElanBin) {
    $pathParts = $env:PATH -split ";"
    if ($pathParts -notcontains $EffectiveElanBin) {
        $env:PATH = "$EffectiveElanBin;$env:PATH"
    }
}

Push-Location -LiteralPath $RepoRoot
try {
    Write-Host "Starting MathMind REST API on http://$HostAddress`:$Port ..." -ForegroundColor Cyan
    uv run mathmind-api --host $HostAddress --port $Port
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}
finally {
    Pop-Location
}
