use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use craft_web_host::calls::{Calls, Write, write_files};
use craft_web_host::mcp;
use craft_web_host::saves::{self, Save};
use craft_web_host::{Link, Options, Picker, extension, file_name, parent};
use gridcraft_engine::Session;
use gridcraft_engine::io::{self, FileKind};
use gridcraft_engine::model::Workbook;
use gridcraft_ui_egui::control::{self, Outcome};
use gridcraft_ui_egui::{ControlRequest, Inbox, Services, SheetApp};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::plan::{self, Bytes};

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// The workbook on screen during the last UI pass: what the editor's saves came from.
#[derive(Clone, Default)]
struct Subject {
    uid: Option<u64>,
    title: String,
}

/// A workbook written: its uid, the version written, and the file (now its file).
type Saved = (u64, Arc<Workbook>, String);

/// What the editor's services, the agent's calls and the frame share.
struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    inbox: Inbox,
    /// The window's file picker (File › Open, Insert › Pictures).
    picker: Picker,
    /// The workspace file of each open workbook (document uid → path). The engine's own path
    /// stays empty, so its saves come to `downloads`.
    files: RefCell<HashMap<u64, String>>,
    /// The folder of the last workbook opened or saved (new files go there).
    last_dir: RefCell<Option<String>>,
    subject: RefCell<Subject>,
    /// Files the editor handed over during a UI pass: (name, bytes).
    downloads: RefCell<Vec<(String, Vec<u8>)>>,
    /// Workbooks written, marked saved at the next frame.
    saved: RefCell<Vec<Saved>>,
    /// Messages from writes that finished between frames: (text, is an error).
    messages: RefCell<Vec<(String, bool)>>,
    /// Workspace files to open: (path, bytes).
    opens: RefCell<Vec<(String, Vec<u8>)>>,
    /// Whether an open workbook has unsaved changes (checked after each frame).
    dirty: Cell<bool>,
}

impl Host {
    fn repaint(&self) {
        if let Some(ctx) = self.ctx.borrow().as_ref() {
            ctx.request_repaint();
        }
    }

    fn tell(&self, message: String, error: bool) {
        self.messages.borrow_mut().push((message, error));
        self.repaint();
    }

    /// A write that marks the workbook `uid` saved as `version` once it is done.
    fn saving(
        self: &Rc<Self>,
        path: String,
        bytes: Vec<u8>,
        uid: u64,
        version: Arc<Workbook>,
    ) -> Write {
        let (host, file) = (self.clone(), path.clone());
        Write::new(path, bytes).then(move || {
            host.saved.borrow_mut().push((uid, version, file));
            host.repaint();
        })
    }

    /// Writes files the editor produced; the outcome shows as a toast (or a message box).
    fn write_in_background(self: &Rc<Self>, writes: Vec<Write>) {
        if writes.is_empty() {
            return;
        }
        let host = self.clone();
        wasm_bindgen_futures::spawn_local(async move {
            match write_files(&host.opts, writes).await {
                Ok(done) => host.tell(format!("Saved {}", done.join(", ")), false),
                Err(e) => {
                    log::error!("saving: {e}");
                    host.tell(format!("Could not save {e}"), true);
                }
            }
        });
    }

    /// File › Open: a workbook from the window's picker, opened with its workspace file.
    async fn pick_workbook(self: Rc<Self>) {
        let Some(path) = self
            .picker
            .pick("document", plan::picker_extensions("document"))
            .await
        else {
            return;
        };
        match craft_web_host::read_file(&self.opts, &path).await {
            Ok(bytes) => {
                self.opens.borrow_mut().push((path, bytes));
                self.repaint();
            }
            Err(e) => self.tell(format!("Could not open {path}: {e}"), true),
        }
    }

    /// Insert › Pictures: a picture from the window's picker, into the dialog's inbox.
    async fn pick_picture(self: Rc<Self>, inbox: Inbox) {
        let Some(path) = self
            .picker
            .pick("picture", plan::picker_extensions("picture"))
            .await
        else {
            return;
        };
        match craft_web_host::read_file(&self.opts, &path).await {
            Ok(bytes) => {
                inbox
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push((file_name(&path).to_owned(), bytes));
                self.repaint();
            }
            Err(e) => self.tell(format!("Could not open {path}: {e}"), true),
        }
    }
}

