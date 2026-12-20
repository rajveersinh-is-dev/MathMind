//! MCP server core: JSON-RPC dispatch and the concurrent stdio transport loop.
//!
//! The transport is line-delimited JSON over stdin/stdout. Reading happens on
//! the caller thread, ordinary requests run on a bounded worker pool, and
//! every frame is written through one mutex-protected writer so responses
//! never interleave. Control traffic (`ping`, `get_job_status`, `cancel_job`)
//! and `notifications/cancelled` are handled on the reader thread, so they
//! stay responsive while a long synchronous `tools/call` is running.
//!
//! Active requests are tracked in a cancellation registry: a
//! `notifications/cancelled` notification flips the request's
//! [`CancellationToken`], the tool checks it at its boundaries, and the
//! response of a cancelled request is suppressed (per MCP). End of input is a
//! clean shutdown: queued work drains and every worker is joined.

use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::ScopedJoinHandle;

use mathmind_lean::CancellationToken;
use serde_json::{Map, Value, json};

use crate::error::{RpcError, ToolError, codes};
use crate::protocol::{self, JsonRpcRequest, ReadOutcome};
use crate::runtime::ServerRuntime;
use crate::{
    LATEST_PROTOCOL_VERSION, SERVER_INSTRUCTIONS, SERVER_NAME, SERVER_TITLE, SERVER_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS,
};

/// Default number of worker threads dispatching requests.
pub const DEFAULT_DISPATCH_WORKERS: usize = 4;
/// Hard cap on worker threads (resource-bounded by construction).
pub const MAX_DISPATCH_WORKERS: usize = 16;
/// Default capacity of the pending-request queue.
pub const DEFAULT_DISPATCH_QUEUE: usize = 64;

/// Bounds for the concurrent dispatch machinery.
#[derive(Debug, Clone)]
pub struct DispatchConfig {
    /// Worker threads (clamped to `1..=MAX_DISPATCH_WORKERS`).
    pub workers: usize,
    /// Pending requests before the server answers "busy" (clamped to at
    /// least one).
    pub queue_capacity: usize,
}

impl Default for DispatchConfig {
    fn default() -> Self {
        Self {
            workers: DEFAULT_DISPATCH_WORKERS,
            queue_capacity: DEFAULT_DISPATCH_QUEUE,
        }
    }
}

impl DispatchConfig {
    fn normalized(&self) -> (usize, usize) {
        (
            self.workers.clamp(1, MAX_DISPATCH_WORKERS),
            self.queue_capacity.max(1),
        )
    }
}

/// MCP server bound to one runtime.
pub struct McpServer {
    runtime: Arc<ServerRuntime>,
}

impl McpServer {
    /// Bind the server to a runtime.
    pub fn new(runtime: Arc<ServerRuntime>) -> Self {
        Self { runtime }
    }

    /// The shared runtime.
    pub fn runtime(&self) -> &ServerRuntime {
        &self.runtime
    }

    /// Decode and answer one frame (`None` for notifications).
    pub fn handle_frame(&self, frame: &[u8]) -> Option<Value> {
        match protocol::parse_request(frame) {
            Ok(request) => self.handle_request(request),
            Err(protocol::RequestError::Respond(error)) => Some(error),
            Err(protocol::RequestError::NoResponse) => None,
        }
    }

    /// Answer one decoded request.
    pub fn handle_request(&self, request: JsonRpcRequest) -> Option<Value> {
        self.handle_request_cancellable(request, None)
    }

    /// Answer one decoded request, cooperatively honouring `cancellation`.
    pub fn handle_request_cancellable(
        &self,
        request: JsonRpcRequest,
        cancellation: Option<&CancellationToken>,
    ) -> Option<Value> {
        if request.is_notification() {
            return None;
        }
        let id = request.id.clone().unwrap_or(Value::Null);
        Some(
            match self.dispatch(&request.method, &request.params, cancellation) {
                Ok(result) => protocol::success_response(id, result),
                Err(error) => protocol::error_response(id, &error),
            },
        )
    }

