use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};

use craft::automation::control::{ControlChannel, ControlRequest, Reply};
use craft::host::target::ShellInfo;
use craft::host::{
    FileError, Files, PendingPick, PickId, PickKind, PickRequest, Picked, Wake, WriteIntent,
};
use craft::platform::appearance::SystemReader;
use craft::platform::clipboard::{Clipboard, ClipboardError, EventClipboard, Flavor, TEXT};
use craft::platform::open::{DroppedFile, FileIntake, IntakeSender};
use craft::ui::InstallSpec;
use craft::ui::fonts::EmbeddedFace;
use craft::ui::shell::embed;
use craft::window::system::NoWindows;
use craft_web_host::{Link, Options, Picker, file_name, parent};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;
use wordcraft_engine::Session;
use wordcraft_ui_egui::i18n::Lang;
use wordcraft_ui_egui::{Services, WordApp, control};

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// Where the open documents live: file name (as WordCraft knows it) → path in the workspace,
/// and the directory new files go to.
#[derive(Default)]
struct Paths {
    paths: HashMap<String, String>,
    last_dir: Option<String>,
}

impl Paths {
    fn opened(&mut self, path: &str) {
        self.paths
            .insert(file_name(path).to_owned(), path.to_owned());
        self.last_dir = Some(parent(path).to_owned());
    }

    /// The path a file WordCraft saves under `name` goes to.
    fn target(&self, opts: &Options, name: &str) -> String {
        let name = file_name(name);
        if let Some(path) = self.paths.get(name) {
            return path.clone();
        }
        let dir = self.last_dir.as_deref().unwrap_or(&opts.root);
        opts.save_path(Some(&format!("{dir}/{name}")), name)
    }
}

/// A workspace file to open in the editor: the agent's `open_document` (with its JSON-RPC id
/// and arguments), the window's `open`, or the file the editor was mounted with.
struct Open {
    call: Option<(Value, Value)>,
    path: String,
    bytes: Result<Vec<u8>, String>,
}

/// What the closures handed to WordCraft share.
struct Host {
    opts: Options,
    files: RefCell<Paths>,
    /// Status-bar messages from saves that finished between frames.
    messages: RefCell<Vec<String>>,
    ctx: RefCell<Option<egui::Context>>,
    /// Workspace files read for the editor, opened at the next frame.
    opens: RefCell<Vec<Open>>,
    /// Whether the open documents have unsaved changes (WordCraft reports it after each pass).
    dirty: Cell<bool>,
    /// The window's file pickers: File › Open, Insert › Pictures and the like; where Save As
    /// and the exports go.
    picker: Picker,
    /// An agent's request is running: its saves go where WordCraft names them, without asking
    /// the user.
    in_call: Cell<bool>,
}

impl Host {
    fn repaint(&self) {
        if let Some(ctx) = self.ctx.borrow().as_ref() {
            ctx.request_repaint();
        }
    }

    /// Reads a workspace file for the editor, which opens it at the next frame.
    async fn open(self: Rc<Self>, path: String, call: Option<(Value, Value)>) {
        let bytes = craft_web_host::read_file(&self.opts, &path).await;
        self.opens.borrow_mut().push(Open { call, path, bytes });
        self.repaint();
    }

    /// The answer to a picker WordCraft asked for: a file to open read through loagentd (the
    /// browser's answer: a name and the bytes; a document also becomes where its saves go), or
    /// where a save goes.
    async fn answer_pick(self: Rc<Self>, request: PickRequest) -> Picked {
        let exts = extensions(&request);
        let exts: Vec<&str> = exts.iter().map(String::as_str).collect();
        match request.kind {
            PickKind::Open | PickKind::OpenMany => {
                let Some(path) = self.picker.pick(&request.purpose, &exts).await else {
                    return Picked::Cancelled;
                };
                match craft_web_host::read_file(&self.opts, &path).await {
                    Ok(bytes) => {
                        if request.purpose == "document" {
                            self.files.borrow_mut().opened(&path);
                            self.picker.opened(&path);
                        }
                        Picked::Contents(vec![(file_name(&path).to_owned(), bytes)])
                    }
                    Err(e) => Picked::Failed(format!("Could not open {path}: {e}")),
                }
            }
            PickKind::Save => {
                let name = request.file_name.as_deref().unwrap_or(DEFAULT_NAME);
                match self.picker.pick_save(&request.purpose, name, &exts).await {
                    Some(path) => Picked::Saved {
                        path: PathBuf::from(path),
                        file_type: None,
                    },
                    None => Picked::Cancelled,
                }
            }
            PickKind::Folder => Picked::Unavailable("LoAgent's window has no folder picker".into()),
        }
    }

