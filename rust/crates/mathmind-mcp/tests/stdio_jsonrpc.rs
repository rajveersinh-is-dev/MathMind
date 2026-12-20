//! End-to-end stdio JSON-RPC tests: spawn the real `mathmind-mcp` binary,
//! exchange newline-delimited frames over pipes, and assert the full MCP
//! surface plus transport edge cases (oversized frames, malformed input,
//! clean EOF).

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

fn temp_path(stem: &str, extension: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "mathmind-mcp-it-{stem}-{}-{nanos}.{extension}",
        std::process::id()
    ))
}

fn temp_db_path() -> PathBuf {
    temp_path("db", "db")
}

/// Run the real binary with `args`, feeding `stdin_text`, and return its output.
fn run_cli(args: &[&str], stdin_text: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mathmind-mcp"))
        .args(args)
        .env("MATHMIND_LOG_LEVEL", "off")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mathmind-mcp");
    child
        .stdin
        .take()
        .expect("child stdin")
        .write_all(stdin_text.as_bytes())
        .expect("write stdin");
    child.wait_with_output().expect("wait for mathmind-mcp")
}

struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    reader: BufReader<ChildStdout>,
    db_path: PathBuf,
    waited: bool,
}

impl Session {
    fn start() -> Self {
        let db_path = temp_db_path();
        let mut child = Command::new(env!("CARGO_BIN_EXE_mathmind-mcp"))
            .arg("serve")
            .env("MATHMIND_DB_PATH", &db_path)
            .env("MATHMIND_LOG_LEVEL", "off")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn mathmind-mcp");
        let stdin = child.stdin.take().expect("child stdin");
        let stdout = child.stdout.take().expect("child stdout");
        Self {
            child,
            stdin: Some(stdin),
            reader: BufReader::new(stdout),
            db_path,
            waited: false,
        }
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        writeln!(stdin, "{value}").expect("write frame");
        stdin.flush().expect("flush frame");
    }

