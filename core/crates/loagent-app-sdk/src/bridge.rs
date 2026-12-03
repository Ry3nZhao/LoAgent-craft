//! An existing MCP server, made to work with the app's editor open in LoAgent's window
//! (host interface 2, `loagent/ui.request`; design v3 S3-3).
//!
//! Some apps' tools cannot run in their interface: the MCP server keeps its own documents and
//! reads and writes files (PdfCraft, VectorCraft, PhotoCraft). [`serve_bridged`] puts such a
//! server behind the app socket and, while an interface of the app is open in the workspace,
//! keeps the two in step through the files:
//!
//! - before a tool call, the open editor saves the files the call names that have unsaved
//!   changes (`editor.flush`), so the tool sees what the user sees;
//! - after it, every file open in the editor that the call changed on disk is opened again
//!   there (`editor.reload`), so the user sees what the agent did, and the tool's answer says so.
//!
//! An app can also send a call to the open interface instead ([`Route::Interface`]): LightCraft's
//! commands run in the editor the user sees, whose library is not the backend's.
//!
//! The interface's side (its own methods, answered on its link to loagentd):
//!
//! | Method | Params | Result |
//! |---|---|---|
//! | `editor.files` | — | `{ files: [{ path, dirty }] }`: the workspace files open in it |
//! | `editor.flush` | `{ path }` | `{ saved }`: written to disk when it had unsaved changes |
//! | `editor.reload` | `{ path }` | `{ reloaded }`: the file opened again from disk |
//!
//! With no interface open, every call goes to the server as it is.

use crate::transport::Stream;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use crate::Launch;
use crate::protocol::method;

/// Where a tool call goes while an interface is open.
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    /// To the server, with the editor kept in step through the files.
    Server,
    /// To the open interface's method `method` with `params`; its result is the tool's answer.
    /// Without an open interface the call goes to the server.
    Interface { method: String, params: Value },
}

/// How long the bridge waits for loagentd or the interface.
const WAIT: Duration = Duration::from_secs(120);

/// Ids of the bridge's own requests (to loagentd, and the calls it passes to the server).
const OWN: &str = "bridge-";

type Waiters = Arc<Mutex<HashMap<String, Sender<Value>>>>;

/// One end of a connection, written a whole line at a time.
#[derive(Clone)]
struct Line(Arc<Mutex<Stream>>);

impl Line {
    fn send(&self, v: &Value) -> io::Result<()> {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        s.write_all(format!("{v}\n").as_bytes())?;
        s.flush()
    }
}

struct Bridge {
    root: PathBuf,
    host: Line,
    server: Line,
    waiting: Waiters,
    next: AtomicU64,
}

impl Bridge {
    fn own_id(&self) -> String {
        format!("{OWN}{}", self.next.fetch_add(1, Ordering::Relaxed))
    }

