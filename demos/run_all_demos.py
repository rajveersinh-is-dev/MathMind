"""Run all 5 live MathMind demonstrations sequentially and verify success."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

from mathmind.core.schemas import DemoRunResultDTO


def _ensure_repo_root_on_path() -> None:
    repo_root = str(Path(__file__).resolve().parent.parent)
    if repo_root not in sys.path:
        sys.path.insert(0, repo_root)


def run_all_demos() -> list[DemoRunResultDTO]:
    """Execute all 5 registered live demos sequentially and return their DTO results."""
    _ensure_repo_root_on_path()
    from demos.registry import get_demo_registry

    registry = get_demo_registry()
    results: list[DemoRunResultDTO] = []
    for descriptor in registry.list_demos():
        result = registry.run_demo(descriptor.demo_id)
        results.append(result)
    return results


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Execute all 5 live MathMind demonstrations sequentially."
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Emit full machine-readable JSON output for all demos.",
    )
    args = parser.parse_args(argv)

    results = run_all_demos()

    if args.json:
        print(json.dumps([r.model_dump(mode="json") for r in results], indent=2))
    else:
        print("=" * 72)
        print(f"MathMind Live Demonstrations ({len(results)} total)")
        print("=" * 72)
        for idx, res in enumerate(results, start=1):
            print(
                f"{idx}. [{res.demo_id}] {res.title}\n"
                f"   success={res.success} | status={res.verification_status.value} | "
                f"duration={res.duration_ms:.1f} ms | artifacts={len(res.artifacts)}\n"
                f"   summary: {res.summary}"
            )
        print("=" * 72)

    for res in results:
        assert res.success, f"Demo {res.demo_id} failed: {res.summary}"

    if not args.json:
        total_ms = sum(r.duration_ms for r in results)
        print(f"ALL {len(results)} DEMOS PASSED (total {total_ms:.1f} ms).")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except AssertionError as exc:
        print(f"DEMO VERIFICATION FAILED: {exc}", file=sys.stderr)
        sys.exit(1)