/// Opens the bytes of the workspace file `path` in the editor (`extra`: `file.open`'s
/// `password`, `csvAsText`). A workbook GridCraft saves back to keeps `path` as its file; one
/// already open comes to the front instead. The answer is `file.open`'s.
fn open_in(
    app: &mut SheetApp,
    host: &Host,
    path: &str,
    bytes: &[u8],
    extra: &Value,
) -> Result<Value, String> {
    let open = host
        .files
        .borrow()
        .iter()
        .find(|(_, f)| f.as_str() == path)
        .and_then(|(uid, _)| app.session.document_index(*uid));
    if let Some(i) = open {
        app.session.set_active(i);
        app.after_engine();
        host.picker.opened(path);
        return Ok(json!({"index": i, "alreadyOpen": true}));
    }
    let mut params = json!({"name": path, "base64": io::base64_encode(bytes)});
    for k in ["password", "csvAsText"] {
        if let Some(v) = extra.get(k).filter(|v| !v.is_null()) {
            params[k] = v.clone();
        }
    }
    let r = app.run("file.open", params);
    if let Ok(r) = &r {
        app.after_open(None, r);
    }
    app.after_engine();
    let r = r?;
    // A workbook decrypted with its password has no file to save to, so Save never replaces
    // the encrypted original with an unprotected copy (as in the engine).
    let decrypted = r
        .get("warnings")
        .and_then(Value::as_array)
        .is_some_and(|w| w.iter().any(|w| w.as_str() == Some(io::DECRYPTED_NOTICE)));
    if let Some(d) = app.session.active()
        && plan::is_workbook(path)
        && !decrypted
    {
        host.files.borrow_mut().insert(d.uid, path.to_owned());
        host.picker.opened(path);
    }
    *host.last_dir.borrow_mut() = Some(parent(path).to_owned());
    Ok(r)
}

/// Marks the workbook `uid` saved as `version`, under `file`.
fn mark_saved(app: &mut SheetApp, uid: u64, version: &Arc<Workbook>, file: &str) {
    let Some(i) = app.session.document_index(uid) else {
        return;
    };
    let active = app.session.active_index();
    if i != active {
        app.session.set_active(i);
    }
    if let Some(d) = app.session.active_mut() {
        d.saved = version.clone();
        d.title = file_name(file).to_owned();
    }
    if i != active {
        app.session.set_active(active);
    }
}

fn services(host: &Rc<Host>) -> Services {
    let (download, open, picture) = (host.clone(), host.clone(), host.clone());
    let open_async = host.picker.available().then(|| {
        Box::new(move || wasm_bindgen_futures::spawn_local(open.clone().pick_workbook()))
            as Box<dyn Fn()>
    });
    let pick_picture_async = host.picker.available().then(|| {
        Box::new(move |inbox: Inbox| {
            wasm_bindgen_futures::spawn_local(picture.clone().pick_picture(inbox));
        }) as Box<dyn Fn(Inbox)>
    });
    Services {
        open_async,
        pick_picture_async,
        // No file paths: Save, Save As and the exports hand over bytes (the web path), which the
        // host writes to the workspace (`Shell::place_downloads`).
        download: Some(Box::new(move |name: &str, bytes: &[u8]| {
            download
                .downloads
                .borrow_mut()
                .push((name.to_owned(), bytes.to_vec()));
            download.repaint();
        })),
        inbox: Some(host.inbox.clone()),
        ..Default::default()
    }
}

/// Whether the host does `command` itself (it reads or writes a file by path).
fn host_does(command: &str) -> bool {
    plan::reads_as(command).is_some()
        || matches!(
            command,
            "file.save"
                | "file.saveAs"
                | "file.exportCsv"
                | "file.exportHtml"
                | "file.exportPdf"
                | "file.print"
        )
}

/// The open editor as an MCP backend: each call runs through GridCraft's control handler; the
/// commands that read or write files are done by the host ([`Calls`]).
struct Live {
    app: Rc<RefCell<SheetApp>>,
    ctx: egui::Context,
    host: Rc<Host>,
    calls: Calls,
}