    fn dispatch(
        &self,
        method: &str,
        params: &Value,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Value, RpcError> {
        match method {
            "initialize" => Ok(self.initialize(params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(crate::tools::tool_list_json()),
            "tools/call" => self.tool_call(params, cancellation),
            "prompts/list" => Ok(crate::prompts::prompt_list_json()),
            "prompts/get" => self.prompt_get(params),
            "resources/list" => Ok(crate::resources::resource_list_json()),
            "resources/read" => self.resource_read(params),
            "resources/templates/list" => Ok(json!({"resourceTemplates": []})),
            "logging/setLevel" => Ok(json!({})),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn initialize(&self, params: &Value) -> Value {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let protocol_version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
            requested
        } else {
            LATEST_PROTOCOL_VERSION
        };
        json!({
            "protocolVersion": protocol_version,
            "capabilities": {
                "tools": {"listChanged": false},
                "prompts": {"listChanged": false},
                "resources": {"subscribe": false, "listChanged": false},
            },
            "serverInfo": {
                "name": SERVER_NAME,
                "title": SERVER_TITLE,
                "version": SERVER_VERSION,
            },
            "instructions": SERVER_INSTRUCTIONS,
        })
    }

    fn tool_call(
        &self,
        params: &Value,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Value, RpcError> {
        let params = params
            .as_object()
            .ok_or_else(|| RpcError::invalid_params("tools/call params must be an object"))?;
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("tools/call requires a string 'name'"))?;
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !arguments.is_object() && !arguments.is_null() {
            return Err(RpcError::invalid_params(
                "tools/call 'arguments' must be an object",
            ));
        }
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::tools::call_tool_cancellable(&self.runtime, name, arguments, cancellation)
        }));
        let result = match outcome {
            Ok(result) => result,
            Err(_) => Err(ToolError::new(
                "Panic",
                "INTERNAL_ERROR",
                500,
                "tool panicked while handling the request",
            )),
        };
        Ok(match result {
            Ok(value) => tool_success(value),
            Err(error) => tool_failure(&error),
        })
    }

    fn prompt_get(&self, params: &Value) -> Result<Value, RpcError> {
        let params = params
            .as_object()
            .ok_or_else(|| RpcError::invalid_params("prompts/get params must be an object"))?;
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("prompts/get requires a string 'name'"))?;
        let arguments: Map<String, Value> = match params.get("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => {
                return Err(RpcError::invalid_params(
                    "prompts/get 'arguments' must be an object",
                ));
            }
        };
        crate::prompts::get_prompt(name, &arguments)
    }

    fn resource_read(&self, params: &Value) -> Result<Value, RpcError> {
        let params = params
            .as_object()
            .ok_or_else(|| RpcError::invalid_params("resources/read params must be an object"))?;
        let uri = params
            .get("uri")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("resources/read requires a string 'uri'"))?;
        crate::resources::read_resource(uri)
    }
}

/// MCP tool success payload: text content plus structured content.
pub fn tool_success(value: Value) -> Value {
    let text = serde_json::to_string(&value).unwrap_or_else(|_| "{}".to_owned());
    let mut result = json!({"content": [{"type": "text", "text": text}]});
    if value.is_object() {
        result["structuredContent"] = value;
    }
    result
}

/// MCP tool failure payload (`isError: true`).
pub fn tool_failure(error: &ToolError) -> Value {
    let payload = error.to_json();
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": payload,
        "isError": true,
    })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Canonical registry key for a JSON-RPC id (numbers and strings stay distinct).
fn request_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_else(|_| id.to_string())
}

/// Map of in-flight request ids to their cancellation tokens.
#[derive(Default)]
struct ActiveRequests {
    entries: Mutex<HashMap<String, CancellationToken>>,
}

impl ActiveRequests {
    fn register(&self, id: &Value) -> CancellationToken {
        let token = CancellationToken::new();
        lock(&self.entries).insert(request_key(id), token.clone());
        token
    }

