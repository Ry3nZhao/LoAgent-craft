use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use craft_web_host::calls::{Calls, Write, write_files};
use craft_web_host::{Link, Options, Picker, b64, file_name, mcp};
use designcraft_engine::Session;
use designcraft_ui_egui::control::{self, Outcome};
use designcraft_ui_egui::{
    ControlRequest, DesignApp, ImportRequest, ImportedFile, Inbox, Services,
};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::plan;

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// The path a screenshot is "written" to: DesignCraft writes its capture through its write
/// service, which keeps it here instead.
const SHOT: &str = "loagent-screenshot-";

/// The files DesignCraft asks the window's picker for, by purpose (as its web build filters).
fn picker_extensions(purpose: &str) -> &'static [&'static str] {
    match purpose {
        "swatches" => &["ase"],
        "shortcuts" => &["json", "txt"],
        "place" => &[
            "png", "jpg", "jpeg", "gif", "webp", "tif", "tiff", "svg", "pdf", "psd", "eps",
        ],
        _ => &["designcraft", "idml", "indd", "indt"],
    }
}

/// What the editor's services, the agent's calls and the frame share.
struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    picker: Picker,
    /// The workspace file of each open document (uid → path): DesignCraft keeps only a name in
    /// the browser.
    files: RefCell<HashMap<u64, String>>,
    /// Documents File › Open picked, until they show up as open documents.
    picked: RefCell<Vec<String>>,
    /// The documents open after the last frame (uids): a new one is what was picked.
    known: RefCell<HashSet<u64>>,
    last_dir: RefCell<Option<String>>,
    /// The document on screen during the last UI pass (uid): what the editor's saves came from.
    subject: Cell<Option<u64>>,
    /// The agent's call being handled: what DesignCraft writes is part of its answer.
    in_call: Cell<bool>,
    call_writes: RefCell<Vec<Write>>,
    /// Files DesignCraft handed over (its Save in the browser, exports): (name, bytes).
    downloads: RefCell<Vec<(String, Vec<u8>)>>,
    /// Screenshots DesignCraft wrote ([`SHOT`] paths).
    shot_files: RefCell<HashMap<String, Vec<u8>>>,
    /// Documents an agent saved, marked saved once written: (uid, file).
    saved: RefCell<Vec<(u64, String)>>,
    /// Workspace documents to open: (path, bytes).
    opens: RefCell<Vec<(String, Vec<u8>)>>,
    inbox: Inbox,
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

    /// Where a file DesignCraft writes goes ([`plan::route`]); a new document's file is noted,
    /// and the window told once it is written.
    fn place(&self, name: &str, bytes: Vec<u8>) -> Result<Write, String> {
        let uid = self.subject.get();
        let file = uid.and_then(|u| self.files.borrow().get(&u).cloned());
        let last_dir = self.last_dir.borrow().clone();
        let (path, becomes) =
            match plan::route(&self.opts, name, file.as_deref(), last_dir.as_deref()) {
                plan::Save::InPlace(p) | plan::Save::Copy(p) => (p, false),
                plan::Save::Becomes(p) => {
                    if let Some(u) = uid {
                        self.files.borrow_mut().insert(u, p.clone());
                    }
                    (p, uid.is_some())
                }
            };
        if !plan::inside(&self.opts.root, &path) {
            return Err(format!(
                "{path}: outside the workspace ({})",
                self.opts.root
            ));
        }
        *self.last_dir.borrow_mut() = Some(plan::dir(&path));
        let write = Write::new(path.clone(), bytes);
        if !becomes {
            return Ok(write);
        }
        let picker = self.picker.clone();
        Ok(write.then(move || picker.opened(&path)))
    }

    /// A file DesignCraft writes through its write service (exports, rendered pages).
    fn write(self: &Rc<Self>, name: &str, bytes: &[u8]) -> Result<(), String> {
        if name.starts_with(SHOT) {
            self.shot_files
                .borrow_mut()
                .insert(name.to_owned(), bytes.to_vec());
            self.repaint();
            return Ok(());
        }
        let w = self.place(name, bytes.to_vec())?;
        if self.in_call.get() {
            self.call_writes.borrow_mut().push(w);
        } else {
            self.write_in_background(vec![w]);
        }
        Ok(())
    }

    /// File › Open, Place …: the window's picker, then the file through loagentd.
    async fn pick(self: Rc<Self>, request: ImportRequest) {
        let Some(path) = self
            .picker
            .pick(&request.purpose, picker_extensions(&request.purpose))
            .await
        else {
            return;
        };
        match craft_web_host::read_file(&self.opts, &path).await {
            Ok(bytes) => {
                if request.purpose == "open" && plan::is_document(&path) {
                    self.picked.borrow_mut().push(path.clone());
                }
                self.inbox
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(ImportedFile {
                        request,
                        name: file_name(&path).to_owned(),
                        bytes,
                    });
            }
            Err(e) => log::error!("could not open {path}: {e}"),
        }
        self.repaint();
    }
}

