//! Model Context Protocol bridge for Noda.
//!
//! Two modes share the same JSON-RPC tool surface:
//!
//! * `noda --mcp <file.noda>` serves a read-only snapshot over stdio. This is
//!   the original compatibility mode and never opens a socket.
//! * The GUI starts a loopback-only Streamable HTTP endpoint when the MCP
//!   control server is enabled in Preferences. Tool calls are queued to the UI
//!   thread, which is the only thread allowed to mutate a `Project`.
//!
//! `noda --mcp-attach [port]` is a stdio bridge to that local endpoint. It
//! lets desktop MCP clients launch Noda as a stdio server while the real work
//! happens in the already-open GUI.

use crate::model::{NodeId, Param, Preferences, Project, Value};
use serde_json::{json, Value as Json};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PROTOCOL_VERSION: &str = "2025-06-18";
pub const DEFAULT_PORT: u16 = crate::model::preferences::DEFAULT_MCP_PORT;
const MAX_HEADER: usize = 16 * 1024;
const MAX_BODY: usize = 2 * 1024 * 1024;
const AUDIT_LIMIT: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Read,
    Edit,
    Files,
    Render,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Files => "files",
            Self::Render => "render",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub scope: Scope,
    pub input: Json,
}

fn empty_input() -> Json {
    json!({ "type": "object", "properties": {} })
}

fn id_arg() -> Json {
    json!({
        "type": "object",
        "properties": { "id": { "type": "integer", "minimum": 1 } },
        "required": ["id"]
    })
}

fn tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "noda.ping",
            description: "Check that the live Noda MCP server is running.",
            scope: Scope::Read,
            input: empty_input(),
        },
        ToolSpec {
            name: "noda.get_project",
            description: "Return format, frame range, current frame and graph size.",
            scope: Scope::Read,
            input: empty_input(),
        },
        ToolSpec {
            name: "noda.list_nodes",
            description: "List node ids, names, classes and positions.",
            scope: Scope::Read,
            input: empty_input(),
        },
        ToolSpec {
            name: "noda.get_node",
            description: "Return one node's class, inputs, bypass state and parameters.",
            scope: Scope::Read,
            input: id_arg(),
        },
        ToolSpec {
            name: "noda.get_selection",
            description: "Return the node ids currently selected in the Node Graph.",
            scope: Scope::Read,
            input: empty_input(),
        },
        ToolSpec {
            name: "noda.get_status",
            description: "Return the current Noda status line.",
            scope: Scope::Read,
            input: empty_input(),
        },
        ToolSpec {
            name: "noda.set_param",
            description: "Set one parameter. Pass keyframe=true to key it at the given frame.",
            scope: Scope::Edit,
            input: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "key": { "type": "string" },
                    "value": {},
                    "frame": { "type": "integer" },
                    "keyframe": { "type": "boolean" }
                },
                "required": ["id", "key", "value"]
            }),
        },
        ToolSpec {
            name: "noda.set_frame",
            description: "Move the playhead without creating an undo step.",
            scope: Scope::Edit,
            input: json!({
                "type": "object",
                "properties": { "frame": { "type": "integer" } },
                "required": ["frame"]
            }),
        },
        ToolSpec {
            name: "noda.add_node",
            description: "Add a node by class name, for example Grade, Blur or Viewer.",
            scope: Scope::Edit,
            input: json!({
                "type": "object",
                "properties": {
                    "class": { "type": "string" },
                    "name": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" }
                },
                "required": ["class"]
            }),
        },
        ToolSpec {
            name: "noda.remove_node",
            description: "Remove a node and its wires. Requires confirmation by default.",
            scope: Scope::Edit,
            input: id_arg(),
        },
        ToolSpec {
            name: "noda.connect",
            description: "Connect one node's output into a numbered input slot.",
            scope: Scope::Edit,
            input: json!({
                "type": "object",
                "properties": {
                    "from": { "type": "integer", "minimum": 1 },
                    "to": { "type": "integer", "minimum": 1 },
                    "slot": { "type": "integer", "minimum": 0 }
                },
                "required": ["from", "to", "slot"]
            }),
        },
        ToolSpec {
            name: "noda.disconnect",
            description: "Clear one input slot.",
            scope: Scope::Edit,
            input: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "integer", "minimum": 1 },
                    "slot": { "type": "integer", "minimum": 0 }
                },
                "required": ["to", "slot"]
            }),
        },
        ToolSpec {
            name: "noda.set_bypass",
            description: "Bypass or enable a node.",
            scope: Scope::Edit,
            input: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "bypass": { "type": "boolean" }
                },
                "required": ["id", "bypass"]
            }),
        },
        ToolSpec {
            name: "noda.rename_node",
            description: "Rename a node.",
            scope: Scope::Edit,
            input: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "name": { "type": "string" }
                },
                "required": ["id", "name"]
            }),
        },
        ToolSpec {
            name: "noda.set_viewer",
            description: "Point the Viewer at a node.",
            scope: Scope::Edit,
            input: id_arg(),
        },
        ToolSpec {
            name: "noda.undo",
            description: "Undo the last project edit.",
            scope: Scope::Edit,
            input: empty_input(),
        },
        ToolSpec {
            name: "noda.redo",
            description: "Redo the last undone project edit.",
            scope: Scope::Edit,
            input: empty_input(),
        },
        ToolSpec {
            name: "noda.save_project",
            description: "Save the live project. A path argument overrides the current file.",
            scope: Scope::Files,
            input: json!({
                "type": "object",
                "properties": { "path": { "type": "string" } }
            }),
        },
        ToolSpec {
            name: "noda.render_node",
            description: "Render a node at a frame and optionally write a PNG.",
            scope: Scope::Render,
            input: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "minimum": 1 },
                    "frame": { "type": "integer" },
                    "scale": { "type": "number", "minimum": 0.01, "maximum": 1.0 },
                    "path": { "type": "string" }
                }
            }),
        },
    ]
}

