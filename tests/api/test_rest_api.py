"""REST API contract and integration tests for MathMind FastAPI endpoints."""

from __future__ import annotations

import time
from pathlib import Path

from fastapi.testclient import TestClient

from mathmind.api.app import create_app
from mathmind.core.registries import ServiceRegistry
from mathmind.core.reproducibility import resolve_lean_executable


def test_health_metrics_and_operators_catalog(api_client: TestClient) -> None:
    r_root = api_client.get("/health")
    assert r_root.status_code == 200
    assert r_root.json()["status"] == "ok"
    assert r_root.json()["db_ok"] is True
    assert r_root.json()["sandbox_ok"] is True

    r_v1 = api_client.get("/api/v1/health")
    assert r_v1.status_code == 200
    assert r_v1.json()["db_ok"] is True

    r_ops = api_client.get("/api/v1/operators")
    assert r_ops.status_code == 200
    ops = r_ops.json()["operators"]
    assert len(ops) == 11
    op_names = {op["name"] for op in ops}
    assert {"analyze_structure", "generate_intermediate_lemmas", "rank_reasoning_paths"} <= op_names

    r_metrics = api_client.get("/api/v1/metrics")
    assert r_metrics.status_code == 200
    metrics = r_metrics.json()
    assert "knowledge_counts_by_tier" in metrics
    assert "job_counts_by_status" in metrics
    assert metrics["total_operator_executions"] >= 0


def test_operators_sync_async_polling_and_cancellation(
    api_client: TestClient,
    subprocess_api_client: TestClient,
) -> None:
    # Sync invocation -> 200
    sync_resp = api_client.post(
        "/api/v1/operators/analyze_structure",
        json={"input": {"expression": "(x + y)^2", "domain": "expression"}, "async_mode": False},
    )
    assert sync_resp.status_code == 200
    assert sync_resp.json()["operator_name"] == "analyze_structure"

    # Invalid input schema -> 422
    bad_resp = api_client.post(
        "/api/v1/operators/discover_invariants",
        json={"input": {"system_type": "invalid_type"}},
    )
    assert bad_resp.status_code == 422

    # Async invocation -> 202 + poll until COMPLETED
    async_resp = api_client.post(
        "/api/v1/operators/attack_conjecture",
        json={
            "input": {"conjecture": "n^2 + n + 41 is prime", "domain": "naturals", "search_bound": 42},
            "async_mode": True,
        },
    )
    assert async_resp.status_code == 202
    sub = async_resp.json()
    assert sub["status"] == "PENDING"
    job_id = sub["job_id"]

    final_job = None
    for _ in range(40):
        poll = api_client.get(sub["poll_url"])
        assert poll.status_code == 200
        final_job = poll.json()
        if final_job["status"] in ("COMPLETED", "FAILED", "CANCELLED"):
            break
        time.sleep(0.05)

    assert final_job is not None
    assert final_job["status"] == "COMPLETED"
    assert final_job["result"]["verification_status"] == "REFUTED"

    # List jobs includes the completed job
    jobs_list = api_client.get("/api/v1/jobs")
    assert jobs_list.status_code == 200
    assert any(j["job_id"] == job_id for j in jobs_list.json())

    # Cancellation test on subprocess worker
    cancel_submit = subprocess_api_client.post(
        "/api/v1/operators/experiment",
        json={
            "input": {
                "experiment_type": "bounded_exhaustive",
                "expression": "x^2 + y^2",
                "parameters": {
                    "x": {"min": 1, "max": 100, "step": 1, "type": "int"},
                    "y": {"min": 1, "max": 100, "step": 1, "type": "int"},
                },
                "trials": 5000,
            },
            "async_mode": True,
        },
    )
    assert cancel_submit.status_code == 202
    c_job_id = cancel_submit.json()["job_id"]
    cancel_res = subprocess_api_client.post(f"/api/v1/jobs/{c_job_id}/cancel")
    assert cancel_res.status_code == 200
    assert cancel_res.json()["status"] == "CANCELLED"


def test_orchestrator_and_learning_telemetry(api_client: TestClient) -> None:
    resp = api_client.post(
        "/api/v1/orchestrate",
        json={
            "problem": {"expression": "(a + b)^2 - (a^2 + 2*a*b + b^2)", "domain": "expression"},
            "goal": "Analyze and simplify polynomial identity",
            "max_steps": 2,
            "async_mode": False,
        },
    )
    assert resp.status_code == 200
    data = resp.json()
    assert len(data["steps"]) >= 1
    assert data["steps"][0]["rationale_breakdown"]
    assert data["final_verification_status"] != "VERIFIED"

    tel = api_client.get("/api/v1/orchestrator/learning")
    assert tel.status_code == 200
    assert tel.json()["total_executions"] >= len(data["steps"])


