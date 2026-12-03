use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};

use craft_web_host::calls::{Calls, Write, write_files};
use craft_web_host::{Link, Options, Picker, b64, file_name, mcp, parent};
use figcraft_engine::Session;
use figcraft_ui_egui::control::{self, ControlReply, ControlRequest};
use figcraft_ui_egui::{ContentsFuture, Services};
use figcraft_ui_egui::{FigApp, windows};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::plan;

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// The document on screen during the last UI pass: what the editor's saves came from.
#[derive(Clone, Default)]
struct Subject {
    uid: Option<u64>,
}

/// What the editor's services, the agent's calls and the frame share.
struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    picker: Picker,
    /// The workspace file of each open document (uid → path). FigCraft's own path stays empty:
    /// it cannot write one in the browser, and without one its Save hands the file over
    /// (`Services::download`).
    files: RefCell<HashMap<u64, String>>,
    /// Documents picked through File › Open, until they show up as open documents.
    picked: RefCell<Vec<String>>,
    /// The documents open after the last frame (uids): a new one is what was picked.
    known: RefCell<HashSet<u64>>,
    /// The folder of the last document opened or saved (new files go there).
    last_dir: RefCell<Option<String>>,
    subject: RefCell<Subject>,
    /// Files the editor handed over during a UI pass: (name, bytes).
    downloads: RefCell<Vec<(String, Vec<u8>)>>,
    /// Documents an agent saved, marked saved once written (uids).
    saved: RefCell<Vec<u64>>,
    /// Workspace documents to open: (path, bytes).
    opens: RefCell<Vec<(String, Vec<u8>)>>,
    dirty: Cell<bool>,
}

impl Host {
    fn repaint(&self) {
        if let Some(ctx) = self.ctx.borrow().as_ref() {
            ctx.request_repaint();
        }
    }

    fn write_in_background(self: &Rc<Self>, writes: Vec<Write>) {
        if writes.is_empty() {
            return;
        }
        let host = self.clone();
        wasm_bindgen_futures::spawn_local(async move {
            match write_files(&host.opts, writes).await {
                Ok(done) => log::info!("saved {}", done.join(", ")),
                Err(e) => log::error!("could not save {e}"),
            }
            host.repaint();
        });
    }
}

/// FigCraft's services in LoAgent's window: files come from the window's picker through
/// loagentd, and what FigCraft would download goes to the workspace.
struct HostServices(Rc<Host>);

impl Services for HostServices {
    fn pick_open_contents(&mut self, title: &str, exts: &[&str]) -> Option<ContentsFuture> {
        if !self.0.picker.available() {
            return None;
        }
        let (host, title) = (self.0.clone(), title.to_owned());
        let exts: Vec<String> = exts.iter().map(|e| e.to_string()).collect();
        Some(Box::pin(async move {
            let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
            let path = host.picker.pick(&title, &refs).await?;
            let name = file_name(&path).to_owned();
            Some(match craft_web_host::read_file(&host.opts, &path).await {
                Ok(bytes) => {
                    if plan::is_document(&path) {
                        host.picked.borrow_mut().push(path);
                    }
                    Ok((name, bytes))
                }
                Err(e) => Err(format!("Could not open {path}: {e}")),
            })
        }))
    }

    fn downloads(&self) -> bool {
        true
    }

    fn download(&mut self, name: &str, bytes: &[u8]) -> bool {
        self.0
            .downloads
            .borrow_mut()
            .push((name.to_owned(), bytes.to_vec()));
        self.0.repaint();
        true
    }

    fn open_url(&mut self, url: &str) {
        if let Some(w) = web_sys::window() {
            let _ = w.open_with_url_and_target(url, "_blank");
        }
    }

    fn system_language(&self) -> Option<String> {
        self.0.opts.language.as_deref().map(plan::language)
    }
}

/// The active document's uid.
fn active_uid(app: &FigApp) -> Option<u64> {
    app.session.docs.get(app.session.active).map(|d| d.uid)
}

/// Runs a control method on the editor, inside FigCraft's frame guard (as its control channel
/// does).
fn run_control(
    app: &mut FigApp,
    ctx: &egui::Context,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    let mut res = Err("internal error".to_owned());
    windows::guard(app, ctx, |app| {
        res = control::handle(app, ctx, method, params)
    });
    ctx.request_repaint();
    res
}

fn execute(
    app: &mut FigApp,
    ctx: &egui::Context,
    command: &str,
    params: Value,
) -> Result<Value, String> {
    run_control(
        app,
        ctx,
        "engine.execute",
        &json!({"command": command, "params": params}),
    )
}