pub fn tool_scope(name: &str) -> Option<Scope> {
    tool_specs()
        .into_iter()
        .find(|t| t.name == name)
        .map(|t| t.scope)
}

fn tool_list() -> Json {
    let tools: Vec<Json> = tool_specs()
        .into_iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "inputSchema": t.input,
                "annotations": {
                    "readOnlyHint": t.scope == Scope::Read,
                    "destructiveHint": matches!(t.scope, Scope::Edit | Scope::Files)
                }
            })
        })
        .collect();
    json!({ "tools": tools })
}

pub fn ok(id: Json, result: Json) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

pub fn err(id: Json, code: i64, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
    .to_string()
}

pub fn tool_text(content: String) -> Json {
    json!({ "content": [{ "type": "text", "text": content }] })
}

fn request_id(request: &Json) -> Json {
    request.get("id").cloned().unwrap_or(Json::Null)
}

fn local_request(request: &Json) -> Option<String> {
    let id = request_id(request);
    let method = request.get("method").and_then(Json::as_str).unwrap_or("");
    match method {
        "initialize" => Some(ok(
            id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": {
                    "name": "noda",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": "Noda asks for confirmation before most project edits. Read tools are safe to call at any time."
            }),
        )),
        "ping" => Some(ok(id, json!({}))),
        "tools/list" => Some(ok(id, tool_list())),
        "notifications/initialized" | "notifications/cancelled" => None,
        _ => None,
    }
}

pub fn node_json(id: NodeId, project: &Project) -> Option<Json> {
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

fn snapshot_call(name: &str, args: &Json, project: &Project) -> Result<Json, String> {
    let result = match name {
        "noda.ping" => json!({ "ok": true, "product": "Noda", "scope": "live" }),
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
                "pos": n.pos,
            })).collect::<Vec<_>>(),
        }),
        "noda.get_node" => {
            let id = arg_id(args, "id")?;
            json!({ "node": node_json(id, project).ok_or("node not found")? })
        }
        other => return Err(format!("unknown tool: {other}")),
    };
    Ok(tool_text(serde_json::to_string_pretty(&result).unwrap_or_default()))
}

pub fn arg_id(args: &Json, key: &str) -> Result<NodeId, String> {
    args.get(key)
        .and_then(Json::as_u64)
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("{key} must be a positive integer"))
}

pub fn arg_i32(args: &Json, key: &str) -> Result<i32, String> {
    args.get(key)
        .and_then(Json::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| format!("{key} must be an integer"))
}

pub fn arg_f32(args: &Json, key: &str) -> Result<f32, String> {
    args.get(key)
        .and_then(Json::as_f64)
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("{key} must be a finite number"))
}

pub fn arg_str<'a>(args: &'a Json, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| format!("{key} must be a string"))
}

fn raw_f32(input: &Json) -> Result<f32, String> {
    input
        .as_f64()
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .ok_or_else(|| "value must be a finite number".to_string())
}

