//! Machine-readable self-description of the MCP surface.
//!
//! `mathmind-mcp schema` prints one compact JSON document describing every
//! tool (with its input and output schemas), every guided prompt (with its
//! arguments and defaults), and every read-only resource. Agents use it to
//! introspect the server without issuing a single JSON-RPC request.

use serde_json::{Value, json};

use crate::tools::{ToolHandler, tool_specs};

fn tool_kind(handler: ToolHandler) -> &'static str {
    match handler {
        ToolHandler::Operator(_) => "operator",
        ToolHandler::BatchInvestigate
        | ToolHandler::VerifyAndStore
        | ToolHandler::BatchVerifyLean => "composite",
        _ => "service",
    }
}

/// Compact description of all 23 tools, 4 prompts, and 2 resources.
pub fn schema_document() -> Value {
    let tools: Vec<Value> = tool_specs()
        .into_iter()
        .map(|spec| {
            let mut entry = json!({
                "name": spec.name,
                "title": spec.title,
                "description": spec.description,
                "kind": tool_kind(spec.handler),
                "inputSchema": spec.input_schema,
            });
            if let Some(output_schema) = spec.output_schema() {
                entry["outputSchema"] = output_schema;
            }
            entry
        })
        .collect();

    let prompts: Vec<Value> = crate::prompts::prompt_specs()
        .into_iter()
        .map(|spec| {
            let arguments: Vec<Value> = spec
                .arguments
                .iter()
                .map(|argument| {
                    let mut entry = json!({
                        "name": argument.name,
                        "description": argument.description,
                        "required": argument.required,
                    });
                    if let Some(default) = argument.default {
                        entry["default"] = json!(default);
                    }
                    entry
                })
                .collect();
            json!({
                "name": spec.name,
                "title": spec.title,
                "description": spec.description,
                "arguments": arguments,
            })
        })
        .collect();

    let resources = crate::resources::resource_list_json()["resources"].clone();
    let resource_count = resources.as_array().map_or(0, Vec::len);

    json!({
        "server": {
            "name": crate::SERVER_NAME,
            "title": crate::SERVER_TITLE,
            "version": crate::SERVER_VERSION,
        },
        "protocol": {
            "supported_versions": crate::SUPPORTED_PROTOCOL_VERSIONS,
            "latest": crate::LATEST_PROTOCOL_VERSION,
        },
        "counts": {
            "tools": tools.len(),
            "prompts": prompts.len(),
            "resources": resource_count,
        },
        "tools": tools,
        "prompts": prompts,
        "resources": resources,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_document_covers_the_whole_surface() {
        let document = schema_document();
        assert_eq!(document["counts"]["tools"], json!(23));
        assert_eq!(document["counts"]["prompts"], json!(4));
        assert_eq!(document["counts"]["resources"], json!(2));
        assert_eq!(document["tools"].as_array().unwrap().len(), 23);
        assert_eq!(document["prompts"].as_array().unwrap().len(), 4);
        assert_eq!(document["resources"].as_array().unwrap().len(), 2);
        for tool in document["tools"].as_array().unwrap() {
            assert!(tool["inputSchema"].is_object());
            assert!(tool["outputSchema"].is_object());
            assert!(matches!(
                tool["kind"].as_str(),
                Some("operator" | "service" | "composite")
            ));
        }
        let operators = document["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|tool| tool["kind"] == json!("operator"))
            .count();
        assert_eq!(operators, 11);
        let composites = document["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|tool| tool["kind"] == json!("composite"))
            .count();
        assert_eq!(composites, 3);
        assert!(
            document["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["name"] == json!("batch_verify_lean")
                    && tool["outputSchema"].is_object())
        );
    }

    #[test]
    fn schema_document_serializes_to_a_single_compact_line() {
        let text = serde_json::to_string(&schema_document()).unwrap();
        assert!(!text.contains('\n'));
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["server"]["name"], json!(crate::SERVER_NAME));
    }
}
