//! A small synchronous host for backend tests: starts a backend the way loagentd does, does
//! the MCP handshake and calls tools.

use crate::transport::Stream;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{HOST_API, env};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Answers the backend's `loagent/*` requests in a test: `(method, params)` to the result or
/// a JSON-RPC error object.
pub type Responder = Box<dyn FnMut(&str, &Value) -> Result<Value, Value> + Send>;

/// A running backend under test. Killed on drop.
pub struct TestBackend {
    child: Child,
    reader: BufReader<Stream>,
    writer: Stream,
    next_id: u64,
    socket: PathBuf,
    /// What the backend answered to `initialize`.
    pub initialize: Value,
    /// Answers the backend's requests to the host; by default `{}` for every one.
    responder: Responder,
    /// Every request the backend sent to the host, in order.
    pub host_requests: Vec<(String, Value)>,
    /// Every notification the backend sent.
    pub host_notifications: Vec<(String, Value)>,
}

impl TestBackend {
    /// Starts `bin` with `root` as the workspace root (and its working directory) and
    /// `data_dir` as its data directory, then performs the MCP handshake.
    pub fn spawn(bin: &Path, app_id: &str, root: &Path, data_dir: &Path) -> io::Result<Self> {
        Self::spawn_with(bin, app_id, root, data_dir, Box::new(|_, _| Ok(json!({}))))
    }

    /// Like [`spawn`](Self::spawn), with `responder` answering the backend's requests to the
    /// host (`loagent/*`).
    pub fn spawn_with(
        bin: &Path,
        app_id: &str,
        root: &Path,
        data_dir: &Path,
        responder: Responder,
    ) -> io::Result<Self> {
        Self::spawn_inner(bin, app_id, root, data_dir, responder, false)
    }

    /// Like [`spawn_with`](Self::spawn_with), with the backend's stderr going nowhere from
    /// the start: what a resident backend has once the loagentd that started it quits.
    pub fn spawn_without_stderr(
        bin: &Path,
        app_id: &str,
        root: &Path,
        data_dir: &Path,
        responder: Responder,
    ) -> io::Result<Self> {
        Self::spawn_inner(bin, app_id, root, data_dir, responder, true)
    }