def test_knowledge_crud_422_409_search_dag_export_and_import(
    api_client: TestClient,
    tmp_path: Path,
) -> None:
    op_out = api_client.post(
        "/api/v1/operators/analyze_structure",
        json={"input": {"expression": "a + b", "domain": "expression"}},
    ).json()
    repro = op_out["reproducibility"]

    # 422 TIER_PROMOTION_ERROR when trying to store CANDIDATE in VERIFIED_KNOWLEDGE
    r_422 = api_client.post(
        "/api/v1/knowledge",
        json={
            "title": "Bad Promotion",
            "domain": "algebra",
            "tier": "VERIFIED_KNOWLEDGE",
            "verification_status": "CANDIDATE",
            "statement_text": "a + b = b + a",
            "reproducibility": repro,
        },
    )
    assert r_422.status_code == 422
    assert r_422.json()["error_code"] == "TIER_PROMOTION_ERROR"

    # 201 Create candidate item
    r_create = api_client.post(
        "/api/v1/knowledge",
        json={
            "title": "Commutativity of Addition",
            "domain": "algebra",
            "tier": "CANDIDATE_KNOWLEDGE",
            "verification_status": "CANDIDATE",
            "statement_text": "a + b = b + a",
            "canonical_form": "a + b = b + a",
            "reproducibility": repro,
            "on_duplicate": "error",
        },
    )
    assert r_create.status_code == 201
    item1 = r_create.json()

    # 409 DUPLICATE_KNOWLEDGE on duplicate with on_duplicate="error"
    r_409 = api_client.post(
        "/api/v1/knowledge",
        json={
            "title": "Commutativity of Addition",
            "domain": "algebra",
            "tier": "CANDIDATE_KNOWLEDGE",
            "verification_status": "CANDIDATE",
            "statement_text": "a + b = b + a",
            "canonical_form": "a + b = b + a",
            "reproducibility": repro,
            "on_duplicate": "error",
        },
    )
    assert r_409.status_code == 409
    assert r_409.json()["error_code"] == "DUPLICATE_KNOWLEDGE"

    # Dependent child item + GET /{id}, GET /{id}/dependencies, POST /search
    r_child = api_client.post(
        "/api/v1/knowledge",
        json={
            "title": "Symmetric Addition Identity",
            "domain": "algebra",
            "tier": "CANDIDATE_KNOWLEDGE",
            "verification_status": "CANDIDATE",
            "statement_text": "(a + b)^2 = (b + a)^2",
            "reproducibility": repro,
            "dependencies": [{"target_id": item1["id"], "relation_type": "DEPENDS_ON"}],
        },
    )
    assert r_child.status_code == 201
    child = r_child.json()

    assert api_client.get(f"/api/v1/knowledge/{child['id']}").status_code == 200
    dep_resp = api_client.get(f"/api/v1/knowledge/{child['id']}/dependencies")
    assert dep_resp.status_code == 200
    assert len(dep_resp.json()["ancestors"]) == 1
    assert dep_resp.json()["ancestors"][0]["id"] == item1["id"]

    search_resp = api_client.post(
        "/api/v1/knowledge/search",
        json={"query": "Commutativity of Addition", "limit": 5},
    )
    assert search_resp.status_code == 200
    assert search_resp.json()["total"] >= 1

    # Export bundle -> tampered checksum returns 422
    exp_resp = api_client.get("/api/v1/knowledge/export")
    assert exp_resp.status_code == 200
    bundle = exp_resp.json()
    assert len(bundle["items"]) == 2

    tampered = dict(bundle)
    tampered["checksum_sha256"] = "f" * 64
    r_tamper = api_client.post("/api/v1/knowledge/import", json=tampered)
    assert r_tamper.status_code == 422

    # Fresh DB import of valid bundle (add a VERIFIED item without lean_source to trigger downgrade!)
    if resolve_lean_executable() is not None:
        lean_art = api_client.post(
            "/api/v1/verify/lean",
            json={
                "lean_source": "theorem api_add_zero (n : Nat) : n + 0 = n := Nat.add_zero n",
                "theorem_name": "api_add_zero",
                "expected_statement": "forall (n : Nat), n + 0 = n",
            },
        ).json()
        assert lean_art["verified"] is True

        # Store VERIFIED item *without* payload.lean_source so fresh import cannot re-verify -> downgrade
        v_resp = api_client.post(
            "/api/v1/knowledge",
            json={
                "title": "Verified Without Inline Source",
                "domain": "naturals",
                "tier": "VERIFIED_KNOWLEDGE",
                "verification_status": "VERIFIED",
                "statement_text": "forall (n : Nat), n + 0 = n",
                "reproducibility": repro,
                "verification_artifact_id": lean_art["id"],
            },
        )
        assert v_resp.status_code == 201
        v_item = v_resp.json()

        full_bundle = api_client.get("/api/v1/knowledge/export").json()
        app2 = create_app(
            db_path=tmp_path / "fresh_import_api.db",
            execution_mode="in_process",
            service_registry=ServiceRegistry(),
            auto_register_services=False,
        )
        with TestClient(app2) as client2:
            imp_resp = client2.post("/api/v1/knowledge/import", json=full_bundle)
            assert imp_resp.status_code == 200
            imp_data = imp_resp.json()
            assert v_item["id"] in imp_data["downgraded_ids"]
            assert len(imp_data["warnings"]) >= 1


