//! Health reporting and the native Rust benchmark runner.

use std::time::Instant;

use serde_json::{Map, Value, json};

use crate::runtime::ServerRuntime;

fn round3(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    (value * 1000.0).round() / 1000.0
}

/// Machine-readable health snapshot used by the `system_health` tool and the
/// `health` CLI subcommand.
pub fn health_json(runtime: &ServerRuntime) -> Value {
    let knowledge = runtime.knowledge_snapshot();
    let lean = runtime.lean_snapshot();
    let status = if knowledge["available"].as_bool().unwrap_or(false) {
        "ok"
    } else {
        "degraded"
    };
    json!({
        "status": status,
        "server": {
            "name": crate::SERVER_NAME,
            "title": crate::SERVER_TITLE,
            "version": crate::SERVER_VERSION,
            "pid": std::process::id(),
            "transport": "stdio",
            "protocol_versions": crate::SUPPORTED_PROTOCOL_VERSIONS,
            "latest_protocol_version": crate::LATEST_PROTOCOL_VERSION,
            "started_at": runtime.started_iso(),
            "uptime_s": runtime.uptime_s(),
            "tool_calls": runtime.tool_call_count(),
            "compact": runtime.compact_responses(),
        },
        "security": {
            "llm_api_keys_required": false,
            "local_trust_stdio": true,
            "frame_limit_bytes": runtime.frame_limit(),
            "tool_argument_limit_bytes": crate::protocol::MAX_FRAME_BYTES,
        },
        "tools": crate::tools::tool_summary(),
        "prompts": {"count": crate::prompts::prompt_specs().len()},
        "resources": {"count": 2},
        "jobs": runtime.jobs().stats(),
        "knowledge": knowledge,
        "lean": lean,
    })
}

fn bench(name: &str, iterations: u64, mut action: impl FnMut()) -> Value {
    let iterations = iterations.max(1);
    let started = Instant::now();
    for _ in 0..iterations {
        action();
    }
    let elapsed = started.elapsed();
    let total_ms = elapsed.as_secs_f64() * 1000.0;
    json!({
        "name": name,
        "iterations": iterations,
        "total_ms": round3(total_ms),
        "per_iteration_us": round3(total_ms * 1000.0 / iterations as f64),
        "throughput_per_s": round3(iterations as f64 / elapsed.as_secs_f64().max(1e-9)),
    })
}