    /// Writes a save to the workspace: where the user picks in the window's save picker
    /// (`ask`: what for), or to `path`. A save that becomes the document's file answers with
    /// that file, others (the document's own file written again, a copy) with the name.
    async fn answer_save(
        self: Rc<Self>,
        name: String,
        path: String,
        ask: Option<&'static str>,
        becomes: bool,
        bytes: Vec<u8>,
    ) -> Picked {
        let path = match ask {
            Some(purpose) => {
                let ext = craft_web_host::extension(&name);
                let exts: Vec<&str> = if ext.is_empty() {
                    vec![]
                } else {
                    vec![ext.as_str()]
                };
                match self.picker.pick_save(purpose, &name, &exts).await {
                    Some(p) => p,
                    None => return Picked::Cancelled,
                }
            }
            None => path,
        };
        if let Err(e) = craft_web_host::write_file_making_dirs(&self.opts, &path, &bytes).await {
            log::error!("saving {path}: {e}");
            return Picked::Failed(e);
        }
        self.messages.borrow_mut().push(format!("Saved {path}"));
        if becomes {
            self.files.borrow_mut().opened(&path);
            self.picker.opened(&path);
            Picked::Saved {
                path: PathBuf::from(path),
                file_type: None,
            }
        } else {
            Picked::Downloaded(file_name(&path).to_owned())
        }
    }
}

/// The name a save without one gets.
const DEFAULT_NAME: &str = "Document.docx";

/// The extensions a picker offers: the request's filters, else what WordCraft asks for by
/// purpose (as its web build filters its picker).
fn extensions(request: &PickRequest) -> Vec<String> {
    let exts: Vec<String> = request
        .filters
        .iter()
        .flat_map(|f| f.extensions.iter())
        .filter(|e| e.as_str() != "*")
        .cloned()
        .collect();
    if !exts.is_empty() || request.kind == PickKind::Save {
        return exts;
    }
    wordcraft_ui_egui::open_filters(&request.purpose)
        .iter()
        .flat_map(|(_, exts)| exts.iter())
        .filter(|e| **e != "*")
        .map(|e| (*e).to_owned())
        .collect()
}

thread_local! {
    /// The mounted editors' hosts, for their file services ([`WindowFiles`]): `Files` is
    /// `Send + Sync` but the host is not. The browser runs everything on one thread.
    static HOSTS: RefCell<HashMap<u64, Weak<Host>>> = RefCell::new(HashMap::new());
    static NEXT_HOST: Cell<u64> = const { Cell::new(0) };
}

/// The picks and saves of one editor: running ones (oldest first), answers not yet taken.
#[derive(Default)]
struct Tickets {
    next: u64,
    running: Vec<(PickId, PickRequest)>,
    /// Running tickets WordCraft gave up; their answer is dropped when it comes.
    forgotten: Vec<PickId>,
    answered: Vec<(PickId, Picked)>,
}

/// LoAgent's window as WordCraft's file service: pickers are the window's, files are read and
/// written through loagentd. Answers come on a later frame, as the browser's do.
struct WindowFiles {
    host: u64,
    tickets: Arc<Mutex<Tickets>>,
    wake: Wake,
}

impl WindowFiles {
    fn new(host: &Rc<Host>, wake: Wake) -> Self {
        let key = NEXT_HOST.with(|n| {
            let key = n.get();
            n.set(key + 1);
            key
        });
        HOSTS.with(|h| h.borrow_mut().insert(key, Rc::downgrade(host)));
        Self {
            host: key,
            tickets: Arc::default(),
            wake,
        }
    }

    fn host(&self) -> Option<Rc<Host>> {
        HOSTS.with(|h| h.borrow().get(&self.host).and_then(Weak::upgrade))
    }