fn raw_i32(input: &Json) -> Result<i32, String> {
    input
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| "value must be an integer".to_string())
}

/// Convert a JSON value into the parameter's existing value type.
pub fn parse_param_value(param: &Param, input: &Json) -> Result<Value, String> {
    let converted = match &param.value {
        Value::Float(_) => Value::Float(raw_f32(input)?),
        Value::Int(_) => Value::Int(raw_i32(input)?),
        Value::Bool(_) => Value::Bool(
            input
                .as_bool()
                .ok_or_else(|| "value must be a boolean".to_string())?,
        ),
        Value::Enum(_) => {
            if let Some(text) = input.as_str() {
                let index = param
                    .options
                    .iter()
                    .position(|option| option.eq_ignore_ascii_case(text))
                    .ok_or_else(|| format!("unknown option {text:?}"))?;
                Value::Enum(index)
            } else {
                let index = raw_i32(input)?;
                if index < 0 || index as usize >= param.options.len() {
                    return Err("enum index is out of range".into());
                }
                Value::Enum(index as usize)
            }
        }
        Value::Color(_) => {
            let array = input
                .as_array()
                .ok_or_else(|| "colour value must be an array of four numbers".to_string())?;
            if array.len() != 4 || array.iter().any(|v| !v.is_number()) {
                return Err("colour value must be an array of four numbers".into());
            }
            let mut colour = [0.0f32; 4];
            for (slot, value) in colour.iter_mut().zip(array) {
                *slot = value
                    .as_f64()
                    .map(|v| v as f32)
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| "colour channels must be finite numbers".to_string())?;
            }
            Value::Color(colour)
        }
        Value::Vec2(_) => {
            let array = input
                .as_array()
                .ok_or_else(|| "vector value must be an array of two numbers".to_string())?;
            if array.len() != 2 || array.iter().any(|v| !v.is_number()) {
                return Err("vector value must be an array of two numbers".into());
            }
            let mut vector = [0.0f32; 2];
            for (slot, value) in vector.iter_mut().zip(array) {
                *slot = value
                    .as_f64()
                    .map(|v| v as f32)
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| "vector components must be finite numbers".to_string())?;
            }
            Value::Vec2(vector)
        }
        Value::Text(_) => Value::Text(
            input
                .as_str()
                .ok_or_else(|| "text value must be a string".to_string())?
                .to_string(),
        ),
        Value::Points(_) => return Err("point parameters cannot be edited over MCP".into()),
    };
    Ok(converted)
}

/// Handle one read-only stdio request against a project snapshot.
pub fn handle_line(line: &str, project: &Project) -> Option<String> {
    let request: Json = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(err(Json::Null, -32700, "parse error")),
    };
    let id = request_id(&request);
    if let Some(response) = local_request(&request) {
        return Some(response);
    }
    let method = request.get("method").and_then(Json::as_str).unwrap_or("");
    match method {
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
            match snapshot_call(name, &args, project) {
                Ok(result) => Some(ok(id, result)),
                Err(message) => Some(err(id, -32602, &message)),
            }
        }
        _ => Some(err(id, -32601, &format!("unknown method: {method}"))),
    }
}

/// Read-only project-snapshot bridge over stdio.
pub fn serve(project: &Project) -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(&line, project) {
            writeln!(stdout, "{response}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct McpCommand {
    pub id: Json,
    pub name: String,
    pub args: Json,
    pub reply: Sender<String>,
}

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

fn read_request(stream: &mut TcpStream) -> io::Result<Option<HttpRequest>> {
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    while header.len() < MAX_HEADER {
        if stream.read(&mut byte)? == 0 {
            return Ok(None);
        }
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let head = String::from_utf8_lossy(&header);
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if length > MAX_BODY {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "MCP body too large"));
    }
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body)?;
    Ok(Some(HttpRequest {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }))
}