impl Live {
    fn control(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        let outcome = {
            let mut app = self.app.borrow_mut();
            control::handle(&mut app, &self.ctx, method, params)
        };
        match outcome {
            Outcome::Done(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => {
                Ok(v.get("result").cloned().unwrap_or(Value::Null))
            }
            Outcome::Done(v) => Err(v
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_owned()),
            // `screenshot` calls go through the control channel (`Shell`); this is `ui.screenshot`
            // asked some other way.
            Outcome::Screenshot { .. } => {
                Err("ask for a screenshot with the `screenshot` tool".into())
            }
        }
    }

    fn execute(&mut self, command: &str, mut p: Value) -> Result<Value, String> {
        let path = p
            .get("path")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| self.host.opts.resolve(s));
        match command {
            "file.save" | "file.saveAs" => return self.save(command, path),
            "file.exportCsv" => return self.export(&p, path, "csv"),
            "file.exportHtml" => return self.export(&p, path, "html"),
            "file.exportPdf" | "file.print" => return self.pdf(command, p, path),
            _ => {}
        }
        if let (Some(how), Some(path)) = (plan::reads_as(command), path)
            && p.get("base64").is_none()
            && p.get("text").is_none()
        {
            let bytes = self.calls.file(&path)?;
            if command == "file.open" {
                let mut app = self.app.borrow_mut();
                return open_in(&mut app, &self.host, &path, &bytes, &p);
            }
            if let Some(o) = p.as_object_mut() {
                o.remove("path");
                match how {
                    Bytes::Base64 => o.insert("base64".into(), json!(io::base64_encode(&bytes))),
                    Bytes::Text => o.insert(
                        "text".into(),
                        json!(String::from_utf8_lossy(&bytes).into_owned()),
                    ),
                };
            }
        }
        self.control("engine.execute", &json!({"command": command, "params": p}))
    }

    /// `file.save` / `file.saveAs`: the workbook's bytes (drafts settled, as the editor's own
    /// Save does), written by the host before the answer; a full-fidelity format then counts as
    /// saved and becomes the workbook's file, as in the engine. A `.pdf` is an export.
    fn save(&mut self, command: &str, path: Option<String>) -> Result<Value, String> {
        let (uid, own) = {
            let app = self.app.borrow();
            let d = app.session.active().ok_or("no workbook is open")?;
            (d.uid, self.host.files.borrow().get(&d.uid).cloned())
        };
        let path = match path {
            Some(p) => p,
            None if command == "file.save" => {
                own.ok_or("this workbook has never been saved: pass `path`")?
            }
            None => return Err(format!("{command}: missing `path`")),
        };
        if extension(&path) == "pdf" {
            return self.pdf("file.exportPdf", json!({}), Some(path));
        }
        let ext = extension(&path);
        let format = if ext.is_empty() { "xlsx" } else { ext.as_str() };
        let mut app = self.app.borrow_mut();
        let r = app.run("file.saveBytes", json!({"format": format}))?;
        let bytes = r
            .get("base64")
            .and_then(Value::as_str)
            .and_then(io::base64_decode)
            .ok_or("file.saveBytes gave no bytes")?;
        let version = app
            .session
            .active()
            .filter(|d| d.uid == uid)
            .map(|d| d.wb.clone())
            .ok_or("the workbook closed while saving")?;
        let full = matches!(
            FileKind::from_path(&path),
            Some(FileKind::Xlsx | FileKind::Json)
        );
        let n = bytes.len();
        self.calls.write(if full {
            self.host.saving(path.clone(), bytes, uid, version)
        } else {
            Write::new(path.clone(), bytes)
        });
        Ok(json!({"path": path, "bytes": n}))
    }

    /// `file.exportCsv` / `file.exportHtml`, as the engine does them, written by the host.
    fn export(&mut self, p: &Value, path: Option<String>, ext: &str) -> Result<Value, String> {
        let path = path.ok_or("file.export: missing `path`")?;
        let target = plan::with_extension(&path, ext);
        let app = self.app.borrow();
        let d = app.session.active().ok_or("no workbook is open")?;
        let wb = (*d.wb).clone();
        if let Some(sheet) = p.get("sheet").filter(|s| !s.is_null()) {
            let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
            wb.set_active_sheet(plan::sheet_index(sheet, &names)?);
        }
        let values = p.get("values").and_then(Value::as_bool) == Some(true);
        let bytes = if ext == "csv" && values {
            io::csv_values_bytes(&wb)
        } else {
            io::save_bytes(&wb, &target)
        }
        .map_err(|e| e.to_string())?;
        let n = bytes.len();
        self.calls.write(Write::new(target.clone(), bytes));
        Ok(json!({"path": target, "bytes": n}))
    }

