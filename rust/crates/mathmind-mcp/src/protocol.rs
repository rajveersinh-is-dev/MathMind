//! JSON-RPC 2.0 parsing and stdio framing for the MCP server.
//!
//! MCP stdio transports one UTF-8 JSON document per line. This module keeps
//! the transport strict and bounded:
//!
//! - a single frame is capped at [`MAX_FRAME_BYTES`] (2 MiB, matching the
//!   Python tool-argument cap), enforced while reading so an oversized line
//!   can never exhaust memory;
//! - an oversized line is fully drained and reported as [`ReadOutcome::TooLarge`]
//!   so the connection stays usable;
//! - EOF between frames is a clean shutdown, not an error;
//! - CRLF line endings are accepted.

use std::io::{self, BufRead};

use serde_json::{Value, json};

use crate::error::{RpcError, codes};

/// Hard cap for one JSON-RPC frame (2 MiB).
pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;

/// One decoded JSON-RPC message.
///
/// A message without an `id` is a notification and must not be answered.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonRpcRequest {
    /// Request id (`None` for notifications).
    pub id: Option<Value>,
    /// Method name.
    pub method: String,
    /// Raw `params` value (an object in every MCP method).
    pub params: Value,
}

impl JsonRpcRequest {
    /// Whether this message is a notification.
    pub fn is_notification(&self) -> bool {
        self.id.is_none()
    }

    /// The `params` object, or an empty object when omitted.
    pub fn params_object(&self) -> &serde_json::Map<String, Value> {
        static EMPTY: std::sync::OnceLock<serde_json::Map<String, Value>> =
            std::sync::OnceLock::new();
        match &self.params {
            Value::Object(map) => map,
            _ => EMPTY.get_or_init(serde_json::Map::new),
        }
    }
}

/// Result of reading one frame from a stdio stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadOutcome {
    /// A complete frame (without the trailing newline).
    Frame(Vec<u8>),
    /// A frame exceeded the cap; it was drained and discarded.
    TooLarge,
    /// End of input between frames.
    Eof,
}

/// Read one newline-delimited frame, enforcing `max_bytes`.
///
/// Bytes are consumed incrementally from [`BufRead::fill_buf`], so an
/// arbitrarily long line never grows the buffer past the cap.
pub fn read_frame<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<ReadOutcome> {
    let mut frame: Vec<u8> = Vec::new();
    let mut oversized = false;
    loop {
        let available = match reader.fill_buf() {
            Ok(buffer) => buffer,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            if oversized {
                return Ok(ReadOutcome::TooLarge);
            }
            if frame.is_empty() {
                return Ok(ReadOutcome::Eof);
            }
            return Ok(ReadOutcome::Frame(frame));
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let take = newline.map_or(available.len(), |index| index + 1);
        let content_len = if newline.is_some() { take - 1 } else { take };
        if !oversized {
            if frame.len() + content_len > max_bytes {
                oversized = true;
                frame = Vec::new();
            } else {
                frame.extend_from_slice(&available[..content_len]);
            }
        }
        reader.consume(take);
        if newline.is_some() {
            if oversized {
                return Ok(ReadOutcome::TooLarge);
            }
            return Ok(ReadOutcome::Frame(frame));
        }
    }
}

/// Why a frame could not be decoded into a [`JsonRpcRequest`].
#[derive(Debug, Clone, PartialEq)]
pub enum RequestError {
    /// Answer with this JSON-RPC error object.
    Respond(Value),
    /// The frame was a malformed notification: JSON-RPC forbids replying.
    NoResponse,
}

/// Build the error outcome for a request-shaped message.
///
/// Messages without an `id` member are notifications; a malformed
/// notification is dropped instead of answered.
fn request_error(has_id: bool, id: &Value, error: RpcError) -> RequestError {
    if has_id {
        RequestError::Respond(error_response(id.clone(), &error))
    } else {
        RequestError::NoResponse
    }
}

/// Parse one frame into a request, or produce the JSON-RPC error to answer.
///
/// A frame that is not valid UTF-8 or not valid JSON is answered with a
/// `null`-id parse error (it cannot be classified as a notification). A
/// decoded object without an `id` is a notification, and a malformed
/// notification yields [`RequestError::NoResponse`].
pub fn parse_request(frame: &[u8]) -> Result<JsonRpcRequest, RequestError> {
    let text = match std::str::from_utf8(frame) {
        Ok(text) => text,
        Err(error) => {
            return Err(RequestError::Respond(error_response(
                Value::Null,
                &RpcError::new(
                    codes::PARSE_ERROR,
                    format!("Frame is not valid UTF-8: {error}"),
                ),
            )));
        }
    };
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            return Err(RequestError::Respond(error_response(
                Value::Null,
                &RpcError::new(codes::PARSE_ERROR, format!("Parse error: {error}")),
            )));
        }
    };
    parse_request_value(value)
}

