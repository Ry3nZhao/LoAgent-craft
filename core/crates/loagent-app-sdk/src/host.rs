//! A backend's connection to the host, for host interface 2: the backend answers MCP and the
//! host's `loagent/*` requests ([`Handler`]) and sends its own requests to the host ([`Host`]),
//! on the one socket. [`serve`] runs it, as the launch contract says: one connection for an
//! ordinary backend, and for a resident one a new connection each time loagentd comes back.
//!
//! Requests the backend sends while loagentd is away fail at once, except those sent with
//! [`Host::deliver`]: they wait and go out (again) once the host is connected, until it
//! answers. Triggers are sent that way with a dedupe key, so nothing is lost or doubled.

use crate::transport::Stream;
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::protocol::{self as p, method};
use crate::{ACCEPT_TIMEOUT, Launch};

/// How long [`Host::request`] waits for an answer.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// A JSON-RPC error to answer a request with.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// `method not found`, for requests the backend does not serve.
    pub fn method_not_found(method: &str) -> Self {
        Self::new(
            p::code::METHOD_NOT_FOUND,
            format!("method not found: {method}"),
        )
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(p::code::INVALID_PARAMS, message)
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for RpcError {}

/// Why a request to the host did not get a result.
#[derive(Debug, Clone, PartialEq)]
pub enum HostError {
    /// loagentd is not connected (a resident backend between connections).
    Disconnected,
    /// No answer within the time allowed.
    Timeout,
    /// The host refused or failed it.
    Rpc(RpcError),
    /// The answer was not what was expected.
    Decode(String),
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disconnected => f.write_str("LoAgent is not connected"),
            Self::Timeout => f.write_str("LoAgent did not answer in time"),
            Self::Rpc(e) => write!(f, "LoAgent: {e}"),
            Self::Decode(e) => write!(f, "LoAgent's answer: {e}"),
        }
    }
}

impl std::error::Error for HostError {}

/// What the backend serves: the host's MCP requests (`initialize`, `tools/list`, `tools/call`,
/// `ping`) and its `loagent/*` requests (`loagent/effects.run`). Each request is handled on
/// its own thread, so a handler may itself call the host.
pub trait Handler: Send + Sync + 'static {
    /// Answers one request.
    fn request(&self, host: &Host, method: &str, params: Value) -> Result<Value, RpcError>;

    /// A notification from the host (`loagent/ui.changed`, `loagent/inbox.answered`…).
    fn notification(&self, host: &Host, method: &str, params: Value) {
        let _ = (host, method, params);
    }

    /// The host finished the handshake (`notifications/initialized`), on every connection:
    /// register effect kinds here. Requests queued with [`Host::deliver`] go out after this.
    fn connected(&self, host: &Host) {
        let _ = host;
    }
}

type Reply = Result<Value, HostError>;

struct Queued {
    method: String,
    params: Value,
    /// The id of the copy sent on the current connection.
    sent_as: Option<u64>,
}

#[derive(Default)]
struct State {
    /// The current connection's writing half.
    writer: Option<Stream>,
    /// Requests waiting for an answer, by id.
    pending: HashMap<u64, mpsc::Sender<Reply>>,
    /// Requests to deliver whatever happens to the connection, in order.
    outbox: VecDeque<Queued>,
}

struct Inner {
    state: Mutex<State>,
    next: AtomicU64,
    launch: Launch,
    /// What [`method::STAY_ONLINE`] said last (a resident backend).
    stay_online: std::sync::atomic::AtomicBool,
}

/// The backend's handle on the host; cheap to clone.
#[derive(Clone)]
pub struct Host(Arc<Inner>);