    fn spawn_inner(
        bin: &Path,
        app_id: &str,
        root: &Path,
        data_dir: &Path,
        responder: Responder,
        lose_stderr: bool,
    ) -> io::Result<Self> {
        // Socket paths are limited to about 100 bytes: keep it short.
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let socket = crate::transport::short_temp_dir()
            .join(format!("la-test-{}-{n}.sock", std::process::id()));
        let child = sandboxed(bin)
            .current_dir(root)
            .env(env::APP_ID, app_id)
            .env(env::HOST_API, HOST_API.to_string())
            .env(env::SOCKET, &socket)
            .env(env::ROOT, root)
            .env(env::DATA, data_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(if lose_stderr {
                Stdio::piped()
            } else {
                Stdio::inherit()
            })
            .spawn()?;
        // Closing the read end: the backend's writes to stderr fail (EPIPE) from now on.
        let mut child = child;
        drop(child.stderr.take());
        let deadline = Instant::now() + Duration::from_secs(60);
        let writer = loop {
            match crate::transport::connect(&socket) {
                Ok(s) => break s,
                Err(e) if Instant::now() >= deadline => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        // On the reading end itself: a timeout set on one clone of a Windows socket does not
        // apply to the other.
        let reader = BufReader::new(writer.try_clone()?);
        reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(300)))?;
        let mut me = Self {
            child,
            reader,
            writer,
            next_id: 0,
            socket,
            initialize: Value::Null,
            responder,
            host_requests: Vec::new(),
            host_notifications: Vec::new(),
        };
        me.initialize = me
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {"experimental": {"loagent": {"hostApi": HOST_API}}},
                    "clientInfo": {"name": "loagent-test", "version": "0"},
                }),
            )
            .map_err(|e| io::Error::other(e.to_string()))?;
        me.notify("notifications/initialized")?;
        Ok(me)
    }

    fn send(&mut self, msg: &Value) -> io::Result<()> {
        self.writer.write_all(msg.to_string().as_bytes())?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()
    }

    /// Sends a notification.
    pub fn notify(&mut self, method: &str) -> io::Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method}))
    }

    /// Sends a notification with parameters.
    pub fn notify_with(&mut self, method: &str, params: Value) -> io::Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// Hands the backend an effect to carry out, as the host's queue would.
    pub fn run_effect(
        &mut self,
        effect: &crate::protocol::RunEffect,
    ) -> Result<crate::protocol::EffectOutcome, RpcError> {
        let params = serde_json::to_value(effect).unwrap_or(Value::Null);
        let r = self.request(crate::protocol::method::EFFECTS_RUN, params)?;
        serde_json::from_value(r).map_err(|e| RpcError(json!({"message": e.to_string()})))
    }

    /// Reads what the backend sends for up to `wait`, answering its requests (to let it send
    /// what it does on its own, such as registering effects after the handshake).
    pub fn pump(&mut self, wait: Duration) -> io::Result<()> {
        self.reader.get_ref().set_read_timeout(Some(wait))?;
        let mut line = String::new();
        let result = loop {
            line.clear();
            match self.reader.read_line(&mut line) {
                Ok(0) => break Ok(()),
                Ok(_) => {
                    if let Ok(msg) = serde_json::from_str::<Value>(&line) {
                        self.handle_backend_message(&msg)?;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    break Ok(());
                }
                Err(e) => break Err(e),
            }
        };
        self.reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(300)))?;
        result
    }

    /// Handles a request or notification from the backend; `true` if it was one.
    fn handle_backend_message(&mut self, msg: &Value) -> io::Result<bool> {
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            return Ok(false);
        };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match msg.get("id").filter(|i| !i.is_null()) {
            Some(id) => {
                let id = id.clone();
                self.host_requests.push((method.to_owned(), params.clone()));
                let reply = match (self.responder)(method, &params) {
                    Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
                    Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
                };
                self.send(&reply)?;
            }
            None => self.host_notifications.push((method.to_owned(), params)),
        }
        Ok(true)
    }

    /// Sends a request and waits for its answer; `Err` carries a JSON-RPC error object (or an
    /// I/O failure as `{"message": …}`). Requests the backend sends meanwhile are answered by
    /// the responder.
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.next_id += 1;
        let id = self.next_id;
        let io_err = |e: io::Error| RpcError(json!({"message": e.to_string()}));
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .map_err(io_err)?;
        loop {
            let mut line = String::new();
            if self.reader.read_line(&mut line).map_err(io_err)? == 0 {
                return Err(RpcError(
                    json!({"message": "the backend closed the connection"}),
                ));
            }
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if self.handle_backend_message(&msg).map_err(io_err)?
                || msg.get("id") != Some(&json!(id))
            {
                continue;
            }
            if let Some(e) = msg.get("error") {
                return Err(RpcError(e.clone()));
            }
            return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    /// Every tool the backend lists.
    pub fn tools(&mut self) -> Result<Vec<Value>, RpcError> {
        let mut tools = Vec::new();
        let mut cursor: Option<Value> = None;
        loop {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let page = self.request("tools/list", params)?;
            tools.extend(
                page.get("tools")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            );
            match page.get("nextCursor") {
                Some(c) if !c.is_null() => cursor = Some(c.clone()),
                _ => return Ok(tools),
            }
        }
    }

    /// Calls a tool and returns the raw result (`content`, `isError`).
    pub fn call(&mut self, name: &str, arguments: Value) -> Result<Value, RpcError> {
        self.request("tools/call", json!({"name": name, "arguments": arguments}))
    }

    /// Calls a tool as the host does from a turn or the interface: with `meta` as
    /// `_meta.loagent`.
    pub fn call_as(
        &mut self,
        meta: &crate::protocol::CallMeta,
        name: &str,
        arguments: Value,
    ) -> Result<Value, RpcError> {
        self.request(
            "tools/call",
            json!({"name": name, "arguments": arguments, "_meta": {crate::protocol::META_KEY: meta}}),
        )
    }

    /// [`TestBackend::call_text`] with `meta`.
    pub fn call_text_as(
        &mut self,
        meta: &crate::protocol::CallMeta,
        name: &str,
        arguments: Value,
    ) -> Result<String, String> {
        let r = self
            .call_as(meta, name, arguments)
            .map_err(|e| e.to_string())?;
        Self::text_result(&r)
    }

    /// Calls a tool and returns its text, or `Err` with the text when the tool reported an
    /// error.
    pub fn call_text(&mut self, name: &str, arguments: Value) -> Result<String, String> {
        let r = self.call(name, arguments).map_err(|e| e.to_string())?;
        Self::text_result(&r)
    }

    fn text_result(r: &Value) -> Result<String, String> {
        let text = text_of(r);
        if r.get("isError").and_then(Value::as_bool).unwrap_or(false) {
            Err(text)
        } else {
            Ok(text)
        }
    }

    /// Closes the connection and waits for the backend to exit on its own.
    pub fn close(mut self) -> io::Result<std::process::ExitStatus> {
        self.writer.shutdown(std::net::Shutdown::Both)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the backend did not exit after the host closed",
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// `bin` as loagentd starts it, as far as reading goes: on macOS under Seatbelt with other
/// apps' containers unreadable (an `open` there would wait for the user's permission).
/// Writes are not confined here; the host's own tests cover that.
fn sandboxed(bin: &Path) -> Command {
    let runner = Path::new("/usr/bin/sandbox-exec");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home {
        Some(home) if cfg!(target_os = "macos") && runner.exists() => {
            let library = home.join("Library");
            let mut cmd = Command::new(runner);
            cmd.arg("-p")
                .arg("(version 1)(allow default)(deny file-read* (subpath (param \"C\")) (subpath (param \"G\")))")
                .arg("-D")
                .arg(format!("C={}", library.join("Containers").display()))
                .arg("-D")
                .arg(format!("G={}", library.join("Group Containers").display()))
                .arg("--")
                .arg(bin);
            cmd
        }
        _ => Command::new(bin),
    }
}

/// A JSON-RPC error object from the backend, or an I/O failure as `{"message": …}`.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError(pub Value);

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for RpcError {}

/// The text parts of a tool result, joined by newlines.
pub fn text_of(result: &Value) -> String {
    result
        .get("content")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// Writes a launcher for a test package's backend into `dir`: it sets `env` and runs `exe`
/// with `args`. A shell script named `name` on Unix, `name.cmd` on Windows; returns the file's
/// name, for the manifest's `[backend] command`.
pub fn write_launcher(
    dir: &Path,
    name: &str,
    exe: &Path,
    args: &[&str],
    env: &[(&str, &str)],
) -> io::Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut text = String::from("#!/bin/sh\n");
        for (k, v) in env {
            text.push_str(&format!("{k}={v} "));
        }
        text.push_str(&format!("exec '{}'", exe.display()));
        for a in args {
            text.push_str(&format!(" {a}"));
        }
        text.push('\n');
        let path = dir.join(name);
        std::fs::write(&path, text)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        Ok(name.to_owned())
    }
    #[cfg(not(unix))]
    {
        let mut text = String::from("@echo off\r\n");
        for (k, v) in env {
            text.push_str(&format!("set \"{k}={v}\"\r\n"));
        }
        text.push_str(&format!("\"{}\"", exe.display()));
        for a in args {
            text.push_str(&format!(" {a}"));
        }
        text.push_str("\r\n");
        let file = format!("{name}.cmd");
        std::fs::write(dir.join(&file), text)?;
        Ok(file)
    }
}

impl Drop for TestBackend {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// A fake backend for host tests, on [`crate::serve`] (host interface 2). Tools:
/// `where` (cwd and launch contract), `pid`, `write {name, text}` (a file, relative to the
/// workspace), `crash` (exits mid-call), `hidden`; and for the `loagent/*` requests:
/// `host {method, params}` (sends a request to the host, answers with its result as JSON),
/// `deliver {method, params}` (sends it at least once), `deliver_later {method, params,
/// afterMs}` (the same from another thread after a while), `undelivered`, `meta` (the
/// call's `_meta.loagent` as JSON, `null` without one), `log {text, afterMs?}` (writes the
/// text to stderr, after a while when `afterMs` is given).
///
/// Arguments (`[backend] args`): `--effects <kind,kind>` (or the environment variable
/// `LOAGENT_FAKE_EFFECTS`) registers those effect kinds on every connection. An effect it is handed is appended to `<data>/effects.log` (one JSON line); its
/// payload's `outcome` (`retry`, `failed`) makes it answer that instead of done. Notifications
/// from the host go to `<data>/notifications.log`. Instructions: "Fake app for tests."
pub fn fake_backend() -> ExitCode {
    let split = |v: &str| -> Vec<String> {
        v.split(',')
            .filter(|k| !k.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let mut effects = std::env::var("LOAGENT_FAKE_EFFECTS")
        .map(|v| split(&v))
        .unwrap_or_default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--effects" {
            effects = split(&args.next().unwrap_or_default());
        }
    }
    match crate::serve(Fake { effects }, |host| {
        eprintln!("fake-app: serving {}", host.launch().root.display());
    }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fake-app: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Fake {
    effects: Vec<String>,
}

fn append_line(path: &Path, v: &Value) {
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{v}");
    }
}

impl crate::Handler for Fake {
    fn request(
        &self,
        host: &crate::Host,
        method: &str,
        params: Value,
    ) -> Result<Value, crate::RpcError> {
        if method == crate::protocol::method::EFFECTS_RUN {
            append_line(&host.launch().data_dir.join("effects.log"), &params);
            let outcome = match params["payload"]["outcome"].as_str() {
                Some("retry") => json!({"outcome": "retry", "error": "try later"}),
                Some("failed") => json!({"outcome": "failed", "error": "cannot"}),
                _ => json!({"outcome": "done"}),
            };
            return Ok(outcome);
        }
        fake_answer(host, method, &params).map_err(|m| crate::RpcError::method_not_found(&m))
    }

    fn notification(&self, host: &crate::Host, method: &str, params: Value) {
        append_line(
            &host.launch().data_dir.join("notifications.log"),
            &json!({"method": method, "params": params}),
        );
    }

    fn connected(&self, host: &crate::Host) {
        if !self.effects.is_empty() {
            let kinds: Vec<&str> = self.effects.iter().map(String::as_str).collect();
            if let Err(e) = host.register_effects(&kinds) {
                eprintln!("fake-app: registering effects: {e}");
            }
        }
    }
}

/// A number drawn once per process, telling backends apart where their pids cannot.
fn process_identity() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    static IDENTITY: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *IDENTITY.get_or_init(|| {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u32(std::process::id());
        h.finish() as u32
    })
}

fn fake_tool(name: &str, ro: bool) -> Value {
    json!({"name": name, "description": format!("The {name} tool"), "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": ro}})
}

fn fake_text(t: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": t.into()}], "isError": false})
}

fn fake_error(t: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": t.into()}], "isError": true})
}

fn fake_answer(host: &crate::Host, method: &str, params: &Value) -> Result<Value, String> {
    let launch = host.launch();
    match method {
        "initialize" => Ok(crate::host::initialize_result(
            "fake",
            "1",
            Some("Fake app for tests."),
        )),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(
            json!({"tools": [fake_tool("where", true), fake_tool("pid", true), fake_tool("write", false), fake_tool("crash", false), fake_tool("hidden", true), fake_tool("host", false), fake_tool("deliver", false), fake_tool("deliver_later", false), fake_tool("undelivered", true), fake_tool("meta", true), fake_tool("log", false)]}),
        ),
        "tools/call" => {
            let args = &params["arguments"];
            match params["name"].as_str().unwrap_or("") {
                "where" => {
                    let cwd = std::env::current_dir()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    Ok(fake_text(json!({"cwd": cwd, "root": launch.root, "data": launch.data_dir, "app": launch.app_id, "resident": launch.resident, "hostApi": launch.host_api}).to_string()))
                }
                // Which process answered. Not its pid: inside bubblewrap's pid namespace every
                // backend is pid 2 (docs/design-v3/plan/README.md, CI-7).
                "pid" => Ok(fake_text(process_identity().to_string())),
                "write" => {
                    let name = args["name"].as_str().unwrap_or("out.txt");
                    std::fs::write(name, args["text"].as_str().unwrap_or(""))
                        .map_err(|e| e.to_string())?;
                    Ok(fake_text(format!("wrote {name}")))
                }
                "crash" => std::process::exit(3),
                "host" => {
                    let m = args["method"].as_str().unwrap_or("");
                    match host.request::<Value>(m, args["params"].clone()) {
                        Ok(v) => Ok(fake_text(v.to_string())),
                        Err(crate::HostError::Rpc(e)) => Ok(fake_error(
                            json!({"code": e.code, "message": e.message}).to_string(),
                        )),
                        Err(e) => Ok(fake_error(json!({"message": e.to_string()}).to_string())),
                    }
                }
                "deliver" => {
                    host.deliver(
                        args["method"].as_str().unwrap_or(""),
                        args["params"].clone(),
                    );
                    Ok(fake_text("queued"))
                }
                "deliver_later" => {
                    let (host, args) = (host.clone(), args.clone());
                    std::thread::spawn(move || {
                        let ms = args["afterMs"].as_u64().unwrap_or(500);
                        std::thread::sleep(Duration::from_millis(ms));
                        host.deliver(
                            args["method"].as_str().unwrap_or(""),
                            args["params"].clone(),
                        );
                    });
                    Ok(fake_text("later"))
                }
                // Writes `text` to stderr, after `afterMs` when given.
                "log" => {
                    let text = args["text"].as_str().unwrap_or("").to_owned();
                    match args["afterMs"].as_u64() {
                        Some(ms) => {
                            std::thread::spawn(move || {
                                std::thread::sleep(Duration::from_millis(ms));
                                crate::log_line(format_args!("{text}"));
                            });
                        }
                        None => crate::log_line(format_args!("{text}")),
                    }
                    Ok(fake_text("logged"))
                }
                "undelivered" => Ok(fake_text(host.undelivered().to_string())),
                // What the host said about where the call comes from (`_meta.loagent`).
                "meta" => Ok(fake_text(
                    params["_meta"][crate::protocol::META_KEY].to_string(),
                )),
                other => Err(format!("no tool {other}")),
            }
        }
        other => Err(format!("method not found: {other}")),
    }
}