/// Validate an already-decoded JSON value as a JSON-RPC request.
pub fn parse_request_value(value: Value) -> Result<JsonRpcRequest, RequestError> {
    let Value::Object(mut object) = value else {
        return Err(RequestError::Respond(error_response(
            Value::Null,
            &RpcError::new(codes::INVALID_REQUEST, "Request must be a JSON object"),
        )));
    };
    let has_id = object.contains_key("id");
    let id = object.remove("id");
    let id_for_error = id.clone().unwrap_or(Value::Null);
    match object.get("jsonrpc") {
        Some(version) if version == "2.0" => {}
        Some(_) => {
            return Err(request_error(
                has_id,
                &id_for_error,
                RpcError::new(codes::INVALID_REQUEST, "jsonrpc must be \"2.0\""),
            ));
        }
        None => {
            return Err(request_error(
                has_id,
                &id_for_error,
                RpcError::new(
                    codes::INVALID_REQUEST,
                    "Request is missing \"jsonrpc\": \"2.0\"",
                ),
            ));
        }
    }
    let Some(Value::String(method)) = object.remove("method") else {
        return Err(request_error(
            has_id,
            &id_for_error,
            RpcError::new(codes::INVALID_REQUEST, "Request is missing a method name"),
        ));
    };
    let params = object.remove("params").unwrap_or_else(|| json!({}));
    if !matches!(params, Value::Object(_) | Value::Array(_)) {
        return Err(request_error(
            has_id,
            &id_for_error,
            RpcError::new(codes::INVALID_REQUEST, "params must be an object or array"),
        ));
    }
    Ok(JsonRpcRequest { id, method, params })
}

/// Build a successful JSON-RPC response.
pub fn success_response(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// Build a JSON-RPC error response.
pub fn error_response(id: Value, error: &RpcError) -> Value {
    let mut payload = json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": error.code, "message": error.message},
    });
    if let Some(data) = &error.data {
        payload["error"]["data"] = data.clone();
    }
    payload
}

