<#
.SYNOPSIS
    Non-destructive helper outlining and optionally staging MathMind milestone-by-milestone atomic commits.
.DESCRIPTION
    Displays the ordered atomic commit plan for MathMind milestones (M1 through M9).
    By default (-DryRun $true), only prints the commit plan and matching files without modifying Git state.
    When invoked with -StageMilestone <ID> -DryRun:$false, runs `git add --` ONLY for files belonging to
    that milestone that exist in the workspace, and prints the suggested `git commit` command.
    Never executes `git commit`, `git push`, `git reset`, or any destructive git command automatically.
#>
[CmdletBinding()]
param(
    [ValidateSet("ALL", "M1", "M2", "M3", "M4", "M5", "M6", "M7a", "M7b", "M7c", "M8", "M9")]
    [string]$StageMilestone = "ALL",
    [bool]$DryRun = $true
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot

$CommitPlan = @(
    @{
        Milestone = "M1"
        Message   = "feat(core): establish foundation, sandbox, SQLite knowledge store, and Lean 4 verifier"
        Paths     = @(
            ".gitignore", ".python-version", ".env.example", "pyproject.toml", "uv.lock",
            "backend/mathmind/__init__.py", "backend/mathmind/core",
            "backend/mathmind/knowledge", "backend/mathmind/verification",
            "backend/mathmind/engines/__init__.py", "lean_workspace"
        )
    },
    @{
        Milestone = "M2"
        Message   = "feat(engines): implement Modules A-D (structure, representation, invariant, analogy)"
        Paths     = @(
            "backend/mathmind/engines/structure.py",
            "backend/mathmind/engines/representation.py",
            "backend/mathmind/engines/invariant.py",
            "backend/mathmind/engines/analogy.py"
        )
    },
    @{
        Milestone = "M3"
        Message   = "feat(engines): implement Modules E-H (recursion, counterexample, abstraction, experiment)"
        Paths     = @(
            "backend/mathmind/engines/recursion.py",
            "backend/mathmind/engines/counterexample.py",
            "backend/mathmind/engines/abstraction.py",
            "backend/mathmind/engines/experiment.py"
        )
    },
    @{
        Milestone = "M4"
        Message   = "feat(orchestrator): add 11 reasoning operators, UCB1 learning layer, and adaptive orchestrator"
        Paths     = @(
            "backend/mathmind/operators",
            "backend/mathmind/orchestrator"
        )
    },
    @{
        Milestone = "M5"
        Message   = "feat(interfaces): expose FastAPI REST API, MCP 2.3.0 server, and agent integration examples"
        Paths     = @(
            "backend/mathmind/api",
            "backend/mathmind/mcp",
            "examples"
        )
    },
    @{
        Milestone = "M6"
        Message   = "feat(frontend): build 10-view React/TypeScript web application and Vitest suite"
        Paths     = @(
            "frontend"
        )
    },
    @{
        Milestone = "M7a"
        Message   = "feat(benchmarks): add non-leaking datasets, A/B/C agents, ablations, and benchmark runner"
        Paths     = @(
            "benchmarks"
        )
    },
    @{
        Milestone = "M7b"
        Message   = "feat(demos): add five live end-to-end demonstrations and lazy DemoRegistry"
        Paths     = @(
            "demos"
        )
    },
    @{
        Milestone = "M7c"
        Message   = "docs(ci,scripts): add GitHub Actions CI, PowerShell dev/clean-room scripts, references, and docs"
        Paths     = @(
            ".github", "scripts", "docs",
            "README.md", "ARCHITECTURE.md", "INSTALLATION.md", "DEVELOPMENT.md",
            "API_REFERENCE.md", "MCP_INTEGRATION.md", "MATHEMATICAL_METHODS.md",
            "SECURITY.md", "CONTRIBUTING.md", "LIMITATIONS.md", "BENCHMARKS.md"
        )
    },
    @{
        Milestone = "M8"
        Message   = "test(suite): add comprehensive unit, math, integration, API, MCP, E2E, and regression tests"
        Paths     = @(
            "tests"
        )
    },
    @{
        Milestone = "M9"
        Message   = "docs(release): finalize measured benchmark report, review ledger, and FINAL_REPORT.md"
        Paths     = @(
            "BENCHMARKS.md", "FINAL_REPORT.md",
            "docs/ISSUE_LEDGER.md", "docs/DEVELOPMENT_LOG.md"
        )
    }
)

Push-Location -LiteralPath $RepoRoot
try {
    Write-Host "=== MathMind Atomic Milestone Commit Plan ===" -ForegroundColor Cyan
    foreach ($entry in $CommitPlan) {
        if ($StageMilestone -ne "ALL" -and $entry.Milestone -ne $StageMilestone) {
            continue
        }

        $existing = @()
        foreach ($p in $entry.Paths) {
            if (Test-Path -LiteralPath (Join-Path $RepoRoot $p)) {
                $existing += $p
            }
        }

        Write-Host ""
        Write-Host "[$($entry.Milestone)] $($entry.Message)" -ForegroundColor Yellow
        Write-Host "  Paths ($($existing.Count)/$($entry.Paths.Count) present): $($existing -join ', ')"

        if (-not $DryRun -and $StageMilestone -ne "ALL") {
            if ($existing.Count -eq 0) {
                Write-Warning "No paths present to stage for $($entry.Milestone)."
            }
            else {
                git add -- @existing
                if ($LASTEXITCODE -ne 0) {
                    throw "git add failed for $($entry.Milestone)"
                }
                Write-Host "  Staged files for $($entry.Milestone). Suggested commit command:" -ForegroundColor Green
                Write-Host "    git commit -m `"$($entry.Message)`"" -ForegroundColor Green
            }
        }
        else {
            Write-Host "  Suggested commands:" -ForegroundColor DarkGray
            if ($existing.Count -gt 0) {
                Write-Host "    git add -- $($existing -join ' ')" -ForegroundColor DarkGray
                Write-Host "    git commit -m `"$($entry.Message)`"" -ForegroundColor DarkGray
            }
        }
    }

    if ($DryRun) {
        Write-Host ""
        Write-Host "DryRun=true: no git index or repository state was modified." -ForegroundColor Cyan
        Write-Host "To stage a single milestone non-destructively: .\scripts\atomic_commits.ps1 -StageMilestone M1 -DryRun:`$false" -ForegroundColor Cyan
    }
}
finally {
    Pop-Location
}
