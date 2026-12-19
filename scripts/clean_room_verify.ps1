<#
.SYNOPSIS
    Clean-room end-to-end verification script for MathMind (PowerShell 5.1 compatible).
.DESCRIPTION
    Validates MathMind from a fresh temporary SQLite database without polluting the repository:
      1. Syncs Python dependencies (`uv sync --dev`)
      2. Builds standalone Lean 4 workspace (`lean_workspace` via `lake build`)
      3. Installs, typechecks, tests, and builds the React/TypeScript frontend (`frontend/`)
      4. Starts the real FastAPI backend on a free ephemeral loopback port
      5. Probes `/api/v1/health`, lists all 11 operators, and invokes operators
      6. Verifies strict epistemic anti-conflation (HTTP 422 TIER_PROMOTION_ERROR)
      7. Verifies Lean 4 formal verification (valid theorem passes; `sorry` rejected)
      8. Executes all 5 live demos (`demos/run_all_demos.py`)
      9. Executes the benchmark runner (`benchmarks.runner`) into a temp JSON file
     10. Connects via MCP 2.3.0 `stdio` client (`ClientSession`) and invokes tools/resources
     11. Tears down the backend process and removes all temporary directories cleanly
#>
[CmdletBinding()]
param(
    [switch]$SkipNpmCi,
    [string]$ElanBin = "C:\Users\davea\.elan\bin"
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$TempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("mathmind_cleanroom_" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TempRoot -Force | Out-Null

$OrigPath = $env:PATH
$OrigDbPath = $env:MATHMIND_DB_PATH
$OrigExecMode = $env:MATHMIND_EXECUTION_MODE
$BackendProc = $null

function Assert-Step {
    param(
        [bool]$Condition,
        [string]$Message
    )
    if (-not $Condition) {
        throw "Verification assertion failed: $Message"
    }
}

function Invoke-CheckedCommand {
    param(
        [string]$Label,
        [scriptblock]$Action
    )
    Write-Host ""
    Write-Host "==> $Label" -ForegroundColor Cyan
    & $Action
    if ($LASTEXITCODE -ne 0) {
        throw "$Label failed with exit code $LASTEXITCODE"
    }
}

function Get-FreeTcpPort {
    $listener = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $port = ($listener.LocalEndpoint).Port
    $listener.Stop()
    return $port
}

Push-Location -LiteralPath $RepoRoot
try {
    # Ensure Elan / Lean 4 is on PATH when present
    $EffectiveElan = if ($env:MATHMIND_ELAN_BIN) { $env:MATHMIND_ELAN_BIN } else { $ElanBin }
    if (Test-Path -LiteralPath $EffectiveElan) {
        $pathParts = $env:PATH -split ";"
        if ($pathParts -notcontains $EffectiveElan) {
            $env:PATH = "$EffectiveElan;$env:PATH"
        }
    }

    $CleanDbPath = Join-Path $TempRoot "cleanroom_mathmind.db"
    $env:MATHMIND_DB_PATH = $CleanDbPath
    $env:MATHMIND_EXECUTION_MODE = "subprocess"

    Write-Host "Clean-room temp directory: $TempRoot" -ForegroundColor DarkGray
    Write-Host "Isolated MATHMIND_DB_PATH: $CleanDbPath" -ForegroundColor DarkGray

    # 1. Python environment
    Invoke-CheckedCommand "1. Sync Python environment (uv sync --dev)" {
        uv sync --dev
    }

    # 2. Lean 4 standalone check
    $LeanWs = Join-Path $RepoRoot "lean_workspace"
    Invoke-CheckedCommand "2. Build Lean 4 workspace (lake build)" {
        Push-Location -LiteralPath $LeanWs
        try {
            lake build
        }
        finally {
            Pop-Location
        }
    }

    # 3. Frontend install, typecheck, tests, and build
    $FrontendDir = Join-Path $RepoRoot "frontend"
    Invoke-CheckedCommand "3. Frontend typecheck, Vitest, and production build" {
        Push-Location -LiteralPath $FrontendDir
        try {
            if (-not $SkipNpmCi) {
                npm ci
                if ($LASTEXITCODE -ne 0) { return }
            }
            npm run typecheck
            if ($LASTEXITCODE -ne 0) { return }
            npm test -- --run
            if ($LASTEXITCODE -ne 0) { return }
            npm run build
        }
        finally {
            Pop-Location
        }
    }

    # 4. Start backend API on ephemeral free port
    $Port = Get-FreeTcpPort
    $BaseUrl = "http://127.0.0.1:$Port"
    $ApiStdout = Join-Path $TempRoot "api_stdout.log"
    $ApiStderr = Join-Path $TempRoot "api_stderr.log"

    Write-Host ""
    Write-Host "==> 4. Starting MathMind REST API on $BaseUrl" -ForegroundColor Cyan
    $BackendProc = Start-Process -FilePath "uv" `
        -ArgumentList @("run", "mathmind-api", "--host", "127.0.0.1", "--port", "$Port") `
        -WorkingDirectory $RepoRoot `
        -RedirectStandardOutput $ApiStdout `
        -RedirectStandardError $ApiStderr `
        -PassThru `
        -NoNewWindow

    # 5. Poll health endpoint
    $Health = $null
    $Deadline = (Get-Date).AddSeconds(35)
    while ((Get-Date) -lt $Deadline) {
        if ($BackendProc.HasExited) {
            $errText = if (Test-Path $ApiStderr) { Get-Content $ApiStderr -Raw } else { "" }
            throw "Backend process exited prematurely ($($BackendProc.ExitCode)): $errText"
        }
        try {
            $Health = Invoke-RestMethod -Uri "$BaseUrl/api/v1/health" -Method Get -TimeoutSec 3
            if ($Health.status -eq "ok") {
                break
            }
        }
        catch {
            Start-Sleep -Milliseconds 500
        }
    }

    Assert-Step ($null -ne $Health -and $Health.status -eq "ok") "Health check did not become ready"
    Assert-Step ($Health.db_ok -eq $true) "Database probe failed"
    Assert-Step ($Health.sandbox_ok -eq $true) "Sandbox probe failed"
    Write-Host "    Health OK (lean_available=$($Health.lean_available), mathlib_available=$($Health.mathlib_available))" -ForegroundColor Green

    # 6. List and invoke reasoning operators
    Write-Host ""
    Write-Host "==> 5. Probing operators and executing reasoning tasks" -ForegroundColor Cyan
    $OpsResp = Invoke-RestMethod -Uri "$BaseUrl/api/v1/operators" -Method Get
    Assert-Step ($OpsResp.operators.Count -eq 11) "Expected 11 operators, got $($OpsResp.operators.Count)"

    $AnalyzeBody = @{
        input = @{
            expression = "(x + y)^2 - (x^2 + 2*x*y + y^2)"
            domain = "expression"
        }
        async_mode = $false
        seed = 20261215
    } | ConvertTo-Json -Depth 6
    $AnalyzeOut = Invoke-RestMethod -Uri "$BaseUrl/api/v1/operators/analyze_structure" -Method Post -ContentType "application/json" -Body $AnalyzeBody
    Assert-Step ($AnalyzeOut.operator_name -eq "analyze_structure") "Unexpected analyze_structure output"

    $InvBody = @{
        input = @{
            system_type = "transition"
            transitions = @{ x = "x + 2"; y = "y - 2" }
            initial_state = @{ x = 1; y = 9 }
            max_degree = 2
        }
        async_mode = $false
        seed = 20261215
    } | ConvertTo-Json -Depth 6
    $InvOut = Invoke-RestMethod -Uri "$BaseUrl/api/v1/operators/discover_invariants" -Method Post -ContentType "application/json" -Body $InvBody
    Assert-Step ($InvOut.candidates.Count -ge 1) "Expected invariant candidates"
    Assert-Step ($InvOut.verification_status -ne "VERIFIED") "Invariant discovery must not self-promote to VERIFIED"

    $AtkBody = @{
        input = @{
            conjecture = "n^2 - n + 41 is prime"
            domain = "naturals"
            search_bound = 45
            trials = 100
        }
        async_mode = $false
        seed = 20261215
    } | ConvertTo-Json -Depth 6
    $AtkOut = Invoke-RestMethod -Uri "$BaseUrl/api/v1/operators/attack_conjecture" -Method Post -ContentType "application/json" -Body $AtkBody
    Assert-Step ($AtkOut.verification_status -eq "REFUTED") "Expected Euler polynomial conjecture to be REFUTED"
    Write-Host "    Operators verified (11 listed, invariant discovered, false conjecture REFUTED)." -ForegroundColor Green

    # 7. Anti-conflation HTTP 422 check
    Write-Host ""
    Write-Host "==> 6. Verifying strict anti-conflation (HTTP 422 TIER_PROMOTION_ERROR)" -ForegroundColor Cyan
    $BadKnowledgeBody = @{
        title = "Unverified Conjecture Promotion Test"
        domain = "algebra"
        tier = "VERIFIED_KNOWLEDGE"
        verification_status = "CANDIDATE"
        statement_text = "x + y = 10"
        reproducibility = $AnalyzeOut.reproducibility
    } | ConvertTo-Json -Depth 10

    $Got422 = $false
    try {
        $null = Invoke-RestMethod -Uri "$BaseUrl/api/v1/knowledge" -Method Post -ContentType "application/json" -Body $BadKnowledgeBody
    }
    catch {
        $resp = $_.Exception.Response
        if ($null -ne $resp -and [int]$resp.StatusCode -eq 422) {
            $errPayload = if ($_.ErrorDetails) { $_.ErrorDetails.Message } else { "" }
            if ([string]::IsNullOrWhiteSpace($errPayload)) {
                $stream = $resp.GetResponseStream()
                if ($null -ne $stream) {
                    $reader = New-Object System.IO.StreamReader($stream)
                    try {
                        $errPayload = $reader.ReadToEnd()
                    }
                    finally {
                        $reader.Dispose()
                    }
                }
            }
            if ($errPayload -match "TIER_PROMOTION_ERROR") {
                $Got422 = $true
            }
        }
    }
    Assert-Step $Got422 "Expected HTTP 422 TIER_PROMOTION_ERROR when storing CANDIDATE in VERIFIED_KNOWLEDGE"
    Write-Host "    Anti-conflation HTTP 422 verified." -ForegroundColor Green

    # 8. Lean 4 verification check
    if ($Health.lean_available) {
        Write-Host ""
        Write-Host "==> 7. Verifying Lean 4 4-stage verification backend" -ForegroundColor Cyan
        $ValidLeanBody = @{
            lean_source = "theorem cleanroom_mul_one (n : Nat) : n * 1 = n := by`n  exact Nat.mul_one n`n"
            theorem_name = "cleanroom_mul_one"
            expected_statement = "forall (n : Nat), n * 1 = n"
            timeout_s = 30.0
        } | ConvertTo-Json -Depth 4
        $ValidLean = Invoke-RestMethod -Uri "$BaseUrl/api/v1/verify/lean" -Method Post -ContentType "application/json" -Body $ValidLeanBody
        Assert-Step ($ValidLean.verified -eq $true) "Valid Lean 4 theorem failed verification"
        Assert-Step ($ValidLean.has_sorry -eq $false) "Valid Lean 4 theorem unexpectedly flagged has_sorry"

        $SorryLeanBody = @{
            lean_source = "theorem cleanroom_bad (n : Nat) : n + 1 = n := by`n  sorry`n"
            theorem_name = "cleanroom_bad"
            expected_statement = "forall (n : Nat), n + 1 = n"
            timeout_s = 30.0
        } | ConvertTo-Json -Depth 4
        $SorryLean = Invoke-RestMethod -Uri "$BaseUrl/api/v1/verify/lean" -Method Post -ContentType "application/json" -Body $SorryLeanBody
        Assert-Step ($SorryLean.verified -eq $false) "Lean proof containing sorry must be rejected"
        Assert-Step ($SorryLean.has_sorry -eq $true) "Lean proof containing sorry must report has_sorry=true"
        Write-Host "    Lean 4 kernel verification & sorry rejection verified." -ForegroundColor Green
    }
    else {
        Write-Warning "Lean 4 not available on host; skipping live Lean 4 API verification check."
    }

    # 9. Live 5 demos
    Invoke-CheckedCommand "8. Running all 5 live demos (demos/run_all_demos.py)" {
        uv run python demos/run_all_demos.py
    }

    # 10. Benchmark runner into temp output
    $TempBenchOutput = Join-Path $TempRoot "cleanroom_benchmark_report.json"
    Invoke-CheckedCommand "9. Running benchmark suite into temp output" {
        uv run python -m benchmarks.runner --output $TempBenchOutput --include-ablations
    }
    Assert-Step (Test-Path -LiteralPath $TempBenchOutput) "Benchmark report JSON was not written to $TempBenchOutput"

    # 11. MCP stdio client verification
    $McpDbPath = Join-Path $TempRoot "mcp_cleanroom.db"
    $McpScriptPath = Join-Path $TempRoot "verify_mcp_cleanroom.py"
    @"
import asyncio
import json
import sys
from pathlib import Path
from mcp import ClientSession
from mcp.client.stdio import StdioServerParameters, stdio_client

async def main() -> None:
    params = StdioServerParameters(
        command=sys.executable,
        args=[
            "-m", "mathmind.mcp.server",
            "--transport", "stdio",
            "--db-path", sys.argv[1],
            "--execution-mode", "in_process",
        ],
        cwd=sys.argv[2],
        env={"MATHMIND_LOG_LEVEL": "WARNING"},
    )
    async with stdio_client(params) as (r, w):
        async with ClientSession(r, w) as session:
            init_res = await session.initialize()
            assert init_res.server_info and init_res.server_info.name == "mathmind"
            tools = await session.list_tools()
            assert len(tools.tools) == 18, f"Expected 18 MCP tools, got {len(tools.tools)}"
            resources = await session.list_resources()
            uris = {str(res.uri) for res in resources.resources}
            assert "mathmind://operators/catalog" in uris
            assert "mathmind://knowledge/tiers" in uris
            op_res = await session.call_tool("analyze_structure", {"expression": "x^2 - 1", "domain": "expression"})
            assert not op_res.is_error, op_res.content
            payload = json.loads(op_res.content[0].text)
            assert payload["operator_name"] == "analyze_structure"
            print("MCP clean-room verification passed:", len(tools.tools), "tools")

asyncio.run(main())
"@ | Set-Content -LiteralPath $McpScriptPath -Encoding UTF8

    Invoke-CheckedCommand "10. Verifying MCP 2.3.0 stdio client session" {
        uv run python $McpScriptPath $McpDbPath $RepoRoot
    }

    Write-Host ""
    Write-Host "ALL CLEAN-ROOM VERIFICATION CHECKS PASSED!" -ForegroundColor Green
}
finally {
    if ($null -ne $BackendProc -and -not $BackendProc.HasExited) {
        Write-Host "Stopping backend API process (PID $($BackendProc.Id))..." -ForegroundColor DarkGray
        try {
            Stop-Process -Id $BackendProc.Id -Force -ErrorAction SilentlyContinue
            $BackendProc.WaitForExit(3000) | Out-Null
        }
        catch {
            # Ignore cleanup errors
        }
    }

    $env:PATH = $OrigPath
    if ($null -eq $OrigDbPath) { Remove-Item Env:MATHMIND_DB_PATH -ErrorAction SilentlyContinue } else { $env:MATHMIND_DB_PATH = $OrigDbPath }
    if ($null -eq $OrigExecMode) { Remove-Item Env:MATHMIND_EXECUTION_MODE -ErrorAction SilentlyContinue } else { $env:MATHMIND_EXECUTION_MODE = $OrigExecMode }

    if (Test-Path -LiteralPath $TempRoot) {
        Remove-Item -LiteralPath $TempRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
    Pop-Location
}