    /// Sends `msg` (a request without its id) on `line` and waits for the answer.
    fn ask(&self, line: &Line, mut msg: Value) -> Result<Value, String> {
        let id = self.own_id();
        let (tx, rx) = channel();
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), tx);
        msg["jsonrpc"] = json!("2.0");
        msg["id"] = json!(id);
        line.send(&msg).map_err(|e| e.to_string())?;
        let answer = rx.recv_timeout(WAIT).map_err(|_| {
            self.waiting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            "no answer".to_owned()
        })?;
        match answer.get("error") {
            Some(e) => Err(e
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_owned()),
            None => Ok(answer.get("result").cloned().unwrap_or(Value::Null)),
        }
    }

    /// A request to loagentd.
    fn host(&self, method: &str, params: Value) -> Result<Value, String> {
        self.ask(&self.host, json!({"method": method, "params": params}))
    }

    /// One of the open interface's methods.
    fn editor(&self, m: &str, params: Value) -> Result<Value, String> {
        self.host(
            method::UI_REQUEST,
            json!({"method": m, "params": params, "root": self.root}),
        )
    }

    fn interface_open(&self) -> bool {
        self.host(method::UI_STATUS, json!({"root": self.root}))
            .ok()
            .and_then(|r| r.get("open").and_then(Value::as_u64))
            .is_some_and(|n| n > 0)
    }

    /// Answers the host's `tools/call` `msg`.
    fn tool_call(&self, msg: &Value, route: &RouteFn) -> Value {
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let name = msg["params"]["name"].as_str().unwrap_or("");
        let args = msg["params"]
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let open = self.interface_open();
        let result = match (open, route(name, &args)) {
            (true, Route::Interface { method, params }) => match self.editor(&method, params) {
                Ok(r) => text_result(&r.to_string(), false),
                Err(e) => text_result(&format!("the open editor: {e}"), true),
            },
            (true, Route::Server) => self.in_step(msg, &args),
            (false, _) => self.pass(msg),
        };
        json!({"jsonrpc": "2.0", "id": id, "result": result})
    }

    /// The server's answer to `msg` (a `tools/call`), or an error result.
    fn pass(&self, msg: &Value) -> Value {
        let mut req = msg.clone();
        if let Some(o) = req.as_object_mut() {
            o.remove("id");
        }
        let answer = self.ask(&self.server, req);
        answer.unwrap_or_else(|e| text_result(&format!("the app's server: {e}"), true))
    }

    /// A server call with the open editor kept in step (see the module's notes).
    fn in_step(&self, msg: &Value, args: &Value) -> Value {
        let files: Vec<(String, bool)> = self
            .editor("editor.files", json!({}))
            .ok()
            .and_then(|r| r.get("files").and_then(Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|f| {
                Some((
                    f.get("path")?.as_str()?.to_owned(),
                    f.get("dirty").and_then(Value::as_bool).unwrap_or(false),
                ))
            })
            .collect();
        let named = named_paths(args, &self.root);
        let mut saved = Vec::new();
        for (path, dirty) in &files {
            if *dirty && named.iter().any(|n| same(n, Path::new(path))) {
                match self.editor("editor.flush", json!({"path": path})) {
                    Ok(_) => saved.push(path.clone()),
                    Err(e) => {
                        crate::log_line(format_args!("bridge: saving {path} in the editor: {e}"))
                    }
                }
            }
        }
        let before: Vec<Option<(SystemTime, u64, u64)>> =
            files.iter().map(|(p, _)| modified(Path::new(p))).collect();
        let mut result = self.pass(msg);
        let mut reloaded = Vec::new();
        for ((path, _), was) in files.iter().zip(before) {
            let now = modified(Path::new(path));
            if now.is_some() && now != was {
                match self.editor("editor.reload", json!({"path": path})) {
                    Ok(_) => reloaded.push(path.clone()),
                    Err(e) => {
                        crate::log_line(format_args!("bridge: reopening {path} in the editor: {e}"))
                    }
                }
            }
        }
        let mut notes = Vec::new();
        if !saved.is_empty() {
            notes.push(format!(
                "Saved first in the editor open in LoAgent (the user's unsaved changes): {}.",
                names(&saved)
            ));
        }
        if !reloaded.is_empty() {
            notes.push(format!(
                "Reopened in the editor open in LoAgent, so the user sees it: {}.",
                names(&reloaded)
            ));
        }
        if !notes.is_empty()
            && let Some(content) = result.get_mut("content").and_then(Value::as_array_mut)
        {
            content.push(json!({"type": "text", "text": notes.join(" ")}));
        }
        result
    }
}

type RouteFn = dyn Fn(&str, &Value) -> Route + Send + Sync;