fn services(host: &Rc<Host>, calls: &Calls) -> Services {
    let (reads, writer, downloads, picker) =
        (calls.clone(), host.clone(), host.clone(), host.clone());
    let opts = host.opts.clone();
    Services {
        read: Some(Box::new(move |path: &str| reads.file(&opts.resolve(path)))),
        write: Some(Box::new(move |path: &str, bytes: &[u8]| {
            writer.write(path, bytes)
        })),
        // DesignCraft's Save in the browser: the document's bytes, by name ([`Shell::place_downloads`]).
        download: Some(Box::new(move |name: &str, bytes: &[u8]| {
            downloads
                .downloads
                .borrow_mut()
                .push((name.to_owned(), bytes.to_vec()));
            downloads.repaint();
            Ok(())
        })),
        open_async: host.picker.available().then(|| {
            Box::new(move |request: ImportRequest| {
                wasm_bindgen_futures::spawn_local(picker.clone().pick(request));
            }) as designcraft_ui_egui::OpenAsyncFn
        }),
        inbox: Some(host.inbox.clone()),
        ..Default::default()
    }
}

fn run_control(
    app: &mut DesignApp,
    ctx: &egui::Context,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let (request, _reply) = ControlRequest::new(method, params);
    let outcome = control::handle(app, ctx, &request);
    ctx.request_repaint();
    match outcome {
        Outcome::Done(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => {
            Ok(v.get("result").cloned().unwrap_or(Value::Null))
        }
        Outcome::Done(v) => Err(v
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("failed")
            .to_owned()),
        Outcome::Screenshot { .. } => Err("ask for a screenshot with the `screenshot` tool".into()),
    }
}

fn execute(
    app: &mut DesignApp,
    ctx: &egui::Context,
    command: &str,
    params: Value,
) -> Result<Value, String> {
    run_control(
        app,
        ctx,
        "engine.execute",
        json!({"command": command, "params": params}),
    )
}

/// Opens document bytes read from the workspace file `path`; a `.designcraft` file stays its file.
fn open_in(
    app: &mut DesignApp,
    ctx: &egui::Context,
    host: &Host,
    path: &str,
    bytes: &[u8],
) -> Result<Value, String> {
    let r = execute(
        app,
        ctx,
        "file.openBytes",
        json!({"name": file_name(path), "base64": b64::encode(bytes)}),
    )?;
    if let Some(d) = app.session.active() {
        host.known.borrow_mut().insert(d.uid);
        if plan::is_document(path) {
            host.files.borrow_mut().insert(d.uid, path.to_owned());
            host.picker.opened(path);
        }
    }
    *host.last_dir.borrow_mut() = Some(plan::dir(path));
    Ok(r)
}

/// The open editor as an MCP backend: each call runs through DesignCraft's control handler; the
/// files a call reads are read through loagentd first, what it writes is written before the
/// answer goes back ([`Calls`]).
struct Live {
    app: Rc<RefCell<DesignApp>>,
    ctx: egui::Context,
    host: Rc<Host>,
    calls: Calls,
}

impl Live {
    fn path(&self, p: &Value) -> Option<String> {
        p.get("path")
            .and_then(Value::as_str)
            .map(|s| self.host.opts.resolve(s))
    }

    fn written(&self, path: &str) -> Result<(), String> {
        if plan::inside(&self.host.opts.root, path) {
            Ok(())
        } else {
            Err(format!(
                "{path}: outside the workspace ({})",
                self.host.opts.root
            ))
        }
    }

    fn open(&mut self, path: &str) -> Result<Value, String> {
        let bytes = self.calls.file(path)?;
        open_in(
            &mut self.app.borrow_mut(),
            &self.ctx,
            &self.host,
            path,
            &bytes,
        )
    }

    /// `file.save` / `file.saveAs`: the document's bytes (`file.serialize`), written by the host
    /// (the answer waits); marked saved once written, and the file is its file from then on.
    fn save(&mut self, path: Option<String>) -> Result<Value, String> {
        let mut app = self.app.borrow_mut();
        let uid = app
            .session
            .active()
            .map(|d| d.uid)
            .ok_or("no document is open")?;
        let path =
            match path {
                Some(p) => p,
                None => self.host.files.borrow().get(&uid).cloned().ok_or(
                    "the document has no file in the workspace yet: save it with a `path`",
                )?,
            };
        self.written(&path)?;
        if !plan::is_document(&path) {
            return Err(format!(
                "{path}: DesignCraft saves .designcraft files; export others with file.exportIdml, file.exportPdf …"
            ));
        }
        let r = execute(&mut app, &self.ctx, "file.serialize", json!({}))?;
        let bytes = b64::decode(
            r.get("base64")
                .and_then(Value::as_str)
                .ok_or("the document carried no bytes")?,
        )?;
        let n = bytes.len();
        let (host, file) = (self.host.clone(), path.clone());
        self.calls
            .write(Write::new(path.clone(), bytes).then(move || {
                host.saved.borrow_mut().push((uid, file));
                host.repaint();
            }));
        Ok(json!({"path": path, "bytes": n}))
    }

    fn execute(&mut self, command: &str, mut p: Value) -> Result<Value, String> {
        let path = self.path(&p);
        match (command, path) {
            ("file.open", Some(path)) => return self.open(&path),
            (c, Some(path)) if plan::READS_DATA.contains(&c) => {
                let bytes = self.calls.file(&path)?;
                if let Some(o) = p.as_object_mut() {
                    o.remove("path");
                    o.insert("base64".into(), json!(b64::encode(&bytes)));
                    o.entry("name").or_insert_with(|| json!(file_name(&path)));
                }
            }
            ("file.save" | "file.saveAs", path) => return self.save(path),
            (c, Some(path)) if plan::WRITES_DATA.contains(&c) => {
                self.written(&path)?;
                if let Some(o) = p.as_object_mut() {
                    o.remove("path");
                }
                let mut r = execute(&mut self.app.borrow_mut(), &self.ctx, c, p)?;
                let bytes = match (
                    r.get("base64").and_then(Value::as_str),
                    r.get("text").and_then(Value::as_str),
                ) {
                    (Some(b), _) => b64::decode(b)?,
                    (None, Some(t)) => t.as_bytes().to_vec(),
                    _ => return Err(format!("{c} returned no file")),
                };
                if let Some(o) = r.as_object_mut() {
                    o.remove("base64");
                    o.remove("text");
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
}

impl designcraft_mcp::Backend for Live {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.host.in_call.set(true);
        let outcome = match method {
            "engine.execute" | "command" => {
                let command = params
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let p = params
                    .get("params")
                    .cloned()
                    .filter(|v| !v.is_null())
                    .unwrap_or_else(|| json!({}));
                self.execute(&command, p)
            }
            "app.open" => match self.path(&params) {
                Some(path) => self.open(&path),
                None => Err("app.open: missing `path`".into()),
            },
            "app.save" => {
                let path = self.path(&params);
                self.save(path)
            }
            "app.export" => match self.path(&params) {
                Some(path) => self.written(&path).and_then(|()| {
                    let mut p = params.clone();
                    p["path"] = json!(path);
                    run_control(&mut self.app.borrow_mut(), &self.ctx, method, p)
                }),
                None => run_control(&mut self.app.borrow_mut(), &self.ctx, method, params),
            },
            _ => run_control(&mut self.app.borrow_mut(), &self.ctx, method, params),
        };
        self.host.in_call.set(false);
        for w in std::mem::take(&mut *self.host.call_writes.borrow_mut()) {
            self.calls.write(w);
        }
        outcome
    }

    fn has_ui(&self) -> bool {
        true
    }

    /// `render_page` with a `path`: the PNG goes to the workspace with the answer.
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let path = self.host.opts.resolve(path);
        self.written(&path)?;
        self.calls.write(Write::new(path, bytes.to_vec()));
        Ok(())
    }

    fn describe(&self) -> String {
        "the DesignCraft editor open in LoAgent".into()
    }
}

/// A `screenshot` call waiting for its frame.
struct Shot {
    id: Value,
    /// Where DesignCraft "writes" the capture ([`SHOT`]).
    marker: String,
    /// The workspace file the agent asked for, if any.
    path: Option<String>,
    answer: Receiver<Value>,
}

struct Shell {
    app: Rc<RefCell<DesignApp>>,
    server: designcraft_mcp::Server,
    calls: Calls,
    link: Link,
    host: Rc<Host>,
    control: Sender<ControlRequest>,
    shots: Vec<Shot>,
    next_shot: u64,
}

impl Shell {
    /// Documents an agent's save wrote: saved now (DesignCraft's Save As marks it saved; in the
    /// browser it writes nothing).
    fn apply_saved(&mut self, ctx: &egui::Context) {
        let saved = std::mem::take(&mut *self.host.saved.borrow_mut());
        if saved.is_empty() {
            return;
        }
        let mut app = self.app.borrow_mut();
        let active = app.session.active_index();
        for (uid, file) in saved {
            let Some(i) = app.session.documents().iter().position(|d| d.uid == uid) else {
                continue;
            };
            app.session.set_active(i);
            if let Err(e) = execute(
                &mut app,
                ctx,
                "file.saveAs",
                json!({"path": file_name(&file)}),
            ) {
                log::warn!("marking saved: {e}");
            }
            self.host.files.borrow_mut().insert(uid, file.clone());
            self.host.picker.opened(&file);
            *self.host.last_dir.borrow_mut() = Some(plan::dir(&file));
        }
        if let Some(a) = active {
            app.session.set_active(a);
        }
    }

    /// What the editor handed over in the last UI pass (its Save in the browser).
    fn place_downloads(&mut self) {
        let downloads = std::mem::take(&mut *self.host.downloads.borrow_mut());
        let mut writes = Vec::new();
        for (name, bytes) in downloads {
            match self.host.place(&name, bytes) {
                Ok(w) => writes.push(w),
                Err(e) => log::error!("{e}"),
            }
        }
        self.host.write_in_background(writes);
    }

    fn open_requested(&mut self, ctx: &egui::Context) {
        let opens = std::mem::take(&mut *self.host.opens.borrow_mut());
        let mut app = self.app.borrow_mut();
        for (path, bytes) in opens {
            if let Err(e) = open_in(&mut app, ctx, &self.host, &path, &bytes) {
                log::error!("could not open {path}: {e}");
            }
        }
        // A document File › Open picked shows up as a new document: the picked file is its file.
        let mut known = self.host.known.borrow_mut();
        let mut picked = self.host.picked.borrow_mut();
        for d in app.session.documents() {
            if known.insert(d.uid)
                && !self.host.files.borrow().contains_key(&d.uid)
                && !picked.is_empty()
            {
                let path = picked.remove(0);
                *self.host.last_dir.borrow_mut() = Some(plan::dir(&path));
                self.host.picker.opened(&path);
                self.host.files.borrow_mut().insert(d.uid, path);
            }
        }
    }

    fn screenshot(&mut self, call: &mcp::ToolCall) {
        self.next_shot += 1;
        let marker = format!("{SHOT}{}.png", self.next_shot);
        let path = call
            .arguments
            .get("path")
            .and_then(Value::as_str)
            .map(|p| self.host.opts.resolve(p));
        let (request, answer) =
            ControlRequest::new("ui.screenshot", json!({"path": marker, "focus": false}));
        if self.control.send(request).is_err() {
            self.link.send(&mcp::tool_reply(
                &call.id,
                "the editor is not taking requests",
                true,
            ));
            return;
        }
        self.shots.push(Shot {
            id: call.id.clone(),
            marker,
            path,
            answer,
        });
    }

    fn answer_shots(&mut self, ctx: &egui::Context) {
        let mut waiting = Vec::new();
        for shot in std::mem::take(&mut self.shots) {
            let v = match shot.answer.try_recv() {
                Err(TryRecvError::Empty) => {
                    waiting.push(shot);
                    continue;
                }
                Ok(v) => v,
                Err(TryRecvError::Disconnected) => {
                    json!({"ok": false, "error": "the editor dropped the screenshot"})
                }
            };
            let png = self.host.shot_files.borrow_mut().remove(&shot.marker);
            let (png, r) = match (v.get("ok").and_then(Value::as_bool), png) {
                (Some(true), Some(png)) => (png, &v["result"]),
                (Some(true), None) => {
                    self.link.send(&mcp::tool_reply(
                        &shot.id,
                        "the editor wrote no picture",
                        true,
                    ));
                    continue;
                }
                _ => {
                    let e = v
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("screenshot failed");
                    self.link.send(&mcp::tool_reply(&shot.id, e, true));
                    continue;
                }
            };
            let info = json!({"width": r["width"], "height": r["height"], "path": shot.path});
            let reply = mcp::image_reply(&shot.id, &b64::encode(&png), &info);
            match shot.path {
                None => self.link.send(&reply),
                Some(path) => {
                    let (opts, link) = (self.host.opts.clone(), self.link.clone());
                    wasm_bindgen_futures::spawn_local(async move {
                        match craft_web_host::write_file(&opts, &path, &png).await {
                            Ok(()) => link.send(&reply),
                            Err(e) => {
                                link.send(&mcp::into_tool_error(&reply, &format!("{path}: {e}")))
                            }
                        }
                    });
                }
            }
        }
        self.shots = waiting;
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
        self.app.borrow_mut().logic(ctx);
        self.place_downloads();
        // The agent's requests, between frames, on the editor the user sees. A screenshot needs a
        // drawn frame: it goes through DesignCraft's control channel.
        let opts = self.host.opts.clone();
        let mut shots = Vec::new();
        let server = &mut self.server;
        self.calls.pump(
            |call| plan::reads(call, &opts),
            |line| {
                if let Some(call) = mcp::tool_call(line)
                    && call.name == "screenshot"
                {
                    shots.push(call);
                    return None;
                }
                server.handle_line(line)
            },
        );
        for call in shots {
            self.screenshot(&call);
            ctx.request_repaint();
        }
        self.answer_shots(ctx);
        let dirty = self
            .app
            .borrow()
            .session
            .documents()
            .iter()
            .any(|d| d.is_dirty());
        self.host.dirty.set(dirty);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let mut app = self.app.borrow_mut();
        // Dropped files go in through the inbox, as DesignCraft's web build reads them.
        for f in std::mem::take(&mut raw.dropped_files) {
            let request = app.import_request("drop");
            let (inbox, ctx) = (self.host.inbox.clone(), ctx.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let name = f
                    .path()
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "dropped".into());
                match f.bytes_async().await {
                    Ok(bytes) => {
                        inbox
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(ImportedFile {
                                request,
                                name,
                                bytes,
                            })
                    }
                    Err(e) => log::error!("couldn't read dropped file {name}: {e}"),
                }
                ctx.request_repaint();
            });
        }
        designcraft_ui_egui::drop_key_name_text(raw, ctx.text_edit_focused() || app.canvas_ime());
        app.raw_input_hook(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut app = self.app.borrow_mut();
        self.host.subject.set(app.session.active().map(|d| d.uid));
        app.ui(ui);
        drop(app);
        if !self.host.downloads.borrow().is_empty() {
            ui.ctx().request_repaint();
        }
        self.answer_shots(ui.ctx());
    }
}

/// DesignCraft mounted on a canvas; `index.js` wraps it for the window.
#[wasm_bindgen]
pub struct Mounted {
    runner: eframe::WebRunner,
    link: Link,
    host: Rc<Host>,
}

#[wasm_bindgen]
impl Mounted {
    /// Opens another document of the workspace in this editor.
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

/// Starts DesignCraft on `canvas`. `options` is the object [`Options`] describes.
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

    // The host's CJK face before the first frame: the interface's Chinese fallback and, for
    // documents with glyph fallback on, their text's (DesignCraft's web build has no Chinese face).
    for url in &opts.fonts {
        match craft_web_host::fetch_bytes(url, None).await {
            Ok(bytes) => {
                if designcraft_fonts::FontDb::global().add_font(bytes) == 0 {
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
        subject: Cell::new(None),
        in_call: Cell::new(false),
        call_writes: RefCell::new(Vec::new()),
        downloads: RefCell::new(Vec::new()),
        shot_files: RefCell::new(HashMap::new()),
        saved: RefCell::new(Vec::new()),
        opens: RefCell::new(Vec::new()),
        inbox: Inbox::default(),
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
                let (control, requests) = std::sync::mpsc::channel();
                // No sample: the file LoAgent opened, else DesignCraft's start page.
                let mut app = DesignApp::new(Session::new(), services(&shell_host, &shell_calls))
                    .with_control(requests);
                // LoAgent's language rather than the browser's.
                if let Some(language) = &shell_host.opts.language {
                    app.ui.language = plan::language(language);
                }
                // The craft UI framework's runtime, before the context's first pass: the whole
                // interface is the framework's, as in DesignCraft's web build.
                app.install_framework(&cc.egui_ctx);
                let app = Rc::new(RefCell::new(app));
                let live = Live {
                    app: app.clone(),
                    ctx: cc.egui_ctx.clone(),
                    host: shell_host.clone(),
                    calls: shell_calls.clone(),
                };
                Ok(Box::new(Shell {
                    app,
                    server: designcraft_mcp::Server::new(Box::new(live)),
                    calls: shell_calls,
                    link: shell_link,
                    host: shell_host,
                    control,
                    shots: Vec::new(),
                    next_shot: 0,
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