    /// `file.exportPdf` / `file.print`: the engine makes the PDF (without a path it hands the
    /// bytes back), the host writes it to `path`.
    fn pdf(&mut self, command: &str, mut p: Value, path: Option<String>) -> Result<Value, String> {
        if let Some(o) = p.as_object_mut() {
            o.remove("path");
        }
        let mut r = self.app.borrow_mut().session.run(command, p)?;
        let Some(path) = path else { return Ok(r) };
        let bytes = r
            .get("base64")
            .and_then(Value::as_str)
            .and_then(io::base64_decode)
            .ok_or("the PDF came back empty")?;
        self.calls.write(Write::new(path.clone(), bytes));
        if let Some(o) = r.as_object_mut() {
            if command == "file.exportPdf" {
                o.remove("base64");
            }
            o.insert("path".into(), json!(path));
        }
        Ok(r)
    }

    /// `document.inspect`, with the workbook's workspace file as its path (the engine's stays
    /// empty): `save_workbook` without a path looks there.
    fn inspect(&mut self, params: &Value) -> Result<Value, String> {
        let mut r = self.control("document.inspect", params)?;
        let file = {
            let app = self.app.borrow();
            app.session
                .active()
                .and_then(|d| self.host.files.borrow().get(&d.uid).cloned())
        };
        if let (Some(f), Some(o)) = (file, r.as_object_mut())
            && o.get("path").is_none_or(Value::is_null)
        {
            o.insert("path".into(), json!(f));
        }
        Ok(r)
    }
}

impl gridcraft_mcp::Backend for Live {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let outcome = match method {
            "engine.execute" | "command" | "ui.menu.invoke" => {
                let command = params
                    .get("command")
                    .or(params.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if host_does(&command) {
                    let p = params
                        .get("params")
                        .cloned()
                        .filter(|v| !v.is_null())
                        .unwrap_or_else(|| json!({}));
                    self.execute(&command, p)
                } else {
                    self.control(method, &params)
                }
            }
            "document.inspect" => self.inspect(&params),
            "app.open" => self.execute("file.open", params),
            "app.save" => self.execute("file.save", params),
            // A command called by its id as the method.
            m if host_does(m) => self.execute(m, params),
            _ => self.control(method, &params),
        };
        self.ctx.request_repaint();
        outcome
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "the GridCraft editor open in LoAgent".into()
    }
}

/// A `screenshot` call waiting for its frame: JSON-RPC id, the app's answer, and the workspace
/// file the picture goes to (GridCraft's tool takes a `path`).
struct Shot {
    id: Value,
    answer: Receiver<Value>,
    path: Option<String>,
}

struct Shell {
    app: Rc<RefCell<SheetApp>>,
    server: gridcraft_mcp::Server,
    calls: Calls,
    link: Link,
    host: Rc<Host>,
    /// The app's control channel (screenshots).
    control: Sender<ControlRequest>,
    shots: Vec<Shot>,
}

