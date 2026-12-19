# Contributing to MathMind

Thank you for contributing to **MathMind**! To preserve mathematical rigor, sandbox safety, and cross-layer contract integrity, please follow these standards.

---

## 1. Non-Negotiable Engineering Rules

1. **No LLM Wrappers in Core Engines**: `backend/mathmind/engines/**`, `operators/**`, and `orchestrator/**` must remain pure, deterministic, reproducible computational algorithms.
2. **Strict Epistemic Anti-Conflation**: Never store or promote `CANDIDATE`, `EXPERIMENTAL`, `INCONCLUSIVE`, or `REFUTED` results into `VERIFIED_KNOWLEDGE`. `VERIFIED` requires all 4 stages of `backend/mathmind/verification/lean_backend.py` to pass.
3. **Never Bypass Level 1 or Level 2 Sandboxes**: All expression parsing must go through `parse_safe_expression` / `parse_safe_equation`, and all untrusted numerical predicates must execute via `run_sandboxed_predicate`.
4. **Preserve Frozen DTO Contracts**: Changes to `backend/mathmind/core/schemas.py` or `enums.py` must be synchronized across `backend/mathmind/api/**`, `backend/mathmind/mcp/server.py`, and `frontend/src/types/mathmind.ts` + `frontend/src/api/client.ts`.
5. **Never Fabricate Telemetry or Metrics**: `LearningLayer`, `BENCHMARKS.md`, `docs/ISSUE_LEDGER.md`, and `FINAL_REPORT.md` must reflect real measured executions only.

---

## 2. Development & Verification Checklist

Before proposing or committing changes:

```powershell
# 1. Lint Python code
uv run ruff check backend tests benchmarks demos examples

# 2. Run full backend test suite
uv run pytest tests/ -v --tb=short

# 3. Verify Lean 4 workspace
$env:PATH = "C:\Users\davea\.elan\bin;" + $env:PATH
Push-Location lean_workspace; lake build; Pop-Location

# 4. Run frontend typecheck, Vitest, and production build
Push-Location frontend; npm run typecheck; npm test -- --run; npm run build; Pop-Location

# 5. Run live demos & clean-room verification
uv run python demos/run_all_demos.py
powershell -ExecutionPolicy Bypass -File scripts/clean_room_verify.ps1
```

---

## 3. Atomic Milestone Commits & Issue Ledger

- Log newly discovered bugs or architectural findings in `docs/ISSUE_LEDGER.md` with severity, component, reproduction, and resolution.
- Record significant engineering changes in `docs/DEVELOPMENT_LOG.md`.
- Stage logical commits cleanly using `scripts/atomic_commits.ps1` (dry-run by default).