    fn tickets(&self) -> MutexGuard<'_, Tickets> {
        self.tickets.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Issues a ticket for `request` and answers it with what `answer` comes to.
    fn spawn(
        &self,
        request: PickRequest,
        answer: impl FnOnce(Rc<Host>, PickRequest) -> std::pin::Pin<Box<dyn Future<Output = Picked>>>,
    ) -> PickId {
        let id = {
            let mut t = self.tickets();
            t.next += 1;
            let id = PickId(t.next);
            t.running.push((id, request.clone()));
            id
        };
        let Some(host) = self.host() else {
            Self::settle(
                &self.tickets,
                &self.wake,
                id,
                Picked::Unavailable("the editor is closed".into()),
            );
            return id;
        };
        let (tickets, wake) = (self.tickets.clone(), self.wake.clone());
        let task = answer(host, request);
        wasm_bindgen_futures::spawn_local(async move {
            let picked = task.await;
            Self::settle(&tickets, &wake, id, picked);
        });
        id
    }

    /// Files `picked` as ticket `id`'s answer, unless WordCraft gave the ticket up.
    fn settle(tickets: &Arc<Mutex<Tickets>>, wake: &Wake, id: PickId, picked: Picked) {
        let mut t = tickets.lock().unwrap_or_else(|e| e.into_inner());
        t.running.retain(|(r, _)| *r != id);
        let forgotten = t.forgotten.len();
        t.forgotten.retain(|f| *f != id);
        if t.forgotten.len() == forgotten {
            t.answered.push((id, picked));
        }
        drop(t);
        wake.wake();
    }
}

impl Drop for WindowFiles {
    fn drop(&mut self) {
        HOSTS.with(|h| h.borrow_mut().remove(&self.host));
    }
}

impl Files for WindowFiles {
    fn pick(&self, request: PickRequest) -> PickId {
        self.spawn(request, |host, request| Box::pin(host.answer_pick(request)))
    }

    fn take_answer(&self, id: PickId) -> Option<Picked> {
        let mut t = self.tickets();
        let at = t.answered.iter().position(|(a, _)| *a == id)?;
        Some(t.answered.remove(at).1)
    }

    fn forget(&self, id: PickId) {
        let mut t = self.tickets();
        let answered = t.answered.len();
        t.answered.retain(|(a, _)| *a != id);
        if t.answered.len() == answered && t.running.iter().any(|(r, _)| *r == id) {
            t.forgotten.push(id);
        }
    }

    fn pending_pick(&self) -> Option<PendingPick> {
        self.tickets()
            .running
            .first()
            .map(|(_, request)| PendingPick {
                request: request.clone(),
                sheet: false,
            })
    }

    fn read(&self, _path: &Path) -> Result<Vec<u8>, FileError> {
        Err(FileError::Unsupported)
    }

    fn write(&self, path: &Path, bytes: &[u8], _intent: WriteIntent) -> Result<bool, FileError> {
        let host = self.host().ok_or(FileError::Unsupported)?;
        let name = path.to_string_lossy().into_owned();
        let path = if craft_web_host::is_absolute(&name) {
            name
        } else {
            host.files.borrow().target(&host.opts, &name)
        };
        let bytes = bytes.to_vec();
        wasm_bindgen_futures::spawn_local(async move {
            let message =
                match craft_web_host::write_file_making_dirs(&host.opts, &path, &bytes).await {
                    Ok(()) => format!("Saved {path}"),
                    Err(e) => {
                        log::error!("saving {path}: {e}");
                        format!("Could not save {path}: {e}")
                    }
                };
            host.messages.borrow_mut().push(message);
            host.repaint();
        });
        Ok(true)
    }

    fn last_folder(&self, _purpose: &str) -> Option<PathBuf> {
        self.host()
            .and_then(|h| h.files.borrow().last_dir.clone())
            .map(PathBuf::from)
    }