/// Opens document bytes read from the workspace file `path`; a `.figcraft` file stays its file.
fn open_in(
    app: &mut FigApp,
    ctx: &egui::Context,
    host: &Host,
    path: &str,
    bytes: &[u8],
    mut p: Value,
) -> Result<Value, String> {
    if let Some(o) = p.as_object_mut() {
        o.remove("path");
        o.insert("data".into(), json!(b64::encode(bytes)));
        o.insert("name".into(), json!(file_name(path)));
    }
    let r = execute(app, ctx, "file.open", p)?;
    if plan::is_document(path)
        && let Some(uid) = active_uid(app)
    {
        host.files.borrow_mut().insert(uid, path.to_owned());
        host.picker.opened(path);
    }
    *host.last_dir.borrow_mut() = Some(parent(path).to_owned());
    Ok(r)
}

/// Marks the document `uid` saved (FigCraft's `file.markSaved` works on the active tab).
fn mark_saved(app: &mut FigApp, ctx: &egui::Context, uid: u64) {
    let Some(i) = app.session.docs.iter().position(|d| d.uid == uid) else {
        return;
    };
    let active = app.session.active;
    app.session.active = i;
    if let Err(e) = execute(app, ctx, "file.markSaved", json!({})) {
        log::warn!("marking saved: {e}");
    }
    if active < app.session.docs.len() {
        app.session.active = active;
    }
}

/// The open editor as an MCP backend: each call runs through FigCraft's control handler; the
/// commands that read or write files are done by the host ([`Calls`]).
struct Live {
    app: Rc<RefCell<FigApp>>,
    ctx: egui::Context,
    host: Rc<Host>,
    calls: Calls,
}

impl Live {
    fn execute(&mut self, command: &str, mut p: Value) -> Result<Value, String> {
        let path = p
            .get("path")
            .and_then(Value::as_str)
            .map(|s| self.host.opts.resolve(s));
        match (command, path) {
            ("file.open", Some(path)) => {
                let bytes = self.calls.file(&path)?;
                let mut app = self.app.borrow_mut();
                return open_in(&mut app, &self.ctx, &self.host, &path, &bytes, p);
            }
            (c, Some(path)) if plan::READS_DATA.contains(&c) => {
                let bytes = self.calls.file(&path)?;
                if let Some(o) = p.as_object_mut() {
                    o.remove("path");
                    o.insert("data".into(), json!(b64::encode(&bytes)));
                    o.insert("name".into(), json!(file_name(&path)));
                }
            }
            ("file.save" | "file.saveAs", path) if p.get("data").is_none() => {
                return self.save(path);
            }
            (c, Some(path)) if plan::WRITES_DATA.contains(&c) => {
                if let Some(o) = p.as_object_mut() {
                    o.remove("path");
                }
                let mut r = execute(&mut self.app.borrow_mut(), &self.ctx, c, p)?;
                let bytes = b64::decode(
                    r.get("data")
                        .and_then(Value::as_str)
                        .ok_or("the export carried no data")?,
                )?;
                if let Some(o) = r.as_object_mut() {
                    o.remove("data");
                    o.insert("path".into(), json!(path));
                    o.insert("bytes".into(), json!(bytes.len()));
                }
                self.calls.write(Write::new(path, bytes));
                return Ok(r);
            }
            _ => {}
        }
        execute(&mut self.app.borrow_mut(), &self.ctx, command, p)
    }

    /// `file.save` / `file.saveAs`: the document's bytes from FigCraft, written by the host (the
    /// answer waits for it), then marked saved; the file is its file from then on.
    fn save(&mut self, path: Option<String>) -> Result<Value, String> {
        let mut app = self.app.borrow_mut();
        let uid = active_uid(&app).ok_or("no document is open")?;
        let path =
            match path {
                Some(p) => plan::save_path(&p),
                None => self.host.files.borrow().get(&uid).cloned().ok_or(
                    "the document has no file in the workspace yet: save it with a `path`",
                )?,
            };
        let r = execute(&mut app, &self.ctx, "file.saveAs", json!({"data": true}))?;
        let bytes = b64::decode(
            r.get("data")
                .and_then(Value::as_str)
                .ok_or("the save carried no data")?,
        )?;
        let n = bytes.len();
        let host = self.host.clone();
        let file = path.clone();
        self.calls
            .write(Write::new(path.clone(), bytes).then(move || {
                host.files.borrow_mut().insert(uid, file.clone());
                host.picker.opened(&file);
                *host.last_dir.borrow_mut() = Some(parent(&file).to_owned());
                host.saved.borrow_mut().push(uid);
                host.repaint();
            }));
        Ok(json!({"path": path, "bytes": n}))
    }
}