    fn cancel(&self, id: &Value, reason: Option<&str>) {
        if let Some(token) = lock(&self.entries).get(&request_key(id)) {
            token.cancel_with_reason(reason.unwrap_or("Cancelled by MCP client request"));
        }
    }

    /// Remove `id` and report whether its response should still be written.
    fn finish(&self, id: &Value) -> bool {
        match lock(&self.entries).remove(&request_key(id)) {
            Some(token) => !token.is_cancelled(),
            None => true,
        }
    }
}

/// Mutex-serialized frame writer shared by the reader and every worker.
///
/// Each frame is encoded completely before the lock is taken, so a response is
/// written atomically and lines never interleave.
struct SharedWriter<W: Write> {
    inner: Mutex<W>,
    failed: AtomicBool,
}

impl<W: Write> SharedWriter<W> {
    fn new(writer: W) -> Self {
        Self {
            inner: Mutex::new(writer),
            failed: AtomicBool::new(false),
        }
    }

    fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    fn write_frame(&self, value: &Value) -> io::Result<()> {
        if self.failed() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "stdio writer already failed",
            ));
        }
        let mut buffer = Vec::new();
        protocol::encode_frame(&mut buffer, value).map_err(io::Error::other)?;
        let mut writer = lock(&self.inner);
        match writer.write_all(&buffer).and_then(|()| writer.flush()) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.failed.store(true, Ordering::SeqCst);
                Err(error)
            }
        }
    }
}

type Task<'scope> = Box<dyn FnOnce() + Send + 'scope>;

/// Bounded FIFO of pending request tasks.
struct TaskQueue<'scope> {
    tasks: Mutex<VecDeque<Task<'scope>>>,
    available: Condvar,
    closed: AtomicBool,
    capacity: usize,
}

/// Fixed-size worker pool over a bounded queue.
struct WorkerPool<'scope> {
    queue: Arc<TaskQueue<'scope>>,
    handles: Vec<ScopedJoinHandle<'scope, ()>>,
}

impl<'scope> WorkerPool<'scope> {
    fn new(scope: &'scope std::thread::Scope<'scope, '_>, config: &DispatchConfig) -> Self {
        let (workers, capacity) = config.normalized();
        let queue = Arc::new(TaskQueue {
            tasks: Mutex::new(VecDeque::new()),
            available: Condvar::new(),
            closed: AtomicBool::new(false),
            capacity,
        });
        let handles = (0..workers)
            .map(|index| {
                let worker_queue = Arc::clone(&queue);
                scope.spawn(move || worker_loop(index, &worker_queue))
            })
            .collect();
        Self { queue, handles }
    }

    /// Enqueue `task`; `false` when the bounded queue is full.
    fn submit(&self, task: Task<'scope>) -> bool {
        let mut tasks = lock(&self.queue.tasks);
        if tasks.len() >= self.queue.capacity {
            return false;
        }
        tasks.push_back(task);
        self.queue.available.notify_one();
        true
    }