fn write_response(stream: &mut TcpStream, status: &str, body: &str) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn handle_connection(
    mut stream: TcpStream,
    token: String,
    commands: Sender<McpCommand>,
    stop: Arc<AtomicBool>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let request = match read_request(&mut stream) {
        Ok(Some(request)) => request,
        Ok(None) => return,
        Err(_) => {
            let _ = write_response(
                &mut stream,
                "400 Bad Request",
                &err(Json::Null, -32700, "malformed HTTP request"),
            );
            return;
        }
    };
    if request.path != "/mcp" && request.path != "/" {
        let _ = write_response(&mut stream, "404 Not Found", &err(Json::Null, -32000, "not found"));
        return;
    }
    if !token.is_empty() {
        let expected = format!("Bearer {token}");
        if request.headers.get("authorization").map(String::as_str) != Some(expected.as_str()) {
            let _ = write_response(
                &mut stream,
                "401 Unauthorized",
                &err(Json::Null, -32001, "MCP token required"),
            );
            return;
        }
    }
    if request.method != "POST" {
        let _ = write_response(
            &mut stream,
            "405 Method Not Allowed",
            &err(Json::Null, -32000, "use POST /mcp"),
        );
        return;
    }
    let json: Json = match serde_json::from_str(&request.body) {
        Ok(json) => json,
        Err(_) => {
            let _ = write_response(
                &mut stream,
                "200 OK",
                &err(Json::Null, -32700, "parse error"),
            );
            return;
        }
    };
    if request_id(&json).is_null() {
        let _ = write_response(&mut stream, "202 Accepted", "");
        return;
    }
    let response = if let Some(local) = local_request(&json) {
        local
    } else if json.get("method").and_then(Json::as_str) == Some("tools/call") {
        let id = request_id(&json);
        let params = json.get("params").cloned().unwrap_or_else(|| json!({}));
        let name = params
            .get("name")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string();
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let (reply_tx, reply_rx) = channel();
        if commands
            .send(McpCommand {
                id: id.clone(),
                name,
                args,
                reply: reply_tx,
            })
            .is_err()
        {
            err(id, -32000, "Noda UI is not running")
        } else if stop.load(Ordering::Relaxed) {
            err(id, -32000, "Noda is shutting down")
        } else {
            match reply_rx.recv_timeout(Duration::from_secs(120)) {
                Ok(response) => response,
                Err(_) => err(id, -32000, "MCP tool call timed out"),
            }
        }
    } else {
        err(
            request_id(&json),
            -32601,
            &format!(
                "unknown method: {}",
                json.get("method").and_then(Json::as_str).unwrap_or("")
            ),
        )
    };
    let _ = write_response(&mut stream, "200 OK", &response);
}