fn text_result(text: &str, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

fn names(paths: &[String]) -> String {
    paths
        .iter()
        .map(|p| {
            Path::new(p)
                .file_name()
                .map_or(p.clone(), |n| n.to_string_lossy().into_owned())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What tells a changed file: its time, size and inode (a write within the same clock tick
/// still changes one of them, usually; a replace by rename always changes the inode).
fn modified(path: &Path) -> Option<(SystemTime, u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&m);
    // Windows has no inode to read without opening the file; its file times are fine-grained
    // (100 ns), and a file put in place by rename brings its own creation time.
    #[cfg(not(unix))]
    let inode = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
    Some((m.modified().ok()?, m.len(), inode))
}

/// Whether two paths name the same file (spelled differently: `/tmp` and `/private/tmp`).
fn same(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// Every string in `args` that names a file, made absolute against `root`.
fn named_paths(args: &Value, root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect(args, root, &mut out);
    out
}

fn collect(v: &Value, root: &Path, out: &mut Vec<PathBuf>) {
    match v {
        Value::String(s) if !s.is_empty() && s.len() < 4096 && !s.contains('\n') => {
            let p = Path::new(s);
            let p = if p.is_absolute() {
                p.to_path_buf()
            } else {
                root.join(p)
            };
            if p.is_file() {
                out.push(p);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect(x, root, out)),
        Value::Object(o) => o.values().for_each(|x| collect(x, root, out)),
        _ => {}
    }
}

/// Serves the MCP server `server` on the app socket `host`, with the editor open in the window
/// kept in step (see the module's notes). `server` runs on its own thread and gets its end of
/// the connection; `route` says which calls go to the open interface instead. Returns when
/// loagentd closes the connection.
pub fn serve_bridged(
    launch: &Launch,
    host: Stream,
    route: impl Fn(&str, &Value) -> Route + Send + Sync + 'static,
    server: impl FnOnce(Stream) + Send + 'static,
) -> io::Result<()> {
    let (ours, theirs) = crate::transport::pair()?;
    std::thread::Builder::new()
        .name("mcp-server".into())
        .spawn(move || server(theirs))?;
    let bridge = Arc::new(Bridge {
        root: launch.root.clone(),
        host: Line(Arc::new(Mutex::new(host.try_clone()?))),
        server: Line(Arc::new(Mutex::new(ours.try_clone()?))),
        waiting: Arc::new(Mutex::new(HashMap::new())),
        next: AtomicU64::new(1),
    });
    // The server's lines: answers to the bridge's own calls wake their caller, the rest go to
    // loagentd as they are.
    let from_server = bridge.clone();
    std::thread::Builder::new()
        .name("mcp-server-out".into())
        .spawn(move || {
            for line in BufReader::new(ours).lines() {
                let Ok(line) = line else { break };
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if !deliver(&from_server.waiting, &v) {
                    let _ = from_server.host.send(&v);
                }
            }
        })?;
    // Tool calls run one at a time, in order, off the reading thread (they wait for answers
    // that arrive on it).
    let (calls, queue) = channel::<Value>();
    let worker = bridge.clone();
    let route: Arc<RouteFn> = Arc::new(route);
    std::thread::Builder::new()
        .name("bridge-calls".into())
        .spawn(move || {
            for msg in queue {
                let answer = worker.tool_call(&msg, route.as_ref());
                let _ = worker.host.send(&answer);
            }
        })?;
    for line in BufReader::new(host).lines() {
        let line = line?;
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if deliver(&bridge.waiting, &v) {
            continue;
        }
        match v.get("method").and_then(Value::as_str) {
            Some("tools/call") if v.get("id").is_some() => {
                if calls.send(v).is_err() {
                    break;
                }
            }
            // The host's own notices are the bridge's business, not the server's.
            Some(m) if m.starts_with("loagent/") && v.get("id").is_none() => {}
            _ => bridge.server.send(&v)?,
        }
    }
    Ok(())
}

/// Hands an answer to the bridge's own request to its waiter; false when `v` is not one.
fn deliver(waiting: &Waiters, v: &Value) -> bool {
    if v.get("method").is_some() {
        return false;
    }
    let Some(id) = v
        .get("id")
        .and_then(Value::as_str)
        .filter(|i| i.starts_with(OWN))
    else {
        return false;
    };
    if let Some(tx) = waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(id) {
        let _ = tx.send(v.clone());
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_files_a_call_names() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join("docs"))?;
        std::fs::write(dir.path().join("docs/a.pdf"), "x")?;
        std::fs::write(dir.path().join("b.svg"), "x")?;
        let args = json!({
            "path": "docs/a.pdf",
            "steps": [{"params": {"file": dir.path().join("b.svg")}}],
            "text": "not a file",
            "n": 3,
        });
        let mut found = named_paths(&args, dir.path());
        found.sort();
        assert_eq!(
            found,
            [dir.path().join("b.svg"), dir.path().join("docs/a.pdf")]
        );
        assert!(same(
            &dir.path().join("docs/../b.svg"),
            &dir.path().join("b.svg")
        ));
        Ok(())
    }

    #[test]
    fn hands_own_answers_to_their_waiters() {
        let waiting: Waiters = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = channel();
        waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert("bridge-7".into(), tx);
        assert!(!deliver(&waiting, &json!({"id": 7, "result": {}})));
        assert!(!deliver(
            &waiting,
            &json!({"id": "bridge-7", "method": "x"})
        ));
        assert!(deliver(
            &waiting,
            &json!({"id": "bridge-7", "result": {"ok": true}})
        ));
        assert_eq!(
            rx.try_recv().ok(),
            Some(json!({"id": "bridge-7", "result": {"ok": true}}))
        );
    }
}