    /// Stop accepting work, drain the queue, and join every worker.
    fn shutdown(mut self) {
        {
            let _guard = lock(&self.queue.tasks);
            self.queue.closed.store(true, Ordering::SeqCst);
        }
        self.queue.available.notify_all();
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

fn worker_loop<'scope>(_index: usize, queue: &TaskQueue<'scope>) {
    loop {
        let task = {
            let mut tasks = lock(&queue.tasks);
            loop {
                if let Some(task) = tasks.pop_front() {
                    break task;
                }
                if queue.closed.load(Ordering::SeqCst) {
                    return;
                }
                tasks = queue
                    .available
                    .wait(tasks)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        task();
    }
}

/// Whether a request is cheap control traffic served on the reader thread.
///
/// `ping`, `get_job_status` and `cancel_job` only touch in-memory state, so
/// running them inline keeps them responsive while workers are busy with long
/// synchronous tool calls.
fn is_control_request(request: &JsonRpcRequest) -> bool {
    match request.method.as_str() {
        "ping" => true,
        "tools/call" => matches!(
            request.params.get("name").and_then(Value::as_str),
            Some("get_job_status" | "cancel_job")
        ),
        _ => false,
    }
}

/// Apply one `notifications/cancelled` payload to the registry.
fn cancel_from_notification(active: &ActiveRequests, params: &Value) {
    let Some(params) = params.as_object() else {
        return;
    };
    let Some(request_id) = params.get("requestId") else {
        return;
    };
    active.cancel(request_id, params.get("reason").and_then(Value::as_str));
}

/// Serve MCP over `reader`/`writer` until clean EOF with default bounds.
pub fn serve_stdio<R: BufRead, W: Write + Send>(
    server: &McpServer,
    reader: R,
    writer: W,
) -> io::Result<()> {
    serve_stdio_with_config(server, reader, writer, DispatchConfig::default())
}

/// Serve MCP with explicit dispatch bounds.
pub fn serve_stdio_with_config<R: BufRead, W: Write + Send>(
    server: &McpServer,
    reader: R,
    writer: W,
    config: DispatchConfig,
) -> io::Result<()> {
    let frame_limit = server.runtime().frame_limit();
    serve_with_handler(
        reader,
        writer,
        frame_limit,
        config,
        |request, cancellation| server.handle_request_cancellable(request, cancellation),
    )
}

/// Concurrent read/dispatch loop over an injectable request handler.
fn serve_with_handler<R, W, H>(
    mut reader: R,
    writer: W,
    frame_limit: usize,
    config: DispatchConfig,
    handler: H,
) -> io::Result<()>
where
    R: BufRead,
    W: Write + Send,
    H: Fn(JsonRpcRequest, Option<&CancellationToken>) -> Option<Value> + Sync,
{
    let writer = SharedWriter::new(writer);
    let active = ActiveRequests::default();
    std::thread::scope(|scope| {
        let pool = WorkerPool::new(scope, &config);
        let outcome = read_loop(&mut reader, &writer, frame_limit, &handler, &active, &pool);
        pool.shutdown();
        outcome
    })
}

fn read_loop<'scope, R, W, H>(
    reader: &mut R,
    writer: &'scope SharedWriter<W>,
    frame_limit: usize,
    handler: &'scope H,
    active: &'scope ActiveRequests,
    pool: &WorkerPool<'scope>,
) -> io::Result<()>
where
    R: BufRead,
    W: Write + Send,
    H: Fn(JsonRpcRequest, Option<&CancellationToken>) -> Option<Value> + Sync,
{
    loop {
        if writer.failed() {
            return Ok(());
        }
        let outcome = protocol::read_frame(reader, frame_limit)?;
        match outcome {
            ReadOutcome::Eof => return Ok(()),
            ReadOutcome::TooLarge => {
                let error = RpcError::new(
                    codes::INVALID_REQUEST,
                    format!("Request exceeds the {frame_limit}-byte frame limit"),
                )
                .with_data(json!({"limit_bytes": frame_limit}));
                if writer
                    .write_frame(&protocol::error_response(Value::Null, &error))
                    .is_err()
                {
                    return Ok(());
                }
            }
            ReadOutcome::Frame(frame) => match protocol::parse_request(&frame) {
                Err(protocol::RequestError::Respond(error)) => {
                    if writer.write_frame(&error).is_err() {
                        return Ok(());
                    }
                }
                Err(protocol::RequestError::NoResponse) => {}
                Ok(request) if request.is_notification() => {
                    if request.method == "notifications/cancelled" {
                        cancel_from_notification(active, &request.params);
                    }
                }
                Ok(request) if is_control_request(&request) => {
                    if let Some(response) = handler(request, None) {
                        if writer.write_frame(&response).is_err() {
                            return Ok(());
                        }
                    }
                }
                Ok(request) => {
                    let id = request.id.clone().unwrap_or(Value::Null);
                    let task_id = id.clone();
                    let token = active.register(&id);
                    let task: Task<'_> = Box::new(move || {
                        if token.is_cancelled() {
                            active.finish(&task_id);
                            return;
                        }
                        let response = handler(request, Some(&token));
                        if active.finish(&task_id) {
                            if let Some(response) = response {
                                let _ = writer.write_frame(&response);
                            }
                        }
                    });
                    if !pool.submit(task) {
                        active.finish(&id);
                        let error = RpcError::new(
                            codes::INTERNAL_ERROR,
                            "Server busy: dispatch queue is full",
                        )
                        .with_data(json!({"queue_capacity": pool.queue.capacity}));
                        if writer
                            .write_frame(&protocol::error_response(id, &error))
                            .is_err()
                        {
                            return Ok(());
                        }
                    }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Condvar, Mutex};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::runtime::RuntimeConfig;

    fn server() -> McpServer {
        McpServer::new(Arc::new(ServerRuntime::in_memory()))
    }

    /// One-worker configuration keeps response order deterministic.
    fn serial_config() -> DispatchConfig {
        DispatchConfig {
            workers: 1,
            queue_capacity: 16,
        }
    }

    fn run(server: &McpServer, input: &str) -> Vec<Value> {
        let mut output = Vec::new();
        serve_stdio_with_config(
            server,
            Cursor::new(input.as_bytes().to_vec()),
            &mut output,
            serial_config(),
        )
        .unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn initialize_negotiates_the_protocol_version() {
        let responses = run(
            &server(),
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},\"clientInfo\":{\"name\":\"t\",\"version\":\"1\"}}}\n",
        );
        assert_eq!(responses.len(), 1);
        let result = &responses[0]["result"];
        assert_eq!(result["protocolVersion"], json!("2024-11-05"));
        assert_eq!(result["serverInfo"]["name"], json!(crate::SERVER_NAME));
        assert_eq!(result["capabilities"]["tools"]["listChanged"], json!(false));

        let responses = run(
            &server(),
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"1999-01-01\"}}\n",
        );
        assert_eq!(
            responses[0]["result"]["protocolVersion"],
            json!(crate::LATEST_PROTOCOL_VERSION)
        );
    }

    #[test]
    fn notifications_produce_no_response() {
        let responses = run(
            &server(),
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
        );
        assert!(responses.is_empty());
    }

    #[test]
    fn malformed_notifications_produce_no_response() {
        let input = concat!(
            "{\"jsonrpc\":\"1.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n",
        );
        let responses = run(&server(), input);
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0]["id"], json!(3));
        assert_eq!(responses[0]["result"], json!({}));
    }

    #[test]
    fn list_methods_expose_the_full_surface() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"prompts/list\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"resources/list\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"resources/templates/list\"}\n",
        );
        let responses = run(&server(), input);
        assert_eq!(responses.len(), 4);
        assert_eq!(
            responses[0]["result"]["tools"].as_array().unwrap().len(),
            23
        );
        assert_eq!(
            responses[1]["result"]["prompts"].as_array().unwrap().len(),
            4
        );
        assert_eq!(
            responses[2]["result"]["resources"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(responses[3]["result"]["resourceTemplates"], json!([]));
    }

    #[test]
    fn tool_call_success_and_failure_payloads() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"analyze_structure\",\"arguments\":{\"expression\":\"x + 1\"}}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"missing_tool\",\"arguments\":{}}}\n",
        );
        let responses = run(&server(), input);
        let success = &responses[0]["result"];
        assert!(success.get("isError").is_none());
        let text = success["content"][0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["operator_name"], json!("analyze_structure"));
        assert_eq!(
            success["structuredContent"]["operator_name"],
            json!("analyze_structure")
        );