impl Host {
    fn new(launch: Launch) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State::default()),
            next: AtomicU64::new(1),
            launch,
            stay_online: std::sync::atomic::AtomicBool::new(true),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        match self.0.state.lock() {
            Ok(s) => s,
            Err(p) => p.into_inner(),
        }
    }

    /// The launch contract the backend was started with.
    pub fn launch(&self) -> &Launch {
        &self.0.launch
    }

    /// Whether loagentd is connected now.
    pub fn is_connected(&self) -> bool {
        self.state().writer.is_some()
    }

    /// Sends a request and waits for its answer (up to [`REQUEST_TIMEOUT`]).
    pub fn request<R: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
    ) -> Result<R, HostError> {
        let params = serde_json::to_value(params).map_err(|e| HostError::Decode(e.to_string()))?;
        let (tx, rx) = mpsc::channel();
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = self.state();
            let Some(writer) = state.writer.as_mut() else {
                return Err(HostError::Disconnected);
            };
            let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
            if write_line(writer, &line).is_err() {
                return Err(HostError::Disconnected);
            }
            state.pending.insert(id, tx);
        }
        let reply = rx
            .recv_timeout(REQUEST_TIMEOUT)
            .unwrap_or(Err(HostError::Timeout));
        self.state().pending.remove(&id);
        serde_json::from_value(reply?).map_err(|e| HostError::Decode(e.to_string()))
    }

    /// Sends a notification; dropped while loagentd is away.
    pub fn notify(&self, method: &str, params: impl Serialize) {
        let params = serde_json::to_value(params).unwrap_or(Value::Null);
        if let Some(writer) = self.state().writer.as_mut() {
            let _ = write_line(
                writer,
                &json!({"jsonrpc": "2.0", "method": method, "params": params}),
            );
        }
    }

    /// Queues a request to be delivered at least once: now if loagentd is connected, else
    /// when it comes back, and again after a lost connection until the host answers. Give it a
    /// dedupe key so the host recognises a second copy. The answer is not returned.
    pub fn deliver(&self, method: &str, params: impl Serialize) {
        let params = serde_json::to_value(params).unwrap_or(Value::Null);
        let mut state = self.state();
        state.outbox.push_back(Queued {
            method: method.to_owned(),
            params,
            sent_as: None,
        });
        if state.writer.is_some() {
            self.flush_locked(&mut state);
        }
    }

    /// How many delivered requests the host has not answered yet.
    pub fn undelivered(&self) -> usize {
        self.state().outbox.len()
    }

    fn flush_locked(&self, state: &mut State) {
        let State { writer, outbox, .. } = state;
        let Some(writer) = writer.as_mut() else {
            return;
        };
        for q in outbox.iter_mut().filter(|q| q.sent_as.is_none()) {
            let id = self.0.next.fetch_add(1, Ordering::Relaxed);
            let line = json!({"jsonrpc": "2.0", "id": id, "method": q.method, "params": q.params});
            if write_line(writer, &line).is_err() {
                return;
            }
            q.sent_as = Some(id);
        }
    }

    fn answered(&self, id: u64, reply: Reply) {
        let mut state = self.state();
        if let Some(at) = state.outbox.iter().position(|q| q.sent_as == Some(id)) {
            if let Err(e) = &reply {
                crate::log_line(format_args!(
                    "loagent-app-sdk: a delivered request was refused: {e}"
                ));
            }
            state.outbox.remove(at);
            return;
        }
        if let Some(tx) = state.pending.remove(&id) {
            let _ = tx.send(reply);
        }
    }

    fn attach(&self, stream: &Stream) -> io::Result<()> {
        let writer = stream.try_clone()?;
        let mut state = self.state();
        state.writer = Some(writer);
        for q in state.outbox.iter_mut() {
            q.sent_as = None;
        }
        Ok(())
    }

    fn detach(&self) {
        let mut state = self.state();
        state.writer = None;
        for (_, tx) in state.pending.drain() {
            let _ = tx.send(Err(HostError::Disconnected));
        }
        for q in state.outbox.iter_mut() {
            q.sent_as = None;
        }
    }

    fn reply(&self, id: Value, result: Result<Value, RpcError>) {
        let line = match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => {
                let mut error = json!({"code": e.code, "message": e.message});
                if let Some(d) = e.data {
                    error["data"] = d;
                }
                json!({"jsonrpc": "2.0", "id": id, "error": error})
            }
        };
        if let Some(writer) = self.state().writer.as_mut() {
            let _ = write_line(writer, &line);
        }
    }

    // ----- typed requests -----

    /// Registers the effect kinds this backend carries out (`loagent/effects.register`).
    pub fn register_effects(&self, kinds: &[&str]) -> Result<p::Registered, HostError> {
        self.request(
            method::EFFECTS_REGISTER,
            p::RegisterEffects {
                kinds: kinds.iter().map(|k| (*k).to_owned()).collect(),
            },
        )
    }

    /// Queues an effect (`loagent/effects.enqueue`).
    pub fn enqueue_effect(&self, effect: &p::EnqueueEffect) -> Result<p::Enqueued, HostError> {
        self.request(method::EFFECTS_ENQUEUE, effect)
    }

    /// Where an effect stands (`loagent/effects.state`).
    pub fn effect_state(&self, kind: &str, key: &str) -> Result<p::EffectStatus, HostError> {
        self.request(
            method::EFFECTS_STATE,
            p::EffectRef {
                kind: kind.into(),
                key: key.into(),
            },
        )
    }

    /// Sends a trigger into intake and waits for the decision (`loagent/triggers.submit`).
    /// Use [`Host::deliver_trigger`] when it must arrive even if loagentd is away.
    pub fn submit_trigger(&self, trigger: &p::SubmitTrigger) -> Result<p::Intake, HostError> {
        self.request(method::TRIGGERS_SUBMIT, trigger)
    }

    /// Sends a trigger at least once, whenever loagentd is connected.
    pub fn deliver_trigger(&self, trigger: &p::SubmitTrigger) {
        self.deliver(method::TRIGGERS_SUBMIT, trigger);
    }

    pub fn open_event(&self, event: &p::OpenEvent) -> Result<p::OpenedEvent, HostError> {
        self.request(method::EVENTS_OPEN, event)
    }

    pub fn close_event(&self, close: &p::CloseEvent) -> Result<Value, HostError> {
        self.request(method::EVENTS_CLOSE, close)
    }

    pub fn add_inbox(&self, item: &p::AddInbox) -> Result<p::AddedInbox, HostError> {
        self.request(method::INBOX_ADD, item)
    }

    /// Changes an open inbox item the app added (`loagent/inbox.update`).
    pub fn update_inbox(&self, update: &p::UpdateInbox) -> Result<(), HostError> {
        let _: Value = self.request(method::INBOX_UPDATE, update)?;
        Ok(())
    }

    /// Resolves an open inbox item the app added (`loagent/inbox.close`).
    pub fn close_inbox(&self, item_id: &str, reason: &str) -> Result<(), HostError> {
        let _: Value = self.request(
            method::INBOX_CLOSE,
            p::CloseInbox {
                item_id: item_id.into(),
                reason: reason.into(),
            },
        )?;
        Ok(())
    }

    /// Creates a controlled project (`loagent/projects.create`).
    pub fn create_project(
        &self,
        project: &p::CreateProject,
    ) -> Result<p::ControlledProject, HostError> {
        self.request(method::PROJECTS_CREATE, project)
    }

    pub fn set_policy(&self, policy: &p::SetPolicy) -> Result<p::ControlledProject, HostError> {
        self.request(method::PROJECTS_SET_POLICY, policy)
    }

    /// A credential of a category the manifest asks for. Keep it in memory only.
    pub fn credential(
        &self,
        category: &str,
        account: Option<&str>,
    ) -> Result<Option<String>, HostError> {
        let c: p::Credential = self.request(
            method::CREDENTIALS_GET,
            p::GetCredential {
                category: category.into(),
                account: account.map(str::to_owned),
            },
        )?;
        Ok(c.secret)
    }

    pub fn set_credential(
        &self,
        category: &str,
        account: Option<&str>,
        secret: Option<&str>,
    ) -> Result<(), HostError> {
        let _: Value = self.request(
            method::CREDENTIALS_SET,
            p::SetCredential {
                category: category.into(),
                account: account.map(str::to_owned),
                secret: secret.map(str::to_owned),
            },
        )?;
        Ok(())
    }

    pub fn start_container(
        &self,
        start: &p::StartContainer,
    ) -> Result<p::ContainerStatus, HostError> {
        self.request(method::CONTAINERS_START, start)
    }

    pub fn stop_container(&self, name: &str) -> Result<p::ContainerStatus, HostError> {
        self.request(
            method::CONTAINERS_STOP,
            p::ContainerRef { name: name.into() },
        )
    }

    pub fn container_status(&self, name: &str) -> Result<p::ContainerStatus, HostError> {
        self.request(
            method::CONTAINERS_STATUS,
            p::ContainerRef { name: name.into() },
        )
    }

    /// One model call through the service proxy.
    pub fn complete(&self, call: &p::Complete) -> Result<String, HostError> {
        let c: p::Completed = self.request(method::SERVICES_COMPLETE, call)?;
        Ok(c.text)
    }

    /// Texts to vectors through the service proxy (`loagent/services.embed`).
    pub fn embed(&self, call: &p::Embed) -> Result<p::Embedded, HostError> {
        self.request(method::SERVICES_EMBED, call)
    }

    /// Speech to text through the service proxy (`loagent/services.transcribe`).
    pub fn transcribe(&self, call: &p::Transcribe) -> Result<String, HostError> {
        let t: p::Transcribed = self.request(method::SERVICES_TRANSCRIBE, call)?;
        Ok(t.text)
    }

    /// What the app's model calls used (`loagent/services.usage`).
    pub fn usage(&self, query: &p::UsageQuery) -> Result<p::Usage, HostError> {
        self.request(method::SERVICES_USAGE, query)
    }

    /// Writes an artifact of the app's (`loagent/artifacts.write`).
    pub fn write_artifact(
        &self,
        write: &p::WriteArtifact,
    ) -> Result<p::ArtifactVersion, HostError> {
        self.request(method::ARTIFACTS_WRITE, write)
    }

    /// An artifact's text at `rev` (`main` when none).
    pub fn read_artifact(
        &self,
        kind: &str,
        name: &str,
        rev: Option<&str>,
    ) -> Result<Option<String>, HostError> {
        let t: p::ArtifactText = self.request(
            method::ARTIFACTS_READ,
            p::ReadArtifact {
                kind: kind.into(),
                name: name.into(),
                rev: rev.map(str::to_owned),
            },
        )?;
        Ok(t.text)
    }

    /// The versions of an artifact, newest first.
    pub fn artifact_history(
        &self,
        kind: &str,
        name: &str,
        limit: Option<u32>,
    ) -> Result<Vec<p::ArtifactCommit>, HostError> {
        let h: p::ArtifactHistory = self.request(
            method::ARTIFACTS_HISTORY,
            p::ArtifactHistoryQuery {
                kind: kind.into(),
                name: name.into(),
                limit,
            },
        )?;
        Ok(h.versions)
    }

    pub fn recall(&self, bank: &str, query: &str) -> Result<String, HostError> {
        let r: p::Recalled = self.request(
            method::MEMORY_RECALL,
            p::Recall {
                bank: bank.into(),
                query: query.into(),
                budget: None,
            },
        )?;
        Ok(r.text)
    }

    pub fn remember(&self, bank: &str, items: Vec<p::MemoryNote>) -> Result<(), HostError> {
        let _: Value = self.request(
            method::MEMORY_WRITE,
            p::Remember {
                bank: bank.into(),
                items,
            },
        )?;
        Ok(())
    }

    /// Calls a method of the app's interface open in LoAgent's window.
    pub fn ui_request(&self, request: &p::UiRequest) -> Result<Value, HostError> {
        self.request(method::UI_REQUEST, request)
    }

    /// How many interfaces are open for `root` (the backend's own workspace when `None`).
    pub fn ui_open(&self, root: Option<&str>) -> Result<u32, HostError> {
        let s: p::UiStatus = self.request(
            method::UI_STATUS,
            p::UiRef {
                root: root.map(str::to_owned),
            },
        )?;
        Ok(s.open)
    }

    /// Sets the sidebar badge (`[ui.nav] badge = "app"`).
    pub fn set_badge(&self, count: Option<u32>) -> Result<(), HostError> {
        let _: Value = self.request(method::NAV_BADGE, p::NavBadge { count })?;
        Ok(())
    }

    /// The agents' state, the public version (`loagent/agents.list`, host interface 3,
    /// `permissions.agents = "public"`). Changes come as `loagent/agents.changed`.
    pub fn agents(&self) -> Result<Vec<p::PublicAgent>, HostError> {
        let list: p::AgentList = self.request(method::AGENTS_LIST, json!({}))?;
        Ok(list.agents)
    }

    /// Reports the app's accounts and connections as they are now (host interface 4,
    /// `permissions.connections`), replacing the previous report.
    pub fn report_connections(&self, report: &p::ConnectionsReport) -> Result<(), HostError> {
        let _: Value = self.request(method::CONNECTIONS_REPORT, report)?;
        Ok(())
    }
}

