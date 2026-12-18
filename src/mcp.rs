//! Optional, read-only Model Context Protocol bridge.
//!
//! This is deliberately a tiny newline-delimited JSON-RPC 2.0 server over
//! stdio. It exposes only project inspection tools and never writes files,
//! runs expressions, launches OFX plugins or opens sockets.

use crate::model::{NodeId, Project, Value};
use serde_json::{json, Value as Json};
use std::io::{self, BufRead, Write};

const PROTOCOL_VERSION: &str = "2024-11-05";

fn ok(id: Json, result: Json) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

fn err(id: Json, code: i64, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
    .to_string()
}

fn tool_text(content: String) -> Json {
    json!({ "content": [{ "type": "text", "text": content }] })
}

fn node_json(id: NodeId, project: &Project) -> Option<Json> {
    let node = project.graph.node(id)?;
    let params: Vec<Json> = node
        .params
        .iter()
        .map(|p| {
            let value = match &p.value {
                Value::Float(v) => json!(v),
                Value::Int(v) => json!(v),
                Value::Bool(v) => json!(v),
                Value::Enum(v) => json!(v),
                Value::Color(v) => json!(v),
                Value::Vec2(v) => json!(v),
                Value::Text(v) => json!(v),
                Value::Points(v) => json!(v.iter().map(|p| p.pos).collect::<Vec<_>>()),
            };
            json!({
                "key": p.key,
                "label": p.label,
                "value": value,
                "group": p.group,
                "animated": p.is_animated(),
                "expression": p.expression,
            })
        })
        .collect();
    Some(json!({
        "id": node.id,
        "name": node.name,
        "class": node.kind.class_name(),
        "category": node.kind.category().name(),
        "inputs": node.input_labels(),
        "bypassed": node.bypass,
        "params": params,
    }))
}

fn tool_list() -> Json {
    json!({
        "tools": [
            {
                "name": "noda.ping",
                "description": "Check that the Noda read-only MCP bridge is live.",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "noda.get_project",
                "description": "Return project format, frame range and graph size.",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "noda.list_nodes",
                "description": "List node ids, names and classes in the current project.",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "noda.get_node",
                "description": "Return one node's public parameters. Requires an id argument.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "id": { "type": "integer" } },
                    "required": ["id"]
                }
            }
        ]
    })
}

fn call_tool(name: &str, args: &Json, project: &Project) -> Result<Json, String> {
    let result = match name {
        "noda.ping" => json!({ "ok": true, "product": "Noda", "scope": "read-only" }),
        "noda.get_project" => json!({
            "width": project.format.width,
            "height": project.format.height,
            "fps": project.format.fps,
            "start": project.format.start,
            "end": project.format.end,
            "frame": project.current_frame,
            "viewer": project.viewer,
            "nodes": project.graph.nodes.len(),
        }),
        "noda.list_nodes" => json!({
            "nodes": project.graph.nodes.iter().map(|n| json!({
                "id": n.id,
                "name": n.name,
                "class": n.kind.class_name(),
                "category": n.kind.category().name(),
            })).collect::<Vec<_>>(),
        }),
        "noda.get_node" => {
            let id = args
                .get("id")
                .and_then(Json::as_u64)
                .ok_or("id must be a positive integer")? as NodeId;
            json!({ "node": node_json(id, project).ok_or("node not found")? })
        }
        other => return Err(format!("unknown tool: {}", other)),
    };
    Ok(tool_text(serde_json::to_string_pretty(&result).unwrap_or_default()))
}

/// Handle one newline-delimited JSON-RPC request. Returns `None` for
/// notifications, which must not receive a response.
pub fn handle_line(line: &str, project: &Project) -> Option<String> {
    let request: Json = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(err(Json::Null, -32700, "parse error")),
    };
    let id = request.get("id").cloned().unwrap_or(Json::Null);
    let method = request.get("method").and_then(Json::as_str).unwrap_or("");
    if id.is_null() {
        return None;
    }
    match method {
        "initialize" => Some(ok(
            id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "noda", "version": env!("CARGO_PKG_VERSION") },
            }),
        )),
        "ping" => Some(ok(id, json!({}))),
        "tools/list" => Some(ok(id, tool_list())),
        "tools/call" => {
            let name = request
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Json::as_str)
                .unwrap_or("");
            let args = request
                .get("params")
                .and_then(|p| p.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(name, &args, project) {
                Ok(result) => Some(ok(id, result)),
                Err(message) => Some(err(id, -32602, &message)),
            }
        }
        _ => Some(err(id, -32601, &format!("unknown method: {}", method))),
    }
}

/// Serve the read-only bridge on stdin/stdout until EOF.
pub fn serve(project: &Project) -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(&line, project) {
            writeln!(stdout, "{}", response)?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_advertises_only_tools() {
        let project = Project::default();
        let response = handle_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            &project,
        )
        .unwrap();
        let value: Json = serde_json::from_str(&response).unwrap();
        assert_eq!(value["result"]["serverInfo"]["name"], "noda");
        assert!(value["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn tools_are_read_only() {
        let project = Project::default();
        let response = handle_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
            &project,
        )
        .unwrap();
        let value: Json = serde_json::from_str(&response).unwrap();
        let tools = value["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().all(|t| {
            let name = t["name"].as_str().unwrap_or("");
            name.starts_with("noda.get_") || name == "noda.list_nodes" || name == "noda.ping"
        }));
    }

    #[test]
    fn unknown_tool_returns_an_error() {
        let project = Project::default();
        let response = handle_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"noda.save_project","arguments":{}}}"#,
            &project,
        )
        .unwrap();
        let value: Json = serde_json::from_str(&response).unwrap();
        assert!(value["error"]["message"].as_str().unwrap().contains("unknown tool"));
    }
}
