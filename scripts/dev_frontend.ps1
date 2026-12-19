<#
.SYNOPSIS
    Starts the MathMind React + Vite development server in frontend/ (PowerShell 5.1 compatible).
#>
[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$FrontendDir = Join-Path $RepoRoot "frontend"

if (-not (Test-Path -LiteralPath $FrontendDir)) {
    throw "Frontend directory not found at $FrontendDir"
}

Push-Location -LiteralPath $FrontendDir
try {
    Write-Host "Starting MathMind Frontend dev server (http://127.0.0.1:5173) ..." -ForegroundColor Cyan
    npm run dev
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}
finally {
    Pop-Location
}