    /// A save goes to the document's own file, to a path WordCraft named (an absolute one, from
    /// a save picker or the agent), or, for a file that is not the open document's own (Save As,
    /// an export, a new document's first save), where the user picks in the window's save picker,
    /// unless an agent's request made it.
    fn save(&self, request: PickRequest, bytes: Vec<u8>) -> PickId {
        let Some(host) = self.host() else {
            return self.spawn(request, |_, _| {
                Box::pin(async { Picked::Unavailable("the editor is closed".into()) })
            });
        };
        let name = request
            .file_name
            .clone()
            .unwrap_or_else(|| DEFAULT_NAME.to_owned());
        let own = host.files.borrow().paths.contains_key(file_name(&name));
        let can_ask = host.picker.can_save() && !host.in_call.get();
        let full = wordcraft_ui_egui::keeps_everything(&name);
        let (path, ask) = if craft_web_host::is_absolute(&name) {
            (name.clone(), None)
        } else if own && !request.save_as {
            (host.files.borrow().target(&host.opts, &name), None)
        } else {
            let purpose = if request.save_as || full {
                "document"
            } else {
                "export"
            };
            (
                host.files.borrow().target(&host.opts, &name),
                can_ask.then_some(purpose),
            )
        };
        // A document saved under a name the user picked is that file from now on.
        let becomes = request.save_as || (ask == Some("document") && full);
        let name = file_name(&name).to_owned();
        self.spawn(request, move |host, _| {
            Box::pin(host.answer_save(name, path, ask, becomes, bytes))
        })
    }

    /// The window's picker answers with the file's bytes, not a path WordCraft could read again.
    fn can_pick(&self) -> bool {
        false
    }

    fn browser_saves(&self) -> bool {
        true
    }
}

/// An agent's `open_document` call: (JSON-RPC id, absolute path, its arguments). WordCraft's
/// own handling reads the file from disk, which the browser cannot; the host reads it through
/// loagentd instead.
fn open_request(line: &str, root: &str) -> Option<(Value, String, Value)> {
    let msg: Value = serde_json::from_str(line).ok()?;
    if msg.get("method")?.as_str()? != "tools/call"
        || msg["params"]["name"].as_str()? != "open_document"
    {
        return None;
    }
    let args = msg["params"]["arguments"].clone();
    let path = args["path"].as_str().unwrap_or("");
    let path = if craft_web_host::is_absolute(path) {
        path.to_owned()
    } else {
        format!("{}/{path}", root.trim_end_matches('/'))
    };
    Some((msg.get("id")?.clone(), path, args))
}

/// An agent's `screenshot` call (JSON-RPC id). It needs a drawn frame, so it goes through the
/// app's own control channel, which captures the next frame, instead of the synchronous handler.
fn screenshot_request(line: &str) -> Option<Value> {
    let msg: Value = serde_json::from_str(line).ok()?;
    (msg.get("method")?.as_str()? == "tools/call"
        && msg["params"]["name"].as_str()? == "screenshot")
        .then(|| msg.get("id").cloned())
        .flatten()
}

/// The reply to `screenshot` from the app's `ui.screenshot` answer, as WordCraft's MCP server
/// words it: the PNG and its size.
fn screenshot_reply(id: Value, answer: Result<Value, String>) -> String {
    let png = answer.and_then(|v| {
        if v.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(v
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("screenshot failed")
                .to_owned());
        }
        let r = &v["result"];
        match r.get("base64").and_then(Value::as_str) {
            Some(png) if !png.is_empty() => Ok((
                png.to_owned(),
                json!({"width": r["width"], "height": r["height"]}),
            )),
            _ => Err("the reply carried no picture".to_owned()),
        }
    });
    let result = match png {
        Ok((png, info)) => json!({"content": [
            {"type": "image", "data": png, "mimeType": "image/png"},
            {"type": "text", "text": info.to_string()},
        ], "isError": false}),
        Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
    };
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn tool_reply(id: Value, outcome: Result<String, String>) -> String {
    let (text, is_error) = match outcome {
        Ok(path) => (json!({ "opened": path }).to_string(), false),
        Err(e) => (e, true),
    };
    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": text}], "isError": is_error}})
        .to_string()
}

fn services(host: &Rc<Host>, intake: FileIntake) -> Services {
    let dirty = host.clone();
    Services {
        on_dirty: Some(Box::new(move |d: bool| dirty.dirty.set(d))),
        intake: Some(intake),
        ..Default::default()
    }
}

/// The open editor as an MCP backend: each call runs through WordCraft's control handler.
struct Live {
    app: Rc<RefCell<WordApp>>,
    ctx: egui::Context,
}