def test_verify_lean_and_experiments_endpoints(api_client: TestClient) -> None:
    if resolve_lean_executable() is not None:
        v_ok = api_client.post(
            "/api/v1/verify/lean",
            json={
                "lean_source": "theorem api_mul_one (n : Nat) : n * 1 = n := Nat.mul_one n",
                "theorem_name": "api_mul_one",
                "expected_statement": "forall (n : Nat), n * 1 = n",
            },
        )
        assert v_ok.status_code == 200
        assert v_ok.json()["verified"] is True

        arts = api_client.get("/api/v1/verify/artifacts")
        assert arts.status_code == 200
        assert any(a["id"] == v_ok.json()["id"] for a in arts.json())

    exp_run = api_client.post(
        "/api/v1/experiments/run",
        json={
            "experiment_type": "bounded_exhaustive",
            "expression": "n*(n + 1)/2",
            "parameters": {"n": {"min": 1, "max": 5, "step": 1, "type": "int"}},
            "predicate": "result == n * (n + 1) // 2",
            "seed": 20261215,
        },
    )
    assert exp_run.status_code == 200
    exp_data = exp_run.json()
    assert exp_data["verification_status"] == "CANDIDATE"
    assert exp_data["summary"]["predicate_pass_count"] == 5

    exp_list = api_client.get("/api/v1/experiments")
    assert exp_list.status_code == 200
    assert len(exp_list.json()) >= 1


def test_benchmarks_and_demos_mounted_and_unmounted_503(
    api_client: TestClient,
    unmounted_api_client: TestClient,
    tmp_path: Path,
) -> None:
    # Unmounted -> 503
    for method, path, body in (
        ("GET", "/api/v1/benchmarks/datasets", None),
        ("POST", "/api/v1/benchmarks/run", {"max_tasks": 2}),
        ("GET", "/api/v1/benchmarks/results", None),
        ("GET", "/api/v1/demos", None),
        ("POST", "/api/v1/demos/demo_01_invariant_discovery/run", None),
    ):
        resp = unmounted_api_client.request(method, path, json=body)
        assert resp.status_code == 503
        assert resp.json()["error_code"] == "SERVICE_UNAVAILABLE"

    # Mounted -> works
    ds = api_client.get("/api/v1/benchmarks/datasets")
    assert ds.status_code == 200
    assert {d["dataset_id"] for d in ds.json()} == {"public_core", "synthetic_heldout"}

    res_list = api_client.get("/api/v1/benchmarks/results")
    assert res_list.status_code == 200

    demos = api_client.get("/api/v1/demos")
    assert demos.status_code == 200
    assert len(demos.json()) == 5

    demo_run = api_client.post("/api/v1/demos/demo_04_false_conjecture_refutation/run")
    assert demo_run.status_code == 200
    assert demo_run.json()["success"] is True

    # Run benchmarks via isolated BenchmarkService(results_dir=tmp_path) so repo results/ stays untouched
    from benchmarks.runner import BenchmarkService

    iso_reg = ServiceRegistry()
    iso_reg.register_benchmark_service(BenchmarkService(results_dir=tmp_path / "bench_res"))
    iso_app = create_app(
        db_path=tmp_path / "bench_api.db",
        execution_mode="in_process",
        service_registry=iso_reg,
        auto_register_services=False,
    )
    with TestClient(iso_app) as bench_client:
        run_resp = bench_client.post(
            "/api/v1/benchmarks/run",
            json={
                "dataset_ids": ["public_core"],
                "configurations": ["A", "C"],
                "include_ablations": False,
                "max_tasks": 2,
            },
        )
        assert run_resp.status_code == 200
        rep = run_resp.json()
        assert set(rep["summary_metrics"].keys()) == {"A", "C"}