impl Shell {
    /// Answers the screenshots whose frame was captured: the PNG is written to the call's `path`
    /// through loagentd, as the desktop app writes it, and shown to the agent as well.
    fn answer_shots(&mut self) {
        let (link, opts) = (&self.link, &self.host.opts);
        self.shots.retain(|shot| {
            let answer = match shot.answer.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(v) => plan::screenshot_picture(&v),
                Err(TryRecvError::Disconnected) => Err("the editor dropped the screenshot".into()),
            };
            let (png, size) = match answer {
                Ok(p) => p,
                Err(e) => {
                    link.send(&mcp::tool_reply(&shot.id, &e, true));
                    return false;
                }
            };
            let Some(path) = shot.path.clone() else {
                link.send(&mcp::image_reply(&shot.id, &png, &size));
                return false;
            };
            let Some(bytes) = io::base64_decode(&png) else {
                link.send(&mcp::tool_reply(
                    &shot.id,
                    "the screenshot is not valid base64",
                    true,
                ));
                return false;
            };
            let (link, opts, id) = (link.clone(), opts.clone(), shot.id.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let reply = match write_files(&opts, vec![Write::new(path.clone(), bytes)]).await {
                    Ok(_) => mcp::image_reply(
                        &id,
                        &png,
                        &json!({"path": path, "width": size["width"], "height": size["height"]}),
                    ),
                    Err(e) => mcp::tool_reply(&id, &e, true),
                };
                link.send(&reply);
            });
            false
        });
    }

    /// Workbooks written since the last frame: saved as the version written.
    fn apply_saved(&mut self) {
        let saved = std::mem::take(&mut *self.host.saved.borrow_mut());
        if saved.is_empty() {
            return;
        }
        let mut app = self.app.borrow_mut();
        for (uid, version, file) in saved {
            self.host.files.borrow_mut().insert(uid, file.clone());
            self.host.picker.opened(&file);
            *self.host.last_dir.borrow_mut() = Some(parent(&file).to_owned());
            mark_saved(&mut app, uid, &version, &file);
        }
    }

    /// Writes what the editor handed over in the last UI pass (`saves::route`).
    fn place_downloads(&mut self) {
        let downloads = std::mem::take(&mut *self.host.downloads.borrow_mut());
        if downloads.is_empty() {
            return;
        }
        let subject = self.host.subject.borrow().clone();
        let app = self.app.borrow();
        let open = subject
            .uid
            .and_then(|u| app.session.documents().iter().find(|d| d.uid == u));
        let file = subject
            .uid
            .and_then(|u| self.host.files.borrow().get(&u).cloned());
        let last_dir = self.host.last_dir.borrow().clone();
        let mut writes = Vec::new();
        for (name, bytes) in downloads {
            let route = saves::route(
                &self.host.opts,
                &plan::NAMING,
                &name,
                file.as_deref(),
                &subject.title,
                last_dir.as_deref(),
            );
            match route {
                // In the workbook's own format (an .xlsm keeps its macros).
                Save::InPlace(path) => match open {
                    Some(d) => match io::save_bytes(&d.wb, &path) {
                        Ok(b) => writes.push(self.host.saving(path, b, d.uid, d.wb.clone())),
                        Err(e) => self.host.tell(format!("Could not save {path}: {e}"), true),
                    },
                    None => writes.push(Write::new(path, bytes)),
                },
                Save::Becomes(path) => match open {
                    Some(d) => writes.push(self.host.saving(path, bytes, d.uid, d.wb.clone())),
                    None => writes.push(Write::new(path, bytes)),
                },
                Save::Copy(path) => writes.push(Write::new(path, bytes)),
            }
        }
        drop(app);
        self.host.write_in_background(writes);
    }

    /// Workbooks LoAgent or the picker asked to open.
    fn open_requested(&mut self) {
        let opens = std::mem::take(&mut *self.host.opens.borrow_mut());
        let mut app = self.app.borrow_mut();
        for (path, bytes) in opens {
            if let Err(e) = open_in(&mut app, &self.host, &path, &bytes, &Value::Null) {
                app.message = Some((
                    "GridCraft".into(),
                    format!(
                        "Could not open {path}: {}",
                        gridcraft_ui_egui::clean_error(&e)
                    ),
                ));
            }
        }
    }
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_saved();
        self.place_downloads();
        self.open_requested();
        // Dropped files, read asynchronously (browsers can't read them synchronously), as
        // GridCraft's web app does.
        for f in ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files)) {
            let inbox = self.host.inbox.clone();
            let ctx = ctx.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let name = f
                    .path()
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "dropped.xlsx".into());
                match f.bytes_async().await {
                    Ok(bytes) => {
                        inbox
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((name, bytes));
                        ctx.request_repaint();
                    }
                    Err(e) => log::error!("couldn't read dropped file {name}: {e}"),
                }
            });
        }
        {
            let messages = std::mem::take(&mut *self.host.messages.borrow_mut());
            let mut app = self.app.borrow_mut();
            for (m, error) in messages {
                if error {
                    app.message = Some(("GridCraft".into(), m));
                } else {
                    app.toast = Some((m, gridcraft_ui_egui::now_ms()));
                }
            }
            app.logic(ctx);
            app.close_path(ctx);
        }
        // The agent's requests, between frames, on the editor the user sees. A screenshot needs a
        // drawn frame, so it goes through the app's own control channel, which captures the next
        // one, instead of the synchronous handler; `answer_shots` replies once it is there.
        let opts = self.host.opts.clone();
        let (server, shots, control) = (&mut self.server, &mut self.shots, &self.control);
        self.calls.pump(
            |call| plan::reads(call, &opts),
            |line| {
                if let Some(call) = mcp::tool_call(line)
                    && call.name == "screenshot"
                {
                    let (request, answer) = ControlRequest::new("ui.screenshot", json!({}));
                    if control.send(request).is_err() {
                        return Some(mcp::tool_reply(
                            &call.id,
                            "the editor is not taking requests",
                            true,
                        ));
                    }
                    let path = call
                        .arguments
                        .get("path")
                        .and_then(Value::as_str)
                        .filter(|p| !p.is_empty())
                        .map(|p| opts.resolve(p));
                    shots.push(Shot {
                        id: call.id,
                        answer,
                        path,
                    });
                    return None;
                }
                server.handle_line(line)
            },
        );
        self.answer_shots();
        if !self.shots.is_empty() {
            ctx.request_repaint();
        }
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
        app.raw_input_hook(ctx, raw);
        app.before_input(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut app = self.app.borrow_mut();
        *self.host.subject.borrow_mut() = Subject {
            uid: app.session.active().map(|d| d.uid),
            title: app
                .session
                .active()
                .map(|d| d.display_title())
                .unwrap_or_default(),
        };
        app.ui(ui);
        drop(app);
        // The captured frame arrives as an event of a later pass; the app answers then.
        self.answer_shots();
        if !self.shots.is_empty() {
            ui.ctx().request_repaint();
        }
    }
}