impl wordcraft_mcp::Backend for Live {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        // A document the agent creates or opens is the one the user should see: WordCraft keeps
        // showing the File page when it was there (upstream.md U-14).
        let shows_a_document = method == "engine.execute"
            && matches!(
                params.get("command").and_then(Value::as_str),
                Some("file.new" | "file.open")
            );
        let (request, _reply) = ControlRequest::new(method, params);
        let mut app = self.app.borrow_mut();
        let outcome = control::handle(&mut app, &self.ctx, &request);
        let ok = matches!(&outcome, Reply::Done(v) if v.get("ok").and_then(Value::as_bool) == Some(true));
        if ok && shows_a_document {
            app.ui.backstage = false;
        }
        drop(app);
        self.ctx.request_repaint();
        match outcome {
            Reply::Done(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => {
                Ok(v.get("result").cloned().unwrap_or(Value::Null))
            }
            Reply::Done(v) => Err(v
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_owned()),
            // Synthetic input is queued: the editor takes it in the coming frames.
            Reply::AfterInput => Ok(Value::Null),
            // `screenshot` calls go through the control channel (`Shell`); this is `ui.screenshot`
            // asked some other way.
            Reply::Screenshot { .. } => {
                Err("ask for a screenshot with the `screenshot` tool".into())
            }
            Reply::AfterJob(job) => Ok(json!({ "job": job })),
            _ => Err(format!(
                "{method} answers later, which the open editor does not support"
            )),
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "the WordCraft editor open in LoAgent".into()
    }
}

struct Shell {
    app: Rc<RefCell<WordApp>>,
    server: wordcraft_mcp::Server,
    link: Link,
    host: Rc<Host>,
    /// The app's control channel (screenshots).
    control: Sender<ControlRequest>,
    /// `screenshot` calls waiting for their frame: (JSON-RPC id, the app's answer).
    shots: Vec<(Value, Receiver<Value>)>,
    /// Feeds the files dropped on the canvas into the app's intake once the browser has read them.
    drops: IntakeSender,
}

impl Shell {
    /// Answers the screenshots whose frame was captured.
    fn answer_shots(&mut self) {
        let link = &self.link;
        self.shots.retain(|(id, answer)| {
            let answer = match answer.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(v) => Ok(v),
                Err(TryRecvError::Disconnected) => Err("the editor dropped the screenshot".into()),
            };
            link.send(&screenshot_reply(id.clone(), answer));
            false
        });
    }

    /// Opens the workspace files read since the last frame; the document shows. An agent's
    /// `open_document` is answered with how it went.
    fn open_requested(&mut self, app: &mut WordApp) {
        for open in std::mem::take(&mut *self.host.opens.borrow_mut()) {
            let outcome = open.bytes.and_then(|bytes| {
                let mut params = json!({
                    "path": file_name(&open.path),
                    "data": wordcraft_engine::cmd::insert::base64_encode(&bytes),
                });
                if let Some(password) = open
                    .call
                    .as_ref()
                    .and_then(|(_, args)| args.get("password"))
                    .filter(|p| !p.is_null())
                {
                    params["password"] = password.clone();
                }
                app.run("file.open", params)
            });
            match &outcome {
                Ok(_) => {
                    self.host.files.borrow_mut().opened(&open.path);
                    self.host.picker.opened(&open.path);
                    app.ui.backstage = false;
                }
                Err(e) => app.status(format!("Could not open {}: {e}", open.path)),
            }
            if let Some((id, _)) = open.call {
                self.link.send(&tool_reply(id, outcome.map(|_| open.path)));
            }
        }
    }
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let messages = std::mem::take(&mut *self.host.messages.borrow_mut());
        {
            let app = self.app.clone();
            let mut app = app.borrow_mut();
            for m in messages {
                app.status(m);
            }
            app.logic(ctx);
            self.open_requested(&mut app);
        }
        // The agent's requests, between frames, on the editor the user sees.
        for line in self.link.take() {
            if let Some((id, path, args)) = open_request(&line, &self.host.opts.root) {
                let host = self.host.clone();
                wasm_bindgen_futures::spawn_local(host.open(path, Some((id, args))));
                continue;
            }
            if let Some(id) = screenshot_request(&line) {
                let (request, answer) = ControlRequest::new("ui.screenshot", json!({}));
                match self.control.send(request) {
                    Ok(()) => self.shots.push((id, answer)),
                    Err(_) => self.link.send(&screenshot_reply(
                        id,
                        Err("the editor is not taking requests".into()),
                    )),
                }
                ctx.request_repaint();
                continue;
            }
            self.host.in_call.set(true);
            let reply = self.server.handle_line(&line);
            self.host.in_call.set(false);
            if let Some(reply) = reply {
                self.link.send(&reply);
            }
        }
    }

    /// Takes the browser's dropped files and reads them into the intake (browsers can't read
    /// them synchronously), then gives the coming passes the app's input, as WordCraft's web app
    /// does.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let dropped = std::mem::take(&mut raw.dropped_files);
        if !dropped.is_empty() {
            let drops = self.drops.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let mut files = Vec::with_capacity(dropped.len());
                for f in dropped {
                    let name = f
                        .path()
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "dropped".into());
                    match f.bytes_async().await {
                        Ok(bytes) => files.push(DroppedFile {
                            path: None,
                            name,
                            bytes: Some(Arc::from(bytes)),
                        }),
                        Err(e) => log::error!("couldn't read dropped file {name}: {e}"),
                    }
                }
                drops.dropped(files);
            });
        }
        let app = &self.app;
        embed::before_input(ctx, |out| app.borrow_mut().frame_input(out));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.borrow_mut().ui(ui);
        // The captured frame arrives as an event of a later pass; the app answers then.
        self.answer_shots();
        if !self.shots.is_empty() {
            ui.ctx().request_repaint();
        }
    }
}