impl figcraft_mcp::Backend for Live {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        match method {
            "engine.execute" => {
                let command = params
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or("missing `command`")?
                    .to_owned();
                let p = params
                    .get("params")
                    .cloned()
                    .filter(|v| !v.is_null())
                    .unwrap_or_else(|| json!({}));
                self.execute(&command, p)
            }
            // FigCraft's browser build has no event log (`wait_for_changes`); it would stop the page.
            "events.poll" => Err("events.poll is not available in LoAgent's window".into()),
            // A picture of the window needs a drawn frame: the `screenshot` tool's `window` form is
            // answered from the frame (`Shell`).
            "ui.screenshot" => Err("ask for the window with the `screenshot` tool".into()),
            _ => run_control(&mut self.app.borrow_mut(), &self.ctx, method, &params),
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "the FigCraft editor open in LoAgent".into()
    }
}

struct Shell {
    app: Rc<RefCell<FigApp>>,
    server: figcraft_mcp::Server,
    calls: Calls,
    link: Link,
    host: Rc<Host>,
    /// `screenshot` calls (of the window) waiting for their frame: JSON-RPC id, FigCraft's answer.
    shots: Vec<(Value, Receiver<ControlReply>)>,
}

impl Shell {
    /// Documents an agent's save wrote: saved now.
    fn apply_saved(&mut self, ctx: &egui::Context) {
        let saved = std::mem::take(&mut *self.host.saved.borrow_mut());
        let mut app = self.app.borrow_mut();
        for uid in saved {
            mark_saved(&mut app, ctx, uid);
        }
    }

    /// Writes what the editor handed over in the last UI pass ([`plan::route`]).
    fn place_downloads(&mut self) {
        let downloads = std::mem::take(&mut *self.host.downloads.borrow_mut());
        if downloads.is_empty() {
            return;
        }
        let subject = self.host.subject.borrow().clone();
        let file = subject
            .uid
            .and_then(|u| self.host.files.borrow().get(&u).cloned());
        let last_dir = self.host.last_dir.borrow().clone();
        let mut writes = Vec::new();
        for (name, bytes) in downloads {
            let write =
                match plan::route(&self.host.opts, &name, file.as_deref(), last_dir.as_deref()) {
                    plan::Save::InPlace(p) | plan::Save::Copy(p) => Write::new(p, bytes),
                    plan::Save::Becomes(p) => {
                        *self.host.last_dir.borrow_mut() = Some(parent(&p).to_owned());
                        match subject.uid {
                            Some(uid) => {
                                self.host.files.borrow_mut().insert(uid, p.clone());
                                let picker = self.host.picker.clone();
                                let file = p.clone();
                                Write::new(p, bytes).then(move || picker.opened(&file))
                            }
                            None => Write::new(p, bytes),
                        }
                    }
                };
            writes.push(write);
        }
        self.host.write_in_background(writes);
    }

    /// Documents LoAgent asked to open, and the files of documents picked in File › Open.
    fn open_requested(&mut self, ctx: &egui::Context) {
        let opens = std::mem::take(&mut *self.host.opens.borrow_mut());
        let mut app = self.app.borrow_mut();
        for (path, bytes) in opens {
            if let Err(e) = open_in(&mut app, ctx, &self.host, &path, &bytes, json!({})) {
                log::error!("could not open {path}: {e}");
            }
        }
        // A document File › Open picked shows up as a new document: the picked file is its file.
        let mut known = self.host.known.borrow_mut();
        let mut picked = self.host.picked.borrow_mut();
        for d in &app.session.docs {
            if known.insert(d.uid)
                && !self.host.files.borrow().contains_key(&d.uid)
                && !picked.is_empty()
            {
                let path = picked.remove(0);
                *self.host.last_dir.borrow_mut() = Some(parent(&path).to_owned());
                self.host.picker.opened(&path);
                self.host.files.borrow_mut().insert(d.uid, path);
            }
        }
    }

    /// Asks FigCraft's control channel for a picture of the window (it captures a drawn frame).
    fn screenshot(&mut self, ctx: &egui::Context, id: Value) {
        let (reply, answer) = std::sync::mpsc::channel();
        self.app.borrow_mut().control_queue.push(ControlRequest {
            id: id.clone(),
            method: "ui.screenshot".into(),
            params: json!({}),
            reply,
            state: Default::default(),
            // FigCraft's own roots: a screenshot reads no files.
            roots: None,
        });
        self.shots.push((id, answer));
        ctx.request_repaint();
    }

