//! MCP server core: JSON-RPC dispatch and the stdio transport loop.
//!
//! The transport is line-delimited JSON over stdin/stdout. Logging never
//! touches stdout, oversized frames are answered and skipped, and end of
//! input is a clean shutdown (`exit 0`).

use std::io::{self, BufRead, Write};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::error::{RpcError, ToolError, codes};
use crate::protocol::{self, JsonRpcRequest, ReadOutcome};
use crate::runtime::ServerRuntime;
use crate::{
    LATEST_PROTOCOL_VERSION, SERVER_INSTRUCTIONS, SERVER_NAME, SERVER_TITLE, SERVER_VERSION,
    SUPPORTED_PROTOCOL_VERSIONS,
};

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
        if request.is_notification() {
            return None;
        }
        let id = request.id.clone().unwrap_or(Value::Null);
        Some(match self.dispatch(&request.method, &request.params) {
            Ok(result) => protocol::success_response(id, result),
            Err(error) => protocol::error_response(id, &error),
        })
    }

    fn dispatch(&self, method: &str, params: &Value) -> Result<Value, RpcError> {
        match method {
            "initialize" => Ok(self.initialize(params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(crate::tools::tool_list_json()),
            "tools/call" => self.tool_call(params),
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

    fn tool_call(&self, params: &Value) -> Result<Value, RpcError> {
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
            crate::tools::call_tool(&self.runtime, name, arguments)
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

fn write_response<W: Write>(writer: &mut W, value: &Value) -> io::Result<()> {
    let mut buffer = Vec::new();
    protocol::encode_frame(&mut buffer, value).map_err(io::Error::other)?;
    writer.write_all(&buffer)?;
    writer.flush()
}

/// Serve MCP over `reader`/`writer` until clean EOF.
///
/// Returns `Ok(())` on end of input; write failures (a closed client) also end
/// the loop quietly, while read failures are propagated.
pub fn serve_stdio<R: BufRead, W: Write>(
    server: &McpServer,
    mut reader: R,
    mut writer: W,
) -> io::Result<()> {
    let limit = server.runtime().frame_limit();
    loop {
        match protocol::read_frame(&mut reader, limit)? {
            ReadOutcome::Eof => return Ok(()),
            ReadOutcome::TooLarge => {
                let error = RpcError::new(
                    codes::INVALID_REQUEST,
                    format!("Request exceeds the {limit}-byte frame limit"),
                )
                .with_data(json!({"limit_bytes": limit}));
                if write_response(&mut writer, &protocol::error_response(Value::Null, &error))
                    .is_err()
                {
                    return Ok(());
                }
            }
            ReadOutcome::Frame(frame) => {
                if let Some(response) = server.handle_frame(&frame) {
                    if write_response(&mut writer, &response).is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::runtime::RuntimeConfig;

    fn server() -> McpServer {
        McpServer::new(Arc::new(ServerRuntime::in_memory()))
    }

    fn run(server: &McpServer, input: &str) -> Vec<Value> {
        let mut output = Vec::new();
        serve_stdio(server, Cursor::new(input.as_bytes().to_vec()), &mut output).unwrap();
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
            22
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
        assert_eq!(
            responses[0]["error"]["code"],
            json!(codes::METHOD_NOT_FOUND)
        );
        assert_eq!(responses[1]["error"]["code"], json!(codes::PARSE_ERROR));
        assert_eq!(responses[2]["error"]["code"], json!(codes::INVALID_REQUEST));
    }

    #[test]
    fn oversized_frame_is_answered_and_the_stream_continues() {
        let server = McpServer::new(Arc::new(ServerRuntime::new(RuntimeConfig {
            db_path: None,
            max_frame_bytes: 64,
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
        assert_eq!(responses[1]["result"], json!({}));
    }
}
