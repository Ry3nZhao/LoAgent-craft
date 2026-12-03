//! Small pieces for answering the agent's MCP requests in an interface: recognising a
//! `tools/call`, and writing a tool's answer or error as the JSON-RPC response.
//!
//! An interface hands most requests to its app's own MCP server; it looks at a call itself when
//! it has to do something first (read the files the call names through loagentd) or after (turn
//! the answer into an error when writing the file it produced failed).
//!
//! The app's backend can also call the interface's own methods through loagentd (host
//! interface 2, `loagent/ui.request`): they arrive on the same link as JSON-RPC requests whose
//! method is not MCP's ([`ui_request`]); the interface answers with [`result_reply`] or
//! [`error_reply`].

use serde_json::{Value, json};

/// A `tools/call` request.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// The JSON-RPC id the answer must carry.
    pub id: Value,
    /// The tool's name, as the app's server lists it (without LoAgent's prefix).
    pub name: String,
    /// Its arguments (an empty object when the request has none).
    pub arguments: Value,
}

/// The `tools/call` request in `line`, if it is one.
pub fn tool_call(line: &str) -> Option<ToolCall> {
    let msg: Value = serde_json::from_str(line).ok()?;
    if msg.get("method")?.as_str()? != "tools/call" {
        return None;
    }
    let params = msg.get("params")?;
    Some(ToolCall {
        id: msg.get("id")?.clone(),
        name: params.get("name")?.as_str()?.to_owned(),
        arguments: params
            .get("arguments")
            .filter(|a| a.is_object())
            .cloned()
            .unwrap_or_else(|| json!({})),
    })
}

/// A request from the app's backend for one of the interface's own methods (anything that is
/// not MCP: `initialize`, `ping`, `tools/*`, `notifications/*`…).
#[derive(Debug, Clone, PartialEq)]
pub struct UiCall {
    pub id: Value,
    pub method: String,
    pub params: Value,
}

/// The backend's request in `line`, if it is one.
pub fn ui_request(line: &str) -> Option<UiCall> {
    let msg: Value = serde_json::from_str(line).ok()?;
    let method = msg.get("method")?.as_str()?;
    let id = msg.get("id").filter(|i| !i.is_null())?.clone();
    let mcp = matches!(method, "initialize" | "ping")
        || [
            "tools/",
            "notifications/",
            "resources/",
            "prompts/",
            "completion/",
            "logging/",
        ]
        .iter()
        .any(|p| method.starts_with(p));
    if mcp {
        return None;
    }
    Some(UiCall {
        id,
        method: method.to_owned(),
        params: msg.get("params").cloned().unwrap_or(Value::Null),
    })
}

/// The MCP part an interface that takes no tool calls answers itself: `initialize` without the
/// tools capability (so loagentd leaves the agent's calls with the app's backend, which reaches
/// the interface with `loagent/ui.request`) and `ping`. `None` for anything else.
pub fn interface_only_reply(line: &str, name: &str) -> Option<String> {
    let msg: Value = serde_json::from_str(line).ok()?;
    let id = msg.get("id").filter(|i| !i.is_null())?;
    match msg.get("method")?.as_str()? {
        "initialize" => Some(result_reply(
            id,
            &json!({
                "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {},
                "serverInfo": {"name": name, "version": env!("CARGO_PKG_VERSION")},
            }),
        )),
        "ping" => Some(result_reply(id, &json!({}))),
        _ => None,
    }
}

/// The editor methods an app's backend calls through loagentd to keep a file-based editor in
/// step with its tools (`loagent_app_sdk::bridge`).
pub mod editor {
    /// `{}` → `{ files: [{ path, dirty }] }`.
    pub const FILES: &str = "editor.files";
    /// `{ path }` → `{ saved }`: written when it had unsaved changes.
    pub const FLUSH: &str = "editor.flush";
    /// `{ path }` → `{ reloaded }`: opened again from disk.
    pub const RELOAD: &str = "editor.reload";
}

/// The answer to a [`UiCall`].
pub fn result_reply(id: &Value, result: &Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

/// A [`UiCall`] the interface cannot answer (`-32601` for a method it does not have).
pub fn error_reply(id: &Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

/// The response to a `tools/call`: one text block, an error when `is_error`.
pub fn tool_reply(id: &Value, text: &str, is_error: bool) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {"content": [{"type": "text", "text": text}], "isError": is_error},
    })
    .to_string()
}