    fn send_raw(&mut self, text: &str) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        writeln!(stdin, "{text}").expect("write raw frame");
        stdin.flush().expect("flush raw frame");
    }

    fn recv(&mut self) -> Value {
        let mut line = String::new();
        let read = self.reader.read_line(&mut line).expect("read response");
        assert!(read > 0, "server closed the stream unexpectedly");
        serde_json::from_str(line.trim_end())
            .unwrap_or_else(|error| panic!("invalid response {line:?}: {error}"))
    }

    fn request(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
        self.recv()
    }

    fn initialize(&mut self) -> Value {
        let response = self.request(
            0,
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "stdio-test", "version": "1.0.0"},
            }),
        );
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        response
    }

    fn finish(mut self) {
        self.stdin = None;
        let status = self.child.wait().expect("wait for server exit");
        self.waited = true;
        self.cleanup();
        assert!(status.success(), "server exited with {status}");
    }

    fn cleanup(&self) {
        for suffix in ["", "-wal", "-shm"] {
            let path = PathBuf::from(format!("{}{suffix}", self.db_path.display()));
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.waited {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        self.cleanup();
    }
}

#[test]
fn initialize_lists_the_full_mcp_surface() {
    let mut session = Session::start();
    let response = session.initialize();
    let result = &response["result"];
    assert_eq!(result["protocolVersion"], json!("2025-06-18"));
    assert_eq!(result["serverInfo"]["name"], json!("mathmind-mcp"));
    assert_eq!(result["capabilities"]["tools"]["listChanged"], json!(false));
    assert!(result["instructions"].as_str().unwrap().contains("Lean 4"));

    let tools = session.request(1, "tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 23);
    for expected in [
        "analyze_structure",
        "search_representations",
        "discover_invariants",
        "transfer_analogy",
        "find_recursive_structure",
        "attack_conjecture",
        "abstract_problem",
        "refine_abstraction",
        "experiment",
        "generate_intermediate_lemmas",
        "rank_reasoning_paths",
        "orchestrate_reasoning",
        "verify_lean",
        "knowledge_query",
        "knowledge_search",
        "knowledge_dependencies",
        "knowledge_store",
        "get_job_status",
        "cancel_job",
        "system_health",
        "batch_investigate",
        "verify_and_store",
        "batch_verify_lean",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}");
    }
    for tool in tools["result"]["tools"].as_array().unwrap() {
        assert_eq!(tool["inputSchema"]["type"], json!("object"));
        assert_eq!(tool["outputSchema"]["type"], json!("object"));
        assert_eq!(tool["outputSchema"]["anyOf"].as_array().unwrap().len(), 2);
    }

    let prompts = session.request(2, "prompts/list", json!({}));
    assert_eq!(prompts["result"]["prompts"].as_array().unwrap().len(), 4);
    let resources = session.request(3, "resources/list", json!({}));
    assert_eq!(
        resources["result"]["resources"].as_array().unwrap().len(),
        2
    );

    let catalog = session.request(
        4,
        "resources/read",
        json!({"uri": "mathmind://operators/catalog"}),
    );
    let text = catalog["result"]["contents"][0]["text"].as_str().unwrap();
    let document: Value = serde_json::from_str(text).unwrap();
    assert_eq!(document["operators"].as_array().unwrap().len(), 11);

    let tiers = session.request(
        5,
        "resources/read",
        json!({"uri": "mathmind://knowledge/tiers"}),
    );
    assert!(
        tiers["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("VERIFIED_KNOWLEDGE")
    );

    let prompt = session.request(
        6,
        "prompts/get",
        json!({
            "name": "formalize_and_verify_lean4",
            "arguments": {"statement": "forall n : Nat, n + 0 = n", "theorem_name": "add_zero"},
        }),
    );
    let message = prompt["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(message.contains("forall n : Nat, n + 0 = n"));
    assert!(message.contains("add_zero"));

    let ping = session.request(7, "ping", json!({}));
    assert_eq!(ping["result"], json!({}));

    session.finish();
}

#[test]
fn tool_calls_round_trip_over_stdio() {
    let mut session = Session::start();
    session.initialize();

    let analyzed = session.request(
        1,
        "tools/call",
        json!({
            "name": "analyze_structure",
            "arguments": {"expression": "x^2 + 2*x + 1", "domain": "expression"},
        }),
    );
    assert!(analyzed["result"].get("isError").is_none());
    let payload: Value =
        serde_json::from_str(analyzed["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["operator_name"], json!("analyze_structure"));
    assert!(payload["verification_status"].is_string());
    assert!(payload["reproducibility"].is_object());

    let stored = session.request(
        2,
        "tools/call",
        json!({
            "name": "knowledge_store",
            "arguments": {
                "title": "Integration item",
                "domain": "algebra",
                "tier": "CANDIDATE_KNOWLEDGE",
                "verification_status": "CANDIDATE",
                "statement_text": "x + 1 = 1 + x",
            },
        }),
    );
    let stored_payload: Value =
        serde_json::from_str(stored["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(stored_payload["created"], json!(true));
    let item_id = stored_payload["id"].as_str().unwrap().to_owned();

    let queried = session.request(
        3,
        "tools/call",
        json!({"name": "knowledge_query", "arguments": {"item_id": item_id}}),
    );
    let queried_payload: Value =
        serde_json::from_str(queried["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(queried_payload["item"]["id"], json!(item_id));

    let rejected = session.request(
        4,
        "tools/call",
        json!({
            "name": "knowledge_store",
            "arguments": {
                "title": "Illegal promotion",
                "domain": "algebra",
                "tier": "VERIFIED_KNOWLEDGE",
                "verification_status": "CANDIDATE",
                "statement_text": "x = x",
            },
        }),
    );
    assert_eq!(rejected["result"]["isError"], json!(true));
    assert_eq!(
        rejected["result"]["structuredContent"]["error_code"],
        json!("TIER_PROMOTION_ERROR")
    );

    let health = session.request(
        5,
        "tools/call",
        json!({"name": "system_health", "arguments": {}}),
    );
    let health_payload: Value =
        serde_json::from_str(health["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(health_payload["status"], json!("ok"));
    assert_eq!(
        health_payload["security"]["llm_api_keys_required"],
        json!(false)
    );
    assert_eq!(health_payload["tools"]["count"], json!(23));

    session.finish();
}

#[test]
fn async_job_lifecycle_over_stdio() {
    let mut session = Session::start();
    session.initialize();

    let submitted = session.request(
        1,
        "tools/call",
        json!({
            "name": "analyze_structure",
            "arguments": {"expression": "x + 1", "async_mode": true},
        }),
    );
    let submitted_payload: Value =
        serde_json::from_str(submitted["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let job_id = submitted_payload["job_id"].as_str().unwrap().to_owned();

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut next_id = 2;
    loop {
        let status = session.request(
            next_id,
            "tools/call",
            json!({"name": "get_job_status", "arguments": {"job_id": job_id}}),
        );
        next_id += 1;
        let status_payload: Value =
            serde_json::from_str(status["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        match status_payload["status"].as_str().unwrap() {
            "COMPLETED" => {
                assert_eq!(
                    status_payload["result"]["operator_name"],
                    json!("analyze_structure")
                );
                break;
            }
            "FAILED" | "CANCELLED" => panic!("job ended unsuccessfully: {status_payload}"),
            _ => {}
        }
        assert!(
            Instant::now() < deadline,
            "job did not complete: {status_payload}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let cancelled = session.request(
        next_id,
        "tools/call",
        json!({"name": "cancel_job", "arguments": {"job_id": "job-does-not-exist"}}),
    );
    assert_eq!(cancelled["result"]["isError"], json!(true));
    assert_eq!(
        cancelled["result"]["structuredContent"]["error_code"],
        json!("NOT_FOUND")
    );

    session.finish();
}

#[test]
fn oversized_frame_is_rejected_and_the_stream_recovers() {
    let mut session = Session::start();
    session.initialize();

    let oversized = "x".repeat(mathmind_mcp::protocol::MAX_FRAME_BYTES + 16);
    session.send_raw(&oversized);
    let error = session.recv();
    assert_eq!(error["id"], Value::Null);
    assert_eq!(error["error"]["code"], json!(-32600));
    assert_eq!(
        error["error"]["data"]["limit_bytes"],
        json!(mathmind_mcp::protocol::MAX_FRAME_BYTES)
    );

    let ping = session.request(2, "ping", json!({}));
    assert_eq!(ping["result"], json!({}));

    session.finish();
}

#[test]
fn malformed_and_unknown_requests_are_reported_without_crashing() {
    let mut session = Session::start();
    session.initialize();

    session.send_raw("this is not json");
    let parse_error = session.recv();
    assert_eq!(parse_error["error"]["code"], json!(-32700));

    let unknown = session.request(1, "does/not/exist", json!({}));
    assert_eq!(unknown["error"]["code"], json!(-32601));

    let invalid_prompt = session.request(
        2,
        "prompts/get",
        json!({"name": "investigate_problem", "arguments": {}}),
    );
    assert_eq!(invalid_prompt["error"]["code"], json!(-32602));

    let invalid_uri = session.request(3, "resources/read", json!({"uri": "mathmind://nope"}));
    assert_eq!(invalid_uri["error"]["code"], json!(-32002));
    assert_eq!(
        invalid_uri["error"]["data"]["uri"],
        json!("mathmind://nope")
    );

    let ping = session.request(4, "ping", json!({}));
    assert_eq!(ping["result"], json!({}));

    session.finish();
}

#[test]
fn pipelined_requests_each_receive_one_response() {
    let mut session = Session::start();
    session.initialize();

    let mut sent = 0;
    for id in 100..110 {
        session.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "ping",
            "params": {},
        }));
        session.send(&json!({
            "jsonrpc": "2.0",
            "id": id + 100,
            "method": "tools/call",
            "params": {
                "name": "analyze_structure",
                "arguments": {"expression": format!("x + {id}")},
            },
        }));
        sent += 2;
    }

    let mut ids = std::collections::BTreeSet::new();
    for _ in 0..sent {
        let response = session.recv();
        assert!(response["jsonrpc"] == json!("2.0"), "{response}");
        assert!(
            ids.insert(response["id"].as_i64().expect("numeric id")),
            "duplicate response id: {response}"
        );
    }
    assert_eq!(ids.len(), sent);
    assert!((100..110).all(|id| ids.contains(&id)));
    assert!((200..210).all(|id| ids.contains(&id)));
    session.finish();
}

#[test]
fn cancellation_notification_for_an_unknown_request_is_ignored() {
    let mut session = Session::start();
    session.initialize();
    session.send(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": {"requestId": 12345, "reason": "nothing is running"},
    }));
    let ping = session.request(1, "ping", json!({}));
    assert_eq!(ping["result"], json!({}));
    session.finish();
}

#[test]
fn schema_subcommand_prints_compact_introspection_json() {
    let output = run_cli(&["schema"], "");
    assert!(output.status.success(), "schema failed: {output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), 1, "schema must be one compact line");
    let document: Value = serde_json::from_str(text.trim_end()).unwrap();
    assert_eq!(document["counts"]["tools"], json!(23));
    assert_eq!(document["counts"]["prompts"], json!(4));
    assert_eq!(document["counts"]["resources"], json!(2));
    assert_eq!(document["tools"].as_array().unwrap().len(), 23);
    assert_eq!(document["prompts"].as_array().unwrap().len(), 4);
    assert_eq!(document["resources"].as_array().unwrap().len(), 2);
    for tool in document["tools"].as_array().unwrap() {
        assert!(tool["inputSchema"].is_object(), "{tool}");
        assert!(tool["outputSchema"].is_object(), "{tool}");
    }
    assert!(
        document["prompts"][0]["arguments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|argument| argument["default"].is_string())
    );
}

#[test]
fn verify_subcommand_reports_an_unverified_artifact_with_exit_1() {
    let workspace = temp_path("workspace", "d");
    std::fs::create_dir_all(&workspace).unwrap();
    let lean_file = temp_path("proof", "lean");
    std::fs::write(&lean_file, "theorem present : 1 = 1 := rfl\n").unwrap();

    // JSON request mode: the theorem is not declared in the source.
    let request_file = temp_path("request", "json");
    std::fs::write(
        &request_file,
        serde_json::to_string(&json!({
            "lean_source": "theorem present : 1 = 1 := rfl\n",
            "theorem_name": "missing_theorem",
            "expected_statement": "1 = 1",
            "timeout_s": 5,
        }))
        .unwrap(),
    )
    .unwrap();
    let output = run_cli(
        &[
            "verify",
            "--file",
            request_file.to_str().unwrap(),
            "--workspace",
            workspace.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(output.status.code(), Some(1), "verify: {output:?}");
    let artifact: Value =
        serde_json::from_str(String::from_utf8(output.stdout).unwrap().trim_end()).unwrap();
    assert_eq!(artifact["theorem_name"], json!("missing_theorem"));
    assert_eq!(artifact["verified"], json!(false));

    // Flag mode: Lean source plus --theorem/--expected.
    let output = run_cli(
        &[
            "verify",
            "--file",
            lean_file.to_str().unwrap(),
            "--theorem",
            "missing_theorem",
            "--expected",
            "1 = 1",
            "--workspace",
            workspace.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(output.status.code(), Some(1), "verify: {output:?}");
    let artifact: Value =
        serde_json::from_str(String::from_utf8(output.stdout).unwrap().trim_end()).unwrap();
    assert_eq!(artifact["verified"], json!(false));

    for path in [workspace, lean_file, request_file] {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&path);
    }
}

#[test]
fn verify_subcommand_rejects_malformed_json_with_exit_2() {
    let output = run_cli(&["verify"], "this is not json");
    assert_eq!(output.status.code(), Some(2), "verify: {output:?}");
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("invalid verify JSON")
    );
}

#[test]
fn batch_verify_lean_rejects_cycles_over_stdio() {
    let mut session = Session::start();
    session.initialize();
    let response = session.request(
        1,
        "tools/call",
        json!({
            "name": "batch_verify_lean",
            "arguments": {
                "items": [
                    {
                        "id": "a",
                        "lean_source": "theorem a : True := trivial",
                        "theorem_name": "a",
                        "expected_statement": "True",
                        "depends_on": ["b"],
                    },
                    {
                        "id": "b",
                        "lean_source": "theorem b : True := trivial",
                        "theorem_name": "b",
                        "expected_statement": "True",
                        "depends_on": ["a"],
                    },
                ],
            },
        }),
    );
    assert_eq!(response["result"]["isError"], json!(true));
    let error = &response["result"]["structuredContent"];
    assert_eq!(error["error_code"], json!("VALIDATION_ERROR"));
    assert!(error["detail"].as_str().unwrap().contains("cycle"));
    session.finish();
}

#[test]
fn compact_serve_flag_strips_verbose_metadata() {
    let db_path = temp_db_path();
    let input = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"analyze_structure\",\"arguments\":{\"expression\":\"x^2 + 2*x + 1\"}}}\n";
    let output = run_cli(
        &["serve", "--compact", "--db-path", db_path.to_str().unwrap()],
        input,
    );
    assert!(
        output.status.success(),
        "serve --compact failed: {output:?}"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let response: Value = serde_json::from_str(stdout.lines().next().unwrap()).unwrap();
    let payload = &response["result"]["structuredContent"];
    assert!(payload["verification_status"].is_string());
    assert!(payload["candidates"].is_array());
    assert!(payload.get("reproducibility").is_none());
    assert!(payload.get("mathematical_explanations").is_none());
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", db_path.display()));
    }
}
