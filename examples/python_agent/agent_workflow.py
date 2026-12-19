"""End-to-end Python agent workflow calling MathMind via REST (httpx / FastAPI TestClient)."""

from __future__ import annotations

import argparse
import json
import tempfile
from contextlib import AbstractContextManager
from pathlib import Path
from typing import Any

import httpx
from fastapi.testclient import TestClient

from mathmind.api.app import create_app


def _make_client(base_url: str | None) -> AbstractContextManager[httpx.Client]:
    if base_url:
        return httpx.Client(base_url=base_url.rstrip("/"), timeout=30.0)

    tmp_dir = tempfile.TemporaryDirectory(prefix="mathmind_agent_demo_")
    db_path = Path(tmp_dir.name) / "agent_demo.db"
    app = create_app(db_path=db_path, execution_mode="in_process")
    tc = TestClient(app)

    class _ManagedTestClient(AbstractContextManager[httpx.Client]):
        def __enter__(self) -> httpx.Client:
            return tc.__enter__()

        def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
            try:
                tc.__exit__(exc_type, exc, tb)
            finally:
                tmp_dir.cleanup()

    return _ManagedTestClient()


def run_workflow(base_url: str | None = None) -> dict[str, Any]:
    """Execute structure -> invariant -> counterexample -> Lean verify -> knowledge store."""
    with _make_client(base_url) as client:
        # 1. Health probe
        health_resp = client.get("/api/v1/health")
        health_resp.raise_for_status()
        health = health_resp.json()
        print("1. Health:", json.dumps(health))

        # 2. Structure analysis
        struct_resp = client.post(
            "/api/v1/operators/analyze_structure",
            json={
                "input": {
                    "expression": "(x + y)^2",
                    "domain": "expression",
                    "compare_with": "x^2 + 2*x*y + y^2",
                }
            },
        )
        struct_resp.raise_for_status()
        struct_out = struct_resp.json()
        print("2. Structure status:", struct_out["verification_status"])

        # 3. Invariant discovery on conservation system
        inv_resp = client.post(
            "/api/v1/operators/discover_invariants",
            json={
                "input": {
                    "system_type": "transition",
                    "transitions": {"x": "x + 1", "y": "y - 1"},
                    "initial_state": {"x": 2, "y": 5},
                    "max_degree": 2,
                }
            },
        )
        inv_resp.raise_for_status()
        inv_out = inv_resp.json()
        top_invariant = inv_out["candidates"][0]["expression"] if inv_out["candidates"] else "none"
        print("3. Top invariant:", top_invariant, "| status:", inv_out["verification_status"])

        # 4. Attack a false conjecture to obtain minimal counterexample
        atk_resp = client.post(
            "/api/v1/operators/attack_conjecture",
            json={
                "input": {
                    "conjecture": "x^2 > x",
                    "domain": "integers",
                    "search_bound": 10,
                }
            },
        )
        atk_resp.raise_for_status()
        atk_out = atk_resp.json()
        print("4. Attack conjecture status:", atk_out["verification_status"])

        # 5. Formal Lean 4 verification
        lean_source = (
            "theorem nat_add_comm_demo (a b : Nat) : a + b = b + a := by\n"
            "  exact Nat.add_comm a b\n"
        )
        verify_resp = client.post(
            "/api/v1/verify/lean",
            json={
                "lean_source": lean_source,
                "theorem_name": "nat_add_comm_demo",
                "expected_statement": "forall (a b : Nat), a + b = b + a",
            },
        )
        verify_resp.raise_for_status()
        artifact = verify_resp.json()
        print(
            "5. Lean 4 verification:",
            f"verified={artifact['verified']}, statement_matched={artifact['statement_matched']}",
        )

        # 6. Anti-conflation check: attempting VERIFIED_KNOWLEDGE without artifact MUST fail (422)
        bad_store = client.post(
            "/api/v1/knowledge",
            json={
                "title": "Unverified Guess",
                "domain": "algebra",
                "tier": "VERIFIED_KNOWLEDGE",
                "verification_status": "CANDIDATE",
                "statement_text": "x + y = const",
                "reproducibility": inv_out["reproducibility"],
            },
        )
        assert bad_store.status_code == 422, f"Expected 422, got {bad_store.status_code}"
        print("6a. Anti-conflation guard rejected unverified promotion (HTTP 422).")

        # 6b. Store verified theorem (or candidate fallback if Lean binary unavailable)
        if artifact["verified"]:
            tier = "VERIFIED_KNOWLEDGE"
            status = "VERIFIED"
            art_id = artifact["id"]
        else:
            tier = "CANDIDATE_KNOWLEDGE"
            status = "CANDIDATE"
            art_id = None

        store_resp = client.post(
            "/api/v1/knowledge",
            json={
                "title": "Nat Addition Commutativity",
                "domain": "number_theory",
                "tier": tier,
                "verification_status": status,
                "statement_text": "forall (a b : Nat), a + b = b + a",
                "canonical_form": "a + b = b + a",
                "payload": {"lean_source": lean_source, "theorem_name": "nat_add_comm_demo"},
                "reproducibility": inv_out["reproducibility"],
                "verification_artifact_id": art_id,
            },
        )
        store_resp.raise_for_status()
        stored_item = store_resp.json()
        print("6b. Stored knowledge item:", stored_item["id"], "in tier", stored_item["tier"])

        # 7. Hybrid knowledge search
        search_resp = client.post(
            "/api/v1/knowledge/search",
            json={"query": "a + b = b + a", "limit": 5},
        )
        search_resp.raise_for_status()
        search_data = search_resp.json()
        print("7. Knowledge search hits:", search_data["total"])

        return {
            "health": health,
            "invariant": top_invariant,
            "attack_status": atk_out["verification_status"],
            "lean_verified": artifact["verified"],
            "stored_id": stored_item["id"],
            "stored_tier": stored_item["tier"],
            "search_total": search_data["total"],
        }


def main(argv: list[str] | None = None) -> None:
    parser = argparse.ArgumentParser(description="Run MathMind Python agent REST workflow.")
    parser.add_argument(
        "--base-url",
        default=None,
        help="Optional live MathMind REST base URL (e.g. http://127.0.0.1:8000). Defaults to embedded TestClient.",
    )
    args = parser.parse_args(argv)
    summary = run_workflow(args.base_url)
    print("Workflow summary:", json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