pub struct McpServer {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl McpServer {
    pub fn start(port: u16, token: String) -> Result<(Self, Receiver<McpCommand>), String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
        let bound_port = listener
            .local_addr()
            .map_err(|e| format!("cannot read MCP listener address: {e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("cannot configure MCP listener: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let (commands, receiver) = channel();
        let worker_stop = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("noda-mcp-http".into())
            .spawn(move || {
                while !worker_stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let commands = commands.clone();
                            let stop = Arc::clone(&worker_stop);
                            let token = token.clone();
                            let _ = thread::Builder::new()
                                .name("noda-mcp-request".into())
                                .spawn(move || handle_connection(stream, token, commands, stop));
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(50));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| format!("cannot start MCP server thread: {e}"))?;
        Ok((
            Self {
                stop,
                handle: Some(handle),
                port: bound_port,
            },
            receiver,
        ))
    }

    /// Bound port. Useful with port 0 in integration tests.
    pub fn port(&self) -> u16 {
        self.port
    }
}

fn http_post(port: u16, token: &str, body: &str) -> io::Result<String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    stream.set_read_timeout(Some(Duration::from_secs(150)))?;
    let auth = if token.is_empty() {
        String::new()
    } else {
        format!("Authorization: Bearer {token}\r\n")
    };
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
    let text = String::from_utf8_lossy(&raw);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or(&text);
    Ok(body.trim().to_string())
}

/// Stdio-to-loopback-HTTP bridge for desktop MCP clients.
pub fn attach_stdio(port: u16, token: &str) -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let response = http_post(port, token, &line)?;
        if !response.is_empty() {
            writeln!(stdout, "{response}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

fn audit_path() -> PathBuf {
    Preferences::path()
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("mcp-audit.jsonl")
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Append one MCP audit entry and keep the log bounded.
pub fn audit(tool: &str, args: &Json, decision: &str, outcome: &str) {
    let entry = json!({
        "time_unix": timestamp(),
        "tool": tool,
        "args": args,
        "decision": decision,
        "outcome": outcome,
    });
    let path = audit_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
        let mut file = file;
        let _ = writeln!(file, "{}", entry);
    }
    if let Ok(text) = fs::read_to_string(&path) {
        let lines: Vec<&str> = text.lines().collect();
        if lines.len() > AUDIT_LIMIT {
            let kept = lines[lines.len() - AUDIT_LIMIT..].join("\n");
            let _ = fs::write(&path, format!("{kept}\n"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_advertises_tools_and_current_version() {
        let project = Project::default();
        let response = handle_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            &project,
        )
        .unwrap();
        let value: Json = serde_json::from_str(&response).unwrap();
        assert_eq!(value["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(value["result"]["serverInfo"]["name"], "noda");
        assert_eq!(
            value["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );
        assert!(value["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn tool_list_exposes_live_edit_tools_with_scopes() {
        let tools: Vec<ToolSpec> = tool_specs();
        assert!(tools
            .iter()
            .any(|t| t.name == "noda.set_param" && t.scope == Scope::Edit));
        assert!(tools
            .iter()
            .any(|t| t.name == "noda.save_project" && t.scope == Scope::Files));
        assert!(tools
            .iter()
            .any(|t| t.name == "noda.render_node" && t.scope == Scope::Render));
        assert_eq!(tool_scope("noda.get_node"), Some(Scope::Read));
        assert_eq!(tool_scope("noda.unknown"), None);
    }

    #[test]
    fn read_only_bridge_rejects_edit_calls() {
        let project = Project::default();
        let response = handle_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"noda.save_project","arguments":{}}}"#,
            &project,
        )
        .unwrap();
        let value: Json = serde_json::from_str(&response).unwrap();
        assert!(value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown tool"));
    }

    #[test]
    fn parameter_values_follow_the_knob_type() {
        let node = crate::model::Node::new(
            1,
            crate::model::NodeKind::Grade,
            "Grade1".into(),
            [0.0, 0.0],
        );
        let float = node.param("mix").expect("float knob");
        assert_eq!(
            parse_param_value(float, &json!(0.5)).unwrap(),
            Value::Float(0.5)
        );
        let boolean = node.param("reverse").expect("boolean knob");
        assert_eq!(
            parse_param_value(boolean, &json!(true)).unwrap(),
            Value::Bool(true)
        );
        let colour = node.param("multiply").expect("linear colour knob");
        assert_eq!(
            parse_param_value(colour, &json!([1.0, 1.0, 1.0, 1.0])).unwrap(),
            Value::Color([1.0, 1.0, 1.0, 1.0])
        );
    }

    #[test]
    fn numeric_arguments_must_be_finite() {
        assert!(arg_f32(&json!({ "x": 1.5 }), "x").is_ok());
        assert!(arg_f32(&json!({ "x": null }), "x").is_err());
        assert!(arg_f32(&json!({ "x": "1.5" }), "x").is_err());
    }

    #[test]
    fn raw_parameter_values_follow_the_knob_type() {
        let node = crate::model::Node::new(
            1,
            crate::model::NodeKind::Background,
            "Background1".into(),
            [0.0, 0.0],
        );
        let colour = node.param("color").expect("colour knob");
        assert_eq!(
            parse_param_value(colour, &json!([0.1, 0.2, 0.3, 1.0])).unwrap(),
            Value::Color([0.1, 0.2, 0.3, 1.0])
        );
        assert!(parse_param_value(colour, &json!([0.1, 0.2])).is_err());

        let bool_param = node.param("match").expect("boolean knob");
        assert_eq!(
            parse_param_value(bool_param, &json!(true)).unwrap(),
            Value::Bool(true)
        );
        assert!(parse_param_value(bool_param, &json!("true")).is_err());
    }

    #[test]
    fn loopback_server_queues_tool_calls_and_replies() {
        let (server, commands) = McpServer::start(0, String::new()).unwrap();
        let port = server.port();
        let request = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"noda.ping","arguments":{}}}"#.to_string();
        let client = thread::spawn(move || http_post(port, "", &request).unwrap());
        let command = commands
            .recv_timeout(Duration::from_secs(5))
            .expect("tool call should reach the UI queue");
        assert_eq!(command.name, "noda.ping");
        let id = command.id.clone();
        command
            .reply
            .send(ok(id, tool_text("pong".into())))
            .unwrap();
        let response = client.join().unwrap();
        assert!(response.contains("pong"), "unexpected response: {response}");
    }

    #[test]
    fn loopback_server_rejects_a_wrong_token() {
        let (server, _commands) = McpServer::start(0, "secret".into()).unwrap();
        let request = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let response = http_post(server.port(), "wrong", request).unwrap();
        assert!(
            response.contains("MCP token required"),
            "unexpected response: {response}"
        );
    }
}