/// Append one compact JSON frame plus a newline to `out`.
pub fn encode_frame(out: &mut Vec<u8>, value: &Value) -> Result<(), serde_json::Error> {
    serde_json::to_writer(&mut *out, value)?;
    out.push(b'\n');
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn error_of(result: Result<JsonRpcRequest, RequestError>) -> Value {
        match result.unwrap_err() {
            RequestError::Respond(error) => error,
            RequestError::NoResponse => panic!("expected an error response"),
        }
    }

    #[test]
    fn reads_newline_delimited_frames_and_crlf() {
        let data = b"{\"a\":1}\r\n{\"b\":2}\n";
        let mut cursor = Cursor::new(data);
        assert_eq!(
            read_frame(&mut cursor, MAX_FRAME_BYTES).unwrap(),
            ReadOutcome::Frame(b"{\"a\":1}\r".to_vec())
        );
        assert_eq!(
            read_frame(&mut cursor, MAX_FRAME_BYTES).unwrap(),
            ReadOutcome::Frame(b"{\"b\":2}".to_vec())
        );
        assert_eq!(
            read_frame(&mut cursor, MAX_FRAME_BYTES).unwrap(),
            ReadOutcome::Eof
        );
    }

    #[test]
    fn trailing_frame_without_newline_is_returned_then_eof() {
        let mut cursor = Cursor::new(b"{\"a\":1}");
        assert_eq!(
            read_frame(&mut cursor, MAX_FRAME_BYTES).unwrap(),
            ReadOutcome::Frame(b"{\"a\":1}".to_vec())
        );
        assert_eq!(
            read_frame(&mut cursor, MAX_FRAME_BYTES).unwrap(),
            ReadOutcome::Eof
        );
    }

    #[test]
    fn oversized_frame_is_drained_and_reported() {
        let mut cursor = Cursor::new(b"0123456789\nok\n");
        assert_eq!(read_frame(&mut cursor, 4).unwrap(), ReadOutcome::TooLarge);
        assert_eq!(
            read_frame(&mut cursor, 4).unwrap(),
            ReadOutcome::Frame(b"ok".to_vec())
        );
    }

    #[test]
    fn frame_at_the_cap_is_accepted() {
        let mut cursor = Cursor::new(b"1234\n");
        assert_eq!(
            read_frame(&mut cursor, 4).unwrap(),
            ReadOutcome::Frame(b"1234".to_vec())
        );
    }

    #[test]
    fn oversized_frame_without_newline_at_eof_is_reported() {
        let mut cursor = Cursor::new(b"0123456789");
        assert_eq!(read_frame(&mut cursor, 4).unwrap(), ReadOutcome::TooLarge);
        assert_eq!(read_frame(&mut cursor, 4).unwrap(), ReadOutcome::Eof);
    }

    #[test]
    fn parses_requests_and_notifications() {
        let request = parse_request(br#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#).unwrap();
        assert_eq!(request.id, Some(json!(7)));
        assert_eq!(request.method, "ping");
        assert!(!request.is_notification());

        let notification =
            parse_request(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap();
        assert!(notification.is_notification());
    }

    #[test]
    fn rejects_wrong_or_missing_jsonrpc_version_and_missing_method() {
        let error = error_of(parse_request(
            br#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
        ));
        assert_eq!(error["error"]["code"], json!(codes::INVALID_REQUEST));
        assert_eq!(error["id"], json!(1));

        let error = error_of(parse_request(br#"{"id":1,"method":"ping"}"#));
        assert_eq!(error["error"]["code"], json!(codes::INVALID_REQUEST));
        assert_eq!(error["id"], json!(1));

        let error = error_of(parse_request(br#"{"jsonrpc":"2.0","id":2}"#));
        assert_eq!(error["error"]["code"], json!(codes::INVALID_REQUEST));
    }

    #[test]
    fn malformed_notifications_are_not_answered() {
        assert_eq!(
            parse_request(br#"{"jsonrpc":"1.0","method":"notifications/initialized"}"#)
                .unwrap_err(),
            RequestError::NoResponse
        );
        assert_eq!(
            parse_request(br#"{"jsonrpc":"2.0"}"#).unwrap_err(),
            RequestError::NoResponse
        );
        // A present (even null) id makes it a request, so errors are answered.
        let error = error_of(parse_request(br#"{"jsonrpc":"2.0","id":null}"#));
        assert_eq!(error["error"]["code"], json!(codes::INVALID_REQUEST));
        assert_eq!(error["id"], Value::Null);
    }

    #[test]
    fn malformed_json_and_non_object_are_rejected() {
        let error = error_of(parse_request(b"not json"));
        assert_eq!(error["error"]["code"], json!(codes::PARSE_ERROR));
        assert_eq!(error["id"], Value::Null);

        let error = error_of(parse_request(b"[1,2,3]"));
        assert_eq!(error["error"]["code"], json!(codes::INVALID_REQUEST));
    }

    #[test]
    fn invalid_utf8_is_a_parse_error() {
        let error = error_of(parse_request(&[0xff, 0xfe]));
        assert_eq!(error["error"]["code"], json!(codes::PARSE_ERROR));
    }

    #[test]
    fn encodes_compact_single_line_frames() {
        let mut out = Vec::new();
        encode_frame(&mut out, &json!({"a": 1, "b": [2, 3]})).unwrap();
        assert_eq!(out, b"{\"a\":1,\"b\":[2,3]}\n");
    }
}