/// Run the native benchmark suite. `scale` multiplies iteration counts
/// (clamped to `1..=100`); the default scale is 1.
pub fn run_benchmarks(scale: u32) -> Value {
    let scale = scale.clamp(1, 100);
    let started = Instant::now();
    let mut benchmarks: Vec<Value> = Vec::new();

    let frame = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "analyze_structure",
            "arguments": {"expression": "x^2 + 2*x + 1", "domain": "expression"},
        },
    });
    let encoded = serde_json::to_vec(&frame).expect("bench frame serializes");
    benchmarks.push(bench(
        "jsonrpc_encode_decode",
        u64::from(1000 * scale),
        || {
            let bytes = serde_json::to_vec(&frame).expect("encode");
            let _decoded: Value = serde_json::from_slice(&bytes).expect("decode");
        },
    ));

    let frame_line = {
        let mut line = encoded.clone();
        line.push(b'\n');
        line
    };
    benchmarks.push(bench("stdio_frame_read", u64::from(1000 * scale), || {
        let mut cursor = std::io::Cursor::new(frame_line.clone());
        let outcome = crate::protocol::read_frame(&mut cursor, crate::protocol::MAX_FRAME_BYTES)
            .expect("read frame");
        assert!(matches!(outcome, crate::protocol::ReadOutcome::Frame(_)));
    }));

    let operator_call = mathmind_orchestrator::operators::OperatorCall::from_json(
        mathmind_orchestrator::operators::OperatorKind::AnalyzeStructure,
        json!({"expression": "x^2 + 2*x + 1", "domain": "expression"}),
    )
    .expect("bench operator input is valid");
    let operator_context = mathmind_orchestrator::operators::OperatorContext::new();
    benchmarks.push(bench(
        "operator_analyze_structure",
        u64::from(25 * scale),
        || {
            let result = mathmind_orchestrator::operators::execute_operator(
                &operator_call,
                &operator_context,
            )
            .expect("bench operator run succeeds");
            assert_eq!(result.output().operator_name, "analyze_structure");
        },
    ));

    let runtime = ServerRuntime::in_memory();
    let item_count = 10 * u64::from(scale);
    runtime
        .with_repository(|repository| {
            for index in 0..item_count {
                let request = mathmind_core::schemas::KnowledgeCreateRequest {
                    title: format!("bench item {index}"),
                    domain: "algebra".to_owned(),
                    tier: mathmind_core::KnowledgeTier::CandidateKnowledge,
                    verification_status: mathmind_core::VerificationStatus::Candidate,
                    statement_text: format!("x^{index} + {index}"),
                    canonical_form: Some(format!("x^{index} + {index}")),
                    structural_fingerprint: None,
                    payload: mathmind_core::schemas::JsonMap::new(),
                    reproducibility: crate::tools::build_reproducibility(
                        json!({"bench_index": index}),
                        "bench_knowledge_seed",
                        mathmind_core::VerificationStatus::Candidate,
                    ),
                    verification_artifact_id: None,
                    dependencies: Vec::new(),
                    on_duplicate: mathmind_core::schemas::DuplicatePolicy::ReturnExisting,
                };
                repository
                    .create_item_with_status(&request)
                    .map_err(crate::error::ToolError::from)?;
            }
            Ok(())
        })
        .expect("bench knowledge seeding succeeds");
    benchmarks.push(bench("knowledge_hybrid_search", item_count, || {
        let request = mathmind_knowledge::dto::KnowledgeSearchRequest {
            query: Some("x^2 + 1".to_owned()),
            limit: 10,
            ..Default::default()
        };
        runtime
            .with_repository(|repository| {
                repository
                    .search_knowledge(&request)
                    .map_err(crate::error::ToolError::from)
            })
            .expect("bench search succeeds");
    }));

    let prompt_arguments = Map::from_iter([(
        "problem".to_owned(),
        Value::String("x^2 - 1 = (x - 1)(x + 1)".to_owned()),
    )]);
    benchmarks.push(bench("prompt_render", u64::from(250 * scale), || {
        let rendered =
            crate::prompts::get_prompt("investigate_problem", &prompt_arguments).expect("render");
        assert!(rendered["messages"][0]["content"]["text"].is_string());
    }));

    json!({
        "scale": scale,
        "crate_version": crate::SERVER_VERSION,
        "benchmarks": benchmarks,
        "total_ms": round3(started.elapsed().as_secs_f64() * 1000.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_reports_a_zero_key_stdio_server() {
        let runtime = ServerRuntime::in_memory();
        let health = health_json(&runtime);
        assert_eq!(health["status"], json!("ok"));
        assert_eq!(health["security"]["llm_api_keys_required"], json!(false));
        assert_eq!(health["tools"]["count"], json!(23));
        assert_eq!(health["tools"]["operators"], json!(11));
        assert_eq!(health["tools"]["composites"], json!(3));
        assert_eq!(health["prompts"]["count"], json!(4));
        assert_eq!(health["resources"]["count"], json!(2));
        assert_eq!(health["jobs"]["max_active"], json!(4));
        assert_eq!(health["jobs"]["max_retained"], json!(64));
        assert_eq!(health["knowledge"]["available"], json!(true));
        assert_eq!(health["server"]["transport"], json!("stdio"));
        assert_eq!(health["server"]["compact"], json!(false));
    }

    #[test]
    fn benchmark_suite_returns_measured_entries() {
        let report = run_benchmarks(1);
        let names: Vec<&str> = report["benchmarks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "jsonrpc_encode_decode",
                "stdio_frame_read",
                "operator_analyze_structure",
                "knowledge_hybrid_search",
                "prompt_render"
            ]
        );
        assert!(report["total_ms"].as_f64().unwrap() >= 0.0);
        for entry in report["benchmarks"].as_array().unwrap() {
            assert!(entry["iterations"].as_u64().unwrap() >= 1);
            assert!(entry["per_iteration_us"].as_f64().unwrap() >= 0.0);
        }
    }
}