/// A wake that asks `ctx` for a frame; callable from any task.
fn waker(ctx: &egui::Context) -> impl Fn() + Send + Sync + Clone + 'static {
    let ctx = ctx.clone();
    move || ctx.request_repaint()
}

/// The clipboard's copy path: eframe's own text copy is the browser's only write.
fn copy_out(ctx: &egui::Context, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
    let (index, text) = flavors
        .iter()
        .enumerate()
        .find(|(_, f)| f.mime == TEXT)
        .ok_or(ClipboardError::NoFormat)?;
    ctx.copy_text(String::from_utf8_lossy(&text.data).into_owned());
    Ok(index)
}

/// WordCraft mounted on a canvas; `index.js` wraps it for the window.
#[wasm_bindgen]
pub struct Mounted {
    runner: eframe::WebRunner,
    link: Link,
    host: Rc<Host>,
}

#[wasm_bindgen]
impl Mounted {
    /// Opens another file of the workspace in this editor.
    pub async fn open(&self, path: String) -> Result<(), JsValue> {
        let bytes = craft_web_host::read_file(&self.host.opts, &path)
            .await
            .map_err(js_err)?;
        self.host.opens.borrow_mut().push(Open {
            call: None,
            path,
            bytes: Ok(bytes),
        });
        self.host.repaint();
        Ok(())
    }

    /// The window brought this editor to the front: the agent's calls come here.
    pub fn focus(&self) {
        self.link.focus();
    }

    /// Whether there are unsaved changes (the window asks before closing the editor).
    pub fn dirty(&self) -> bool {
        self.host.dirty.get()
    }

    /// Stops the editor and disconnects from loagentd.
    pub fn destroy(&self) {
        self.link.close();
        self.runner.destroy();
    }
}