/// The response to a `tools/call` that shows a picture: the PNG (base64) and a text block with
/// `info` (its size, where it was written), as the Craft MCP servers answer `screenshot`.
pub fn image_reply(id: &Value, png_base64: &str, info: &Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {"content": [
            {"type": "image", "data": png_base64, "mimeType": "image/png"},
            {"type": "text", "text": info.to_string()},
        ], "isError": false},
    })
    .to_string()
}

/// `reply` (the response a server gave to a `tools/call`) made into a tool error saying `error`,
/// with the same id. Used when the call succeeded in the editor but what it produced could not
/// be written.
pub fn into_tool_error(reply: &str, error: &str) -> String {
    let id = serde_json::from_str::<Value>(reply)
        .ok()
        .and_then(|v| v.get("id").cloned())
        .unwrap_or(Value::Null);
    tool_reply(&id, error, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_the_handshake_without_tools() {
        let r = interface_only_reply(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            "pdf-ui",
        )
        .unwrap_or_default();
        let v: Value = serde_json::from_str(&r).unwrap_or_default();
        assert_eq!(v["result"]["serverInfo"]["name"], "pdf-ui");
        assert!(v["result"]["capabilities"].get("tools").is_none());
        assert!(interface_only_reply(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#, "x").is_some());
        assert!(
            interface_only_reply(
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                "x"
            )
            .is_none()
        );
        assert!(
            interface_only_reply(r#"{"jsonrpc":"2.0","id":3,"method":"editor.files"}"#, "x")
                .is_none()
        );
    }

    #[test]
    fn recognises_tool_calls() {
        let call = tool_call(
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"open","arguments":{"path":"a"}}}"#,
        )
        .unwrap_or_else(|| unreachable!("a tool call"));
        assert_eq!(call.id, json!(7));
        assert_eq!(call.name, "open");
        assert_eq!(call.arguments, json!({"path": "a"}));
        let bare = tool_call(r#"{"id":"x","method":"tools/call","params":{"name":"list"}}"#)
            .unwrap_or_else(|| unreachable!("a tool call"));
        assert_eq!(bare.arguments, json!({}));
        for other in [
            r#"{"id":1,"method":"tools/list"}"#,
            r#"{"method":"tools/call","params":{"name":"x"}}"#,
            "not json",
        ] {
            assert!(tool_call(other).is_none(), "{other}");
        }
    }

    #[test]
    fn recognises_requests_from_the_backend() {
        let call =
            ui_request(r#"{"jsonrpc":"2.0","id":4,"method":"pdf/apply","params":{"op":"rotate"}}"#)
                .unwrap_or_else(|| unreachable!("a backend request"));
        assert_eq!((call.id, call.method.as_str()), (json!(4), "pdf/apply"));
        assert_eq!(call.params, json!({"op": "rotate"}));
        for other in [
            r#"{"id":1,"method":"tools/call","params":{}}"#,
            r#"{"id":1,"method":"initialize"}"#,
            r#"{"method":"pdf/apply"}"#,
            "not json",
        ] {
            assert!(ui_request(other).is_none(), "{other}");
        }
        let ok: Value = serde_json::from_str(&result_reply(&json!(4), &json!({"done": true})))
            .unwrap_or_default();
        assert_eq!(ok["result"]["done"], json!(true));
        let err: Value = serde_json::from_str(&error_reply(&json!(4), -32601, "no such method"))
            .unwrap_or_default();
        assert_eq!(err["error"]["code"], json!(-32601));
    }

    #[test]
    fn writes_replies_and_errors() {
        let ok = tool_reply(&json!(3), "done", false);
        let v: Value = serde_json::from_str(&ok).unwrap_or_default();
        assert_eq!(v["id"], json!(3));
        assert_eq!(v["result"]["isError"], json!(false));
        assert_eq!(v["result"]["content"][0]["text"], json!("done"));
        let failed: Value =
            serde_json::from_str(&into_tool_error(&ok, "disk full")).unwrap_or_default();
        assert_eq!(failed["id"], json!(3));
        assert_eq!(failed["result"]["isError"], json!(true));
        assert_eq!(failed["result"]["content"][0]["text"], json!("disk full"));
        let image: Value = serde_json::from_str(&image_reply(
            &json!("s1"),
            "iVBOR",
            &json!({"width": 2, "height": 1}),
        ))
        .unwrap_or_default();
        assert_eq!(image["id"], json!("s1"));
        assert_eq!(image["result"]["content"][0]["type"], json!("image"));
        assert_eq!(image["result"]["content"][0]["data"], json!("iVBOR"));
        let info: Value = image["result"]["content"][1]["text"]
            .as_str()
            .and_then(|t| serde_json::from_str(t).ok())
            .unwrap_or_default();
        assert_eq!(info, json!({"width": 2, "height": 1}));
    }
}