    fn answer_shots(&mut self, ctx: &egui::Context) {
        let link = &self.link;
        self.shots.retain(|(id, answer)| {
            let reply = match answer.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(ControlReply { result: Ok(v), .. }) => match v.get("data").and_then(Value::as_str) {
                    Some(png) => mcp::image_reply(
                        id,
                        png,
                        &json!({"source": "window", "width": v["width"], "height": v["height"]}),
                    ),
                    None => mcp::tool_reply(id, "the editor's picture carried no data", true),
                },
                Ok(ControlReply { result: Err(e), .. }) => mcp::tool_reply(id, &e, true),
                Err(TryRecvError::Disconnected) => mcp::tool_reply(id, "the editor dropped the screenshot", true),
            };
            link.send(&reply);
            false
        });
        if !self.shots.is_empty() {
            ctx.request_repaint();
        }
    }
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_saved(ctx);
        self.place_downloads();
        self.open_requested(ctx);
        {
            let mut app = self.app.borrow_mut();
            windows::guard(&mut app, ctx, |fig| fig.background_tick(ctx));
        }
        // The agent's requests, between frames, on the editor the user sees. A picture of the
        // window needs a drawn frame: it goes through FigCraft's control channel.
        let opts = self.host.opts.clone();
        let mut shots = Vec::new();
        let server = &mut self.server;
        self.calls.pump(
            |call| plan::reads(call, &opts),
            |line| {
                if let Some(call) = mcp::tool_call(line)
                    && call.name == "screenshot"
                    && call
                        .arguments
                        .get("window")
                        .is_some_and(|w| w.as_bool() == Some(true) || w.is_u64())
                {
                    shots.push(call.id);
                    return None;
                }
                server.handle_line(line)
            },
        );
        for id in shots {
            self.screenshot(ctx, id);
        }
        self.answer_shots(ctx);
        let dirty = self.app.borrow().session.docs.iter().any(|d| d.is_dirty());
        self.host.dirty.set(dirty);
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        let mut app = self.app.borrow_mut();
        let events = windows::take_input(&mut app, raw.viewport_id);
        raw.events.extend(events);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut app = self.app.borrow_mut();
        *self.host.subject.borrow_mut() = Subject {
            uid: active_uid(&app),
        };
        app.ui(ui);
        drop(app);
        self.answer_shots(ui.ctx());
    }
}

/// FigCraft mounted on a canvas; `index.js` wraps it for the window.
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
        self.host.opens.borrow_mut().push((path, bytes));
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

/// Starts FigCraft on `canvas`. `options` is the object [`Options`] describes.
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

    // The host's CJK face before the first frame: canvas text falls back to it, and with a
    // Chinese face present FigCraft's web build allows its Chinese interface.
    for url in &opts.fonts {
        match craft_web_host::fetch_bytes(url, None).await {
            Ok(bytes) => {
                if figcraft_text::load_font_bytes(bytes).is_empty() {
                    log::warn!("font {url}: no face added");
                }
            }
            Err(e) => log::warn!("font {url}: {e}"),
        }
    }

    let host = Rc::new(Host {
        opts: opts.clone(),
        ctx: RefCell::new(None),
        picker,
        files: RefCell::new(HashMap::new()),
        picked: RefCell::new(Vec::new()),
        known: RefCell::new(HashSet::new()),
        last_dir: RefCell::new(None),
        subject: RefCell::new(Subject::default()),
        downloads: RefCell::new(Vec::new()),
        saved: RefCell::new(Vec::new()),
        opens: RefCell::new(Vec::new()),
        dirty: Cell::new(false),
    });
    if let Some(path) = opts.path.clone() {
        let bytes = craft_web_host::read_file(&opts, &path)
            .await
            .map_err(js_err)?;
        host.opens.borrow_mut().push((path, bytes));
    }
    let wake = {
        let host = Rc::downgrade(&host);
        move || {
            if let Some(h) = host.upgrade() {
                h.repaint();
            }
        }
    };
    let link = Link::connect(&opts, wake.clone());
    let calls = Calls::new(link.clone(), opts.clone(), wake);

    let runner = eframe::WebRunner::new();
    let (shell_host, shell_calls, shell_link) = (host.clone(), calls.clone(), link.clone());
    let started = runner
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(move |cc| {
                *shell_host.ctx.borrow_mut() = Some(cc.egui_ctx.clone());
                // No Untitled document: the file LoAgent opened, else FigCraft's home screen.
                let mut session = Session::empty();
                // LoAgent's language rather than the browser's.
                if let Some(language) = &shell_host.opts.language {
                    session.prefs.language = plan::language(language);
                }
                let app = FigApp::new(session, Box::new(HostServices(shell_host.clone())));
                let app = Rc::new(RefCell::new(app));
                let live = Live {
                    app: app.clone(),
                    ctx: cc.egui_ctx.clone(),
                    host: shell_host.clone(),
                    calls: shell_calls.clone(),
                };
                Ok(Box::new(Shell {
                    app,
                    server: figcraft_mcp::Server::new(Box::new(live)),
                    calls: shell_calls,
                    link: shell_link,
                    host: shell_host,
                    shots: Vec::new(),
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