fn write_line(w: &mut Stream, v: &Value) -> io::Result<()> {
    let mut line = v.to_string();
    line.push('\n');
    w.write_all(line.as_bytes())?;
    w.flush()
}

/// How a connection ended.
enum Ended {
    /// The host closed it (or it broke).
    Closed,
    /// The host said `loagent/exit`.
    Exit,
}

/// Reads one connection until it ends.
fn run_connection(host: &Host, handler: &Arc<dyn Handler>, stream: Stream) -> Ended {
    if host.attach(&stream).is_err() {
        return Ended::Closed;
    }
    let mut ended = Ended::Closed;
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = msg.get("method").and_then(Value::as_str).map(str::to_owned);
        let id = msg.get("id").cloned().filter(|i| !i.is_null());
        match (method, id) {
            (Some(m), Some(id)) => {
                let (host, handler) = (host.clone(), handler.clone());
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                std::thread::spawn(move || {
                    let result = handler.request(&host, &m, params);
                    host.reply(id, result);
                });
            }
            (Some(m), None) if m == method::EXIT => {
                ended = Ended::Exit;
                break;
            }
            (Some(m), None) if m == method::STAY_ONLINE => {
                let stay = msg["params"]["stay"].as_bool().unwrap_or(true);
                host.0.stay_online.store(stay, Ordering::SeqCst);
            }
            (Some(m), None) => {
                let (host, handler) = (host.clone(), handler.clone());
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                std::thread::spawn(move || {
                    if m == "notifications/initialized" {
                        handler.connected(&host);
                        let mut state = host.state();
                        host.flush_locked(&mut state);
                    } else {
                        handler.notification(&host, &m, params);
                    }
                });
            }
            (None, Some(id)) => {
                let Some(id) = id.as_u64() else { continue };
                let reply = match msg.get("error") {
                    Some(e) => Err(HostError::Rpc(RpcError {
                        code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
                        message: e
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        data: e.get("data").cloned(),
                    })),
                    None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                };
                host.answered(id, reply);
            }
            (None, None) => {}
        }
    }
    host.detach();
    ended
}