/// Starts WordCraft on `canvas`. `options` is the object [`Options`] describes.
#[wasm_bindgen]
pub async fn mount(
    canvas: web_sys::HtmlCanvasElement,
    options: JsValue,
) -> Result<Mounted, JsValue> {
    let _ = eframe::WebLogger::init(log::LevelFilter::Info);
    let json = js_sys::JSON::stringify(&options)
        .map_err(|_| js_err("mount: options must be an object"))?;
    let value: Value = serde_json::from_str(&String::from(json)).map_err(js_err)?;
    let opts = Options::parse(&value).map_err(js_err)?;
    let picker = Picker::from_options(&options);

    // The host's fonts (the CJK face WordCraft's web build leaves out) before anything is laid
    // out: for the documents, and for the interface (its web build embeds no Chinese face).
    let mut ui_faces = Vec::new();
    for url in &opts.fonts {
        match craft_web_host::fetch_bytes(url, None).await {
            Ok(bytes) => {
                let bytes: &'static [u8] = Box::leak(bytes.into_boxed_slice());
                if let Err(e) =
                    wordcraft_fonts::FontDb::global().install_font(file_name(url), bytes)
                {
                    log::warn!("font {url}: {e}");
                }
                let family: &'static str =
                    Box::leak(format!("LoAgent {}", file_name(url)).into_boxed_str());
                ui_faces.push(EmbeddedFace::new(family, "Regular", &["Hans"], bytes));
            }
            Err(e) => log::warn!("font {url}: {e}"),
        }
    }

    let host = Rc::new(Host {
        opts: opts.clone(),
        files: RefCell::new(Paths::default()),
        messages: RefCell::new(Vec::new()),
        ctx: RefCell::new(None),
        opens: RefCell::new(Vec::new()),
        dirty: Cell::new(false),
        picker,
        in_call: Cell::new(false),
    });
    if let Some(path) = opts.path.clone() {
        let bytes = craft_web_host::read_file(&opts, &path)
            .await
            .map_err(js_err)?;
        host.opens.borrow_mut().push(Open {
            call: None,
            path,
            bytes: Ok(bytes),
        });
    }
    let wake_host = Rc::downgrade(&host);
    let link = Link::connect(&opts, move || {
        if let Some(h) = wake_host.upgrade() {
            h.repaint();
        }
    });

    let runner = eframe::WebRunner::new();
    let (shell_host, shell_link) = (host.clone(), link.clone());
    let started = runner
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(move |cc| {
                let ctx = cc.egui_ctx.clone();
                *shell_host.ctx.borrow_mut() = Some(ctx.clone());
                // LoAgent's language rather than the browser's (the window may be English).
                let lang = Lang::from_pref(shell_host.opts.language.as_deref().unwrap_or(""));

                // The UI runtime, as WordCraft's web app installs it: the clipboard fed by the
                // browser's paste events, the system's appearance, the interface fonts.
                let frame_ctx = ctx.clone();
                let copy_ctx = ctx.clone();
                let clipboard = EventClipboard::new(
                    move || frame_ctx.cumulative_frame_nr(),
                    move |flavors| copy_out(&copy_ctx, flavors),
                )
                .with_wake(waker(&ctx));
                let spec = InstallSpec::new(ShellInfo::current(), Arc::new(NoWindows))
                    .app_id("wordcraft")
                    .system(SystemReader::start(waker(&ctx)))
                    .clipboard(Clipboard::new(clipboard));
                let fonts = wordcraft_ui_egui::ui_fonts(lang).craft_faces(&ui_faces);
                if let Err(e) = embed::install(&ctx, spec, &fonts) {
                    log::error!("WordCraft's UI runtime did not install: {e:?}");
                }

                // Files: the window's pickers, the workspace through loagentd.
                let files = WindowFiles::new(&shell_host, Wake::new(waker(&ctx)));
                let app_host = Arc::new(
                    craft::host::Host::builder(wordcraft_ui_egui::APP)
                        .i18n(wordcraft_ui_egui::i18n::catalogs())
                        .files(Arc::new(files))
                        .lang(lang.craft_lang())
                        .build(),
                );
                let (intake, drops) = FileIntake::new(Wake::new(waker(&ctx)));

                let region = wordcraft_ui_egui::i18n::system_region();
                let mut session = Session::new(wordcraft_engine::blank_document(&region));
                session.system_region = region;
                let (control, requests) = std::sync::mpsc::channel();
                let mut app = WordApp::new(session, services(&shell_host, intake))
                    .with_host(app_host)
                    .with_control(ControlChannel::new(requests));
                app.autosave = false;
                if let Some(language) = &shell_host.opts.language
                    && let Err(e) = app.run("ui.language", json!({ "value": language }))
                {
                    log::warn!("interface language {language}: {e}");
                }
                if shell_host.opts.path.is_none() {
                    app.start_screen();
                }
                let app = Rc::new(RefCell::new(app));
                let live = Live {
                    app: app.clone(),
                    ctx: ctx.clone(),
                };
                Ok(Box::new(Shell {
                    app,
                    server: wordcraft_mcp::Server::new(Box::new(live)),
                    link: shell_link,
                    host: shell_host,
                    control,
                    shots: Vec::new(),
                    drops,
                }))
            }),
        )
        .await;
    if let Err(e) = started {
        link.close();
        return Err(e);
    }
    Ok(Mounted { runner, link, host })
}