/// GridCraft mounted on a canvas; `index.js` wraps it for the window.
#[wasm_bindgen]
pub struct Mounted {
    runner: eframe::WebRunner,
    link: Link,
    host: Rc<Host>,
}

#[wasm_bindgen]
impl Mounted {
    /// Opens another workbook of the workspace in this editor.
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

/// Starts GridCraft on `canvas`. `options` is the object [`Options`] describes.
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

    let host = Rc::new(Host {
        opts: opts.clone(),
        ctx: RefCell::new(None),
        inbox: Inbox::default(),
        picker,
        files: RefCell::new(HashMap::new()),
        last_dir: RefCell::new(None),
        subject: RefCell::new(Subject::default()),
        downloads: RefCell::new(Vec::new()),
        saved: RefCell::new(Vec::new()),
        messages: RefCell::new(Vec::new()),
        opens: RefCell::new(Vec::new()),
        dirty: Cell::new(false),
    });
    let first = match opts.path.clone() {
        Some(path) => {
            let bytes = craft_web_host::read_file(&opts, &path)
                .await
                .map_err(js_err)?;
            Some((path, bytes))
        }
        None => None,
    };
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

    // As GridCraft's web app: the device asks for what the adapter can give.
    let mut web_options = eframe::WebOptions::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut web_options.wgpu_options.wgpu_setup
    {
        let default_descriptor = Arc::clone(&setup.device_descriptor);
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = default_descriptor(adapter);
            descriptor.required_limits = descriptor
                .required_limits
                .or_worse_values_from(&adapter.limits());
            descriptor
        });
    }

    let runner = eframe::WebRunner::new();
    let (shell_host, shell_calls, shell_link) = (host.clone(), calls.clone(), link.clone());
    let started = runner
        .start(
            canvas,
            web_options,
            Box::new(move |cc| {
                *shell_host.ctx.borrow_mut() = Some(cc.egui_ctx.clone());
                // The UI runtime, as GridCraft's web app installs it on its canvas.
                gridcraft_ui_egui::framework::install_headless(&cc.egui_ctx);
                let mut app = SheetApp::new(Session::new(), services(&shell_host));
                let (control, requests) = std::sync::mpsc::channel();
                app.control_rx = Some(requests);
                app.ui.system_theme = true;
                // LoAgent's language rather than the browser's (GridCraft's web app keeps English
                // for a Chinese browser; with LoAgent's choice it follows that).
                if let Some(language) = &shell_host.opts.language
                    && let Err(e) = app.run("app.language.set", json!({ "language": language }))
                {
                    log::warn!("interface language {language}: {e}");
                }
                SheetApp::setup_context_for_language(&cc.egui_ctx, false, app.ui.language);
                if let Some((path, bytes)) = first
                    && let Err(e) = open_in(&mut app, &shell_host, &path, &bytes, &Value::Null)
                {
                    app.message = Some(("GridCraft".into(), format!("Could not open {path}: {e}")));
                }
                let app = Rc::new(RefCell::new(app));
                let live = Live {
                    app: app.clone(),
                    ctx: cc.egui_ctx.clone(),
                    host: shell_host.clone(),
                    calls: shell_calls.clone(),
                };
                Ok(Box::new(Shell {
                    app,
                    server: gridcraft_mcp::Server::new(Box::new(live)),
                    calls: shell_calls,
                    link: shell_link,
                    host: shell_host,
                    control,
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