/// Runs a backend for host interface 2: reads the launch contract, waits for the host and
/// serves `handler`. An ordinary backend returns when the host closes the connection; a
/// resident one (`LOAGENT_APP_RESIDENT=1`) waits for loagentd to connect again, and returns
/// when the host says `loagent/exit`, or when the connection ends after the host said
/// `loagent/stayOnline` false (the user did not keep apps online, and LoAgent died). `ready` is called once with the [`Host`] before the
/// first connection (start the work that sends triggers from there).
pub fn serve(handler: impl Handler, ready: impl FnOnce(&Host)) -> Result<(), String> {
    let launch = Launch::from_env()?;
    let handler: Arc<dyn Handler> = Arc::new(handler);
    let host = Host::new(launch.clone());
    ready(&host);
    loop {
        // A resident backend waits as long as it takes for loagentd to come back.
        let wait = if launch.resident {
            Duration::from_secs(u64::from(u32::MAX))
        } else {
            ACCEPT_TIMEOUT
        };
        let stream = launch
            .accept(wait)
            .map_err(|e| format!("waiting for LoAgent on {}: {e}", launch.socket.display()))?;
        match run_connection(&host, &handler, stream) {
            Ended::Exit => return Ok(()),
            Ended::Closed if !launch.resident => return Ok(()),
            Ended::Closed if !host.0.stay_online.load(Ordering::SeqCst) => return Ok(()),
            Ended::Closed => {}
        }
    }
}

/// The usual answer to `initialize`.
pub fn initialize_result(name: &str, version: &str, instructions: Option<&str>) -> Value {
    let mut r = json!({
        "protocolVersion": "2025-06-18",
        "capabilities": {"tools": {}},
        "serverInfo": {"name": name, "version": version},
    });
    if let Some(i) = instructions {
        r["instructions"] = json!(i);
    }
    r
}