        let failure = &responses[1]["result"];
        assert_eq!(failure["isError"], json!(true));
        assert_eq!(
            failure["structuredContent"]["error_code"],
            json!("NOT_FOUND")
        );
    }

    #[test]
    fn prompt_and_resource_reads_work_over_the_wire() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"prompts/get\",\"params\":{\"name\":\"refute_or_repair_conjecture\",\"arguments\":{\"conjecture\":\"n + 1 = n\"}}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"resources/read\",\"params\":{\"uri\":\"mathmind://knowledge/tiers\"}}\n",
        );
        let responses = run(&server(), input);
        let text = responses[0]["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("n + 1 = n"));
        let resource_text = responses[1]["result"]["contents"][0]["text"]
            .as_str()
            .unwrap();
        assert!(resource_text.contains("VERIFIED_KNOWLEDGE"));
    }

    #[test]
    fn unknown_method_and_malformed_frames_get_errors() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"nope\"}\n",
            "not json\n",
            "[1,2]\n",
        );
        let responses = run(&server(), input);
        assert_eq!(responses.len(), 3);
        let codes: Vec<i64> = responses
            .iter()
            .map(|response| response["error"]["code"].as_i64().unwrap())
            .collect();
        for expected in [
            codes::METHOD_NOT_FOUND,
            codes::PARSE_ERROR,
            codes::INVALID_REQUEST,
        ] {
            assert!(codes.contains(&expected), "missing {expected}: {codes:?}");
        }
        let method_error = responses
            .iter()
            .find(|response| response["error"]["code"] == json!(codes::METHOD_NOT_FOUND))
            .unwrap();
        assert_eq!(method_error["id"], json!(1));
    }

    #[test]
    fn oversized_frame_is_answered_and_the_stream_continues() {
        let server = McpServer::new(Arc::new(ServerRuntime::new(RuntimeConfig {
            db_path: None,
            max_frame_bytes: 64,
            compact: false,
        })));
        let input = format!(
            "{}\n{}\n",
            "x".repeat(200),
            "{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}"
        );
        let responses = run(&server, &input);
        assert_eq!(responses.len(), 2);
        assert_eq!(responses[0]["id"], Value::Null);
        assert_eq!(responses[0]["error"]["code"], json!(codes::INVALID_REQUEST));
        assert_eq!(responses[0]["error"]["data"]["limit_bytes"], json!(64));
        assert_eq!(responses[1]["id"], json!(9));
        assert_eq!(responses[1]["result"], json!({}));
    }

    #[test]
    fn clean_eof_exits_without_error() {
        let mut output = Vec::new();
        serve_stdio(&server(), Cursor::new(Vec::new()), &mut output).unwrap();
        assert!(output.is_empty());
    }

    #[test]
    fn initialized_notification_between_requests_is_ignored() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n",
        );
        let responses = run(&server(), input);
        assert_eq!(responses.len(), 2);
        let ping = responses
            .iter()
            .find(|response| response["id"] == json!(2))
            .expect("ping response");
        assert_eq!(ping["result"], json!({}));
        assert!(
            responses.iter().any(|response| response["id"] == json!(1)
                && response["result"]["serverInfo"].is_object())
        );
    }

    // -----------------------------------------------------------------------
    // Concurrent dispatch
    // -----------------------------------------------------------------------

    /// Blocking reader fed by a channel; dropping the sender is EOF.
    struct ChannelReader {
        receiver: Receiver<Vec<u8>>,
        pending: Vec<u8>,
        offset: usize,
    }

    impl Read for ChannelReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            while self.offset >= self.pending.len() {
                match self.receiver.recv() {
                    Ok(chunk) => {
                        self.pending = chunk;
                        self.offset = 0;
                    }
                    Err(_) => return Ok(0),
                }
            }
            let take = (self.pending.len() - self.offset).min(buf.len());
            buf[..take].copy_from_slice(&self.pending[self.offset..self.offset + take]);
            self.offset += take;
            Ok(take)
        }
    }

    /// Writer collecting frames into a shared buffer.
    struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedBuffer {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            lock(&self.0).extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn frames(buffer: &Arc<Mutex<Vec<u8>>>) -> Vec<Value> {
        let bytes = lock(buffer).clone();
        String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn frame(id: i64, method: &str, params: Value) -> Vec<u8> {
        let mut bytes = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
        .unwrap();
        bytes.push(b'\n');
        bytes
    }

    fn cancel_frame(id: i64) -> Vec<u8> {
        let mut bytes = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": {"requestId": id, "reason": "test cancellation"},
        }))
        .unwrap();
        bytes.push(b'\n');
        bytes
    }

    /// Full JSON-RPC success envelope for an injected test handler.
    fn response(request: &JsonRpcRequest, result: Value) -> Option<Value> {
        Some(json!({
            "jsonrpc": "2.0",
            "id": request.id.clone().unwrap_or(Value::Null),
            "result": result,
        }))
    }

    fn wait_for(deadline_ms: u64, mut condition: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_millis(deadline_ms);
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        condition()
    }

    #[test]
    fn ping_stays_responsive_while_a_slow_request_runs_and_cancel_suppresses_its_response() {
        let output = Arc::new(Mutex::new(Vec::new()));
        let (input_tx, input_rx) = channel::<Vec<u8>>();
        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let started = Arc::new((Mutex::new(false), Condvar::new()));
        let started_flag = Arc::clone(&started);
        let slow_token: Arc<Mutex<Option<CancellationToken>>> = Arc::new(Mutex::new(None));
        let slow_token_flag = Arc::clone(&slow_token);
        let output_flag = Arc::clone(&output);

        let join = std::thread::spawn(move || {
            serve_with_handler(
                io::BufReader::new(ChannelReader {
                    receiver: input_rx,
                    pending: Vec::new(),
                    offset: 0,
                }),
                SharedBuffer(output_flag),
                protocol::MAX_FRAME_BYTES,
                DispatchConfig {
                    workers: 2,
                    queue_capacity: 8,
                },
                move |request, cancellation| match request.method.as_str() {
                    "slow" => {
                        *slow_token_flag.lock().unwrap() = cancellation.cloned();
                        let (flag, condvar) = &*started_flag;
                        *flag.lock().unwrap() = true;
                        condvar.notify_all();
                        let _ = release_rx.lock().unwrap().recv();
                        if cancellation.is_some_and(CancellationToken::is_cancelled) {
                            response(&request, json!({"cancelled": true}))
                        } else {
                            response(&request, json!({"slow": "finished"}))
                        }
                    }
                    "ping" => response(&request, json!({})),
                    _ => None,
                },
            )
        });

        input_tx.send(frame(1, "slow", json!({}))).unwrap();
        let (flag, condvar) = &*started;
        let started_at = Instant::now();
        let mut guard = flag.lock().unwrap();
        while !*guard {
            let remaining = Duration::from_secs(5).saturating_sub(started_at.elapsed());
            assert!(!remaining.is_zero(), "slow request never started");
            guard = condvar.wait_timeout(guard, remaining).unwrap().0;
        }
        drop(guard);

        // The slow request is blocked inside a worker; ping must still answer.
        input_tx.send(frame(2, "ping", json!({}))).unwrap();
        assert!(
            wait_for(2000, || frames(&output)
                .iter()
                .any(|value| value["id"] == json!(2))),
            "ping was not answered while the slow request was in flight"
        );

        // Cancel request 1, wait until the token is really flipped, then release.
        input_tx.send(cancel_frame(1)).unwrap();
        assert!(
            wait_for(2000, || slow_token
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)),
            "cancellation notification did not cancel the in-flight request"
        );
        release_tx.send(()).unwrap();

        drop(input_tx);
        join.join().unwrap().unwrap();

        let responses = frames(&output);
        assert!(
            !responses.iter().any(|value| value["id"] == json!(1)),
            "cancelled request must not receive a response: {responses:?}"
        );
        assert!(responses.iter().any(|value| value["id"] == json!(2)));
    }

    #[test]
    fn a_cancelled_queued_request_never_executes() {
        let output = Arc::new(Mutex::new(Vec::new()));
        let (input_tx, input_rx) = channel::<Vec<u8>>();
        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let (started_tx, started_rx) = channel::<()>();
        let started_tx = Mutex::new(started_tx);
        let quick_runs = Arc::new(Mutex::new(0_u32));
        let quick_runs_flag = Arc::clone(&quick_runs);
        let output_flag = Arc::clone(&output);

        let join = std::thread::spawn(move || {
            serve_with_handler(
                io::BufReader::new(ChannelReader {
                    receiver: input_rx,
                    pending: Vec::new(),
                    offset: 0,
                }),
                SharedBuffer(output_flag),
                protocol::MAX_FRAME_BYTES,
                DispatchConfig {
                    workers: 1,
                    queue_capacity: 8,
                },
                move |request, _cancellation| match request.method.as_str() {
                    "slow" => {
                        started_tx.lock().unwrap().send(()).unwrap();
                        let _ = release_rx.lock().unwrap().recv();
                        response(&request, json!({"slow": true}))
                    }
                    "quick" => {
                        *quick_runs_flag.lock().unwrap() += 1;
                        response(&request, json!({"quick": true}))
                    }
                    "ping" => response(&request, json!({})),
                    _ => None,
                },
            )
        });

        input_tx.send(frame(1, "slow", json!({}))).unwrap();
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        input_tx.send(frame(2, "quick", json!({}))).unwrap();
        input_tx.send(cancel_frame(2)).unwrap();

        // The reader handles frames in order, so a ping answered after the
        // cancel notification proves the cancellation was already applied.
        input_tx.send(frame(3, "ping", json!({}))).unwrap();
        assert!(
            wait_for(2000, || frames(&output)
                .iter()
                .any(|value| value["id"] == json!(3))),
            "ping was not answered"
        );
        release_tx.send(()).unwrap();
        drop(input_tx);
        join.join().unwrap().unwrap();

        let responses = frames(&output);
        assert_eq!(*quick_runs.lock().unwrap(), 0);
        assert!(!responses.iter().any(|value| value["id"] == json!(2)));
        assert!(responses.iter().any(|value| value["id"] == json!(1)));
    }

    #[test]
    fn a_full_dispatch_queue_is_rejected_with_an_error_instead_of_blocking() {
        let output = Arc::new(Mutex::new(Vec::new()));
        let (input_tx, input_rx) = channel::<Vec<u8>>();
        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let (started_tx, started_rx) = channel::<()>();
        let started_tx = Mutex::new(started_tx);
        let output_flag = Arc::clone(&output);

        let join = std::thread::spawn(move || {
            serve_with_handler(
                io::BufReader::new(ChannelReader {
                    receiver: input_rx,
                    pending: Vec::new(),
                    offset: 0,
                }),
                SharedBuffer(output_flag),
                protocol::MAX_FRAME_BYTES,
                DispatchConfig {
                    workers: 1,
                    queue_capacity: 1,
                },
                move |request, _cancellation| match request.method.as_str() {
                    "slow" => {
                        started_tx.lock().unwrap().send(()).unwrap();
                        let _ = release_rx.lock().unwrap().recv();
                        response(&request, json!({}))
                    }
                    "ping" => response(&request, json!({})),
                    _ => None,
                },
            )
        });

        input_tx.send(frame(1, "slow", json!({}))).unwrap();
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        input_tx.send(frame(2, "slow", json!({}))).unwrap();
        input_tx.send(frame(3, "slow", json!({}))).unwrap();
        assert!(
            wait_for(2000, || frames(&output)
                .iter()
                .any(|value| value["id"] == json!(3)
                    && value["error"]["code"] == json!(codes::INTERNAL_ERROR))),
            "overflowing request was not rejected: {:?}",
            frames(&output)
        );

        // Control traffic is still served while the queue is saturated.
        input_tx.send(frame(4, "ping", json!({}))).unwrap();
        assert!(wait_for(2000, || frames(&output)
            .iter()
            .any(|value| value["id"] == json!(4))));

        release_tx.send(()).unwrap();
        drop(release_tx);
        drop(input_tx);
        join.join().unwrap().unwrap();
    }
}
