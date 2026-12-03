use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};

use craft::automation::control::{ControlChannel, ControlRequest, Reply};
use craft::host::target::ShellInfo;
use craft::host::{
    AppInfo, FileError, Files, PendingPick, PickId, PickKind, PickRequest, Picked, Wake,
    WriteIntent,
};
use craft::platform::open::{DroppedFile, FileIntake, IntakeSender};
use craft::settings::Location;
use craft::ui::runtime::InstallSpec;
use craft::ui::runtime::env::SystemReader;
use craft::window::policy::Frame;
use craft::window::system::NoWindows;
use craft_web_host::calls::{Calls, Write, write_files};
use craft_web_host::mcp;
use craft_web_host::saves::{self, Save};
use craft_web_host::{Link, Options, Picker, extension, file_name, parent, stem};
use deckcraft_engine::cmd::{base64_encode, file as dfile};
use deckcraft_engine::model::Presentation;
use deckcraft_engine::{gif_export, render};
use deckcraft_ui_egui::{Platform, SlideApp, control};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::plan;

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// The presentation on screen during the last UI pass: what the editor's saves came from.
#[derive(Clone, Default)]
struct Subject {
    uid: Option<u64>,
    title: String,
}

/// A presentation written: its uid, the version written, and the file (now its file).
type Saved = (u64, Arc<Presentation>, String);

/// What the editor's services, the agent's calls and the frame share.
struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    /// The window's file pickers (File › Open, Insert › Pictures, Audio, Video; Save As).
    picker: Picker,
    /// The workspace file of each open presentation (document uid → path); the engine keeps the
    /// same path as the presentation's own, so its Save hands over that file's name.
    files: RefCell<HashMap<u64, String>>,
    /// The folder of the last presentation opened or saved (new files go there).
    last_dir: RefCell<Option<String>>,
    subject: RefCell<Subject>,
    /// Files written through the file service's `write` (`ui.render` and screenshots with a path).
    writes: RefCell<Vec<Write>>,
    /// Presentations written by an agent's call, marked saved at the next frame.
    saved: RefCell<Vec<Saved>>,
    /// Status-bar messages from writes that finished between frames.
    messages: RefCell<Vec<String>>,
    /// Workspace presentations to open: (path, bytes).
    opens: RefCell<Vec<(String, Vec<u8>)>>,
    /// Whether an open presentation has unsaved changes (checked after each frame).
    dirty: Cell<bool>,
    /// An agent's request is running: its saves go where DeckCraft names them, without asking
    /// the user.
    in_call: Cell<bool>,
}

impl Host {
    fn repaint(&self) {
        if let Some(ctx) = self.ctx.borrow().as_ref() {
            ctx.request_repaint();
        }
    }

    fn status(&self, message: String) {
        self.messages.borrow_mut().push(message);
        self.repaint();
    }

    /// The workspace file of the presentation saved under `name`, if one is open from there.
    fn file_named(&self, name: &str) -> Option<String> {
        let name = file_name(name);
        self.files
            .borrow()
            .values()
            .find(|f| file_name(f) == name)
            .cloned()
    }

    /// A write that marks the presentation `uid` saved as `version` once it is done.
    fn saving(
        self: &Rc<Self>,
        path: String,
        bytes: Vec<u8>,
        uid: u64,
        version: Arc<Presentation>,
    ) -> Write {
        let (host, file) = (self.clone(), path.clone());
        Write::new(path, bytes).then(move || {
            host.saved.borrow_mut().push((uid, version, file));
            host.repaint();
        })
    }

    /// Writes files the editor produced; the outcome shows in the status bar.
    fn write_in_background(self: &Rc<Self>, writes: Vec<Write>) {
        if writes.is_empty() {
            return;
        }
        let host = self.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let message = match write_files(&host.opts, writes).await {
                Ok(done) => format!("Saved {}", done.join(", ")),
                Err(e) => {
                    log::error!("saving: {e}");
                    format!("Could not save {e}")
                }
            };
            host.status(message);
        });
    }

    /// The answer to a picker DeckCraft asked for. A presentation to open is read and opened with
    /// its workspace file (the pick answers nothing); anything else (an outline, a picture, a
    /// sound, a video) is the file's name and bytes, as the browser answers. A save asks where.
    async fn answer_pick(self: Rc<Self>, request: PickRequest) -> Picked {
        match request.kind {
            PickKind::Open | PickKind::OpenMany => {
                let purpose = request.purpose.as_str();
                let Some(path) = self
                    .picker
                    .pick(purpose, plan::picker_extensions(purpose))
                    .await
                else {
                    return Picked::Cancelled;
                };
                match craft_web_host::read_file(&self.opts, &path).await {
                    Ok(bytes)
                        if matches!(purpose, "document" | "open")
                            && plan::is_presentation(&path) =>
                    {
                        self.opens.borrow_mut().push((path, bytes));
                        self.repaint();
                        Picked::Cancelled
                    }
                    Ok(bytes) => Picked::Contents(vec![(file_name(&path).to_owned(), bytes)]),
                    Err(e) => Picked::Failed(format!("Could not open {path}: {e}")),
                }
            }
            PickKind::Save => {
                let name = request.file_name.as_deref().unwrap_or(DEFAULT_NAME);
                let exts = extensions(&request);
                let exts: Vec<&str> = exts.iter().map(String::as_str).collect();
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

    /// Writes a save to the workspace: to `path`, or where the user picks in the window's save
    /// picker (`ask`). A presentation that becomes the file is remembered with it.
    async fn answer_save(
        self: Rc<Self>,
        name: String,
        path: String,
        ask: bool,
        becomes: bool,
        bytes: Vec<u8>,
    ) -> Picked {
        let path = if ask {
            let ext = extension(&name);
            let exts: Vec<&str> = if ext.is_empty() {
                vec![]
            } else {
                vec![ext.as_str()]
            };
            match self.picker.pick_save("document", &name, &exts).await {
                Some(p) => p,
                None => return Picked::Cancelled,
            }
        } else {
            path
        };
        // In the file's own format (an .pptx stays a .pptx when DeckCraft names it .deckcraft).
        let bytes = match convert(&name, bytes, dfile::format_for_path(&path)) {
            Ok(b) => b,
            Err(e) => return Picked::Failed(e),
        };
        if let Err(e) = craft_web_host::write_file_making_dirs(&self.opts, &path, &bytes).await {
            log::error!("saving {path}: {e}");
            return Picked::Failed(e);
        }
        if becomes && plan::is_presentation(&path) {
            if let Some(uid) = self.subject.borrow().uid {
                self.files.borrow_mut().insert(uid, path.clone());
            }
            self.picker.opened(&path);
        }
        *self.last_dir.borrow_mut() = Some(parent(&path).to_owned());
        Picked::Saved {
            path: PathBuf::from(path),
            file_type: None,
        }
    }
}

/// The name a save without one gets.
const DEFAULT_NAME: &str = "Presentation.deckcraft";

/// The extensions a save picker offers: the request's filters.
fn extensions(request: &PickRequest) -> Vec<String> {
    request
        .filters
        .iter()
        .flat_map(|f| f.extensions.iter())
        .filter(|e| e.as_str() != "*")
        .cloned()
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
    /// Running tickets DeckCraft gave up; their answer is dropped when it comes.
    forgotten: Vec<PickId>,
    answered: Vec<(PickId, Picked)>,
}

type Answer = std::pin::Pin<Box<dyn Future<Output = Picked>>>;

/// LoAgent's window as DeckCraft's file service: pickers are the window's, files are read and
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
    fn spawn(&self, request: PickRequest, answer: impl FnOnce(Rc<Host>) -> Answer) -> PickId {
        let id = {
            let mut t = self.tickets();
            t.next += 1;
            let id = PickId(t.next);
            t.running.push((id, request));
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
        let task = answer(host);
        wasm_bindgen_futures::spawn_local(async move {
            let picked = task.await;
            Self::settle(&tickets, &wake, id, picked);
        });
        id
    }

    /// Files `picked` as ticket `id`'s answer, unless DeckCraft gave the ticket up.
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
        let asked = request.clone();
        self.spawn(request, move |host| Box::pin(host.answer_pick(asked)))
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

    /// `ui.render` and screenshots with a path: written by the host (part of an agent's call,
    /// whose answer waits for it), resolved in the workspace.
    fn write(&self, path: &Path, bytes: &[u8], _intent: WriteIntent) -> Result<bool, FileError> {
        let host = self.host().ok_or(FileError::Unsupported)?;
        let path = host.opts.resolve(&path.to_string_lossy());
        host.writes
            .borrow_mut()
            .push(Write::new(path, bytes.to_vec()));
        Ok(true)
    }

    fn last_folder(&self, _purpose: &str) -> Option<PathBuf> {
        self.host()
            .and_then(|h| h.last_dir.borrow().clone())
            .map(PathBuf::from)
    }

    /// A save goes to the presentation's own file (in that file's format), to a path DeckCraft
    /// named (an absolute one, from a save picker), or (`craft_web_host::saves::route`) next to
    /// the presentation; Save As of a presentation asks where in the window's save picker,
    /// unless an agent's request made it.
    fn save(&self, request: PickRequest, bytes: Vec<u8>) -> PickId {
        let Some(host) = self.host() else {
            return self.spawn(request, |_| {
                Box::pin(async { Picked::Unavailable("the editor is closed".into()) })
            });
        };
        let name = request
            .file_name
            .clone()
            .unwrap_or_else(|| DEFAULT_NAME.to_owned());
        let own = host.file_named(&name);
        let can_ask = host.picker.can_save() && !host.in_call.get();
        let (path, ask, becomes) = if craft_web_host::is_absolute(&name) {
            (name.clone(), false, request.save_as)
        } else if let Some(own) = own.filter(|_| !request.save_as) {
            (own, false, true)
        } else if request.save_as && can_ask {
            (String::new(), true, true)
        } else {
            let subject = host.subject.borrow().clone();
            let file = subject
                .uid
                .and_then(|u| host.files.borrow().get(&u).cloned());
            let last_dir = host.last_dir.borrow().clone();
            match saves::route(
                &host.opts,
                &plan::NAMING,
                &name,
                file.as_deref(),
                &subject.title,
                last_dir.as_deref(),
            ) {
                Save::InPlace(path) | Save::Becomes(path) => (path, false, true),
                Save::Copy(path) => (path, false, false),
            }
        };
        let name = file_name(&name).to_owned();
        self.spawn(request, move |host| {
            Box::pin(host.answer_save(name, path, ask, becomes, bytes))
        })
    }

    /// The window's picker answers with the file's bytes, not a path DeckCraft could read again.
    fn can_pick(&self) -> bool {
        false
    }

    fn browser_saves(&self) -> bool {
        true
    }
}

/// Opens presentation bytes read from the workspace file `path` in the editor; a presentation
/// DeckCraft can save back to (not an outline, not a damaged file opened as a repaired copy)
/// keeps `path` as its file. The answer is `file.open`'s.
fn open_in(app: &mut SlideApp, host: &Host, path: &str, bytes: &[u8]) -> Result<Value, String> {
    let mut r = app.run(
        "file.openBytes",
        json!({"name": path, "data": base64_encode(bytes)}),
    )?;
    let empty = |k: &str| r.get(k).and_then(Value::as_array).is_none_or(Vec::is_empty);
    let clean = empty("damagedMedia") && empty("lostSlides");
    if let Some(uid) = app.session.active().map(|d| d.uid) {
        if clean && plan::is_presentation(path) {
            host.files.borrow_mut().insert(uid, path.to_owned());
            host.picker.opened(path);
            // Its Save names this file, which the file service writes back to.
            if let Ok(st) = app.session.doc_mut() {
                st.path = Some(path.to_owned());
            }
        }
        if let Some(d) = app.session.active() {
            r["slides"] = json!(d.doc.slides.len());
        }
    }
    *host.last_dir.borrow_mut() = Some(parent(path).to_owned());
    Ok(r)
}

/// Marks the presentation `uid` saved as `version`, under `file`.
fn mark_saved(app: &mut SlideApp, uid: u64, version: &Arc<Presentation>, file: &str) {
    let Some(i) = app.session.documents().iter().position(|d| d.uid == uid) else {
        return;
    };
    let active = app.session.active_index();
    app.session.set_active(i);
    if let Ok(st) = app.session.doc_mut() {
        st.saved_doc = version.clone();
        st.title = stem(file).to_owned();
        st.revision += 1;
        if plan::is_presentation(file) {
            st.path = Some(file.to_owned());
        }
    }
    if let Some(a) = active {
        app.session.set_active(a);
    }
}

/// Presentation bytes in `format`, from bytes the editor saved as `name`.
fn convert(name: &str, bytes: Vec<u8>, format: &str) -> Result<Vec<u8>, String> {
    if dfile::format_for_path(name) == format || !plan::is_presentation(&format!("x.{format}")) {
        return Ok(bytes);
    }
    let doc = dfile::open_presentation(name, &bytes).map_err(|e| e.to_string())?;
    dfile::save_bytes(&doc, format).map_err(|e| e.to_string())
}

/// The open editor as an MCP backend: each call runs through DeckCraft's control handler; the
/// commands that read or write files are done by the host ([`Calls`]).
struct Live {
    app: Rc<RefCell<SlideApp>>,
    ctx: egui::Context,
    host: Rc<Host>,
    calls: Calls,
}

impl Live {
    fn control(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let (request, _reply) = ControlRequest::new(method, params);
        let outcome = {
            let mut app = self.app.borrow_mut();
            control::handle(&mut app, &self.ctx, &request)
        };
        // `ui.render` with a path wrote through the file service: part of this call.
        for w in std::mem::take(&mut *self.host.writes.borrow_mut()) {
            self.calls.write(w);
        }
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

    fn execute(&mut self, command: &str, mut p: Value) -> Result<Value, String> {
        match command {
            "file.open" => {
                let path = p
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or("file.open: missing `path`")?;
                let path = self.host.opts.resolve(path);
                let bytes = self.calls.file(&path)?;
                let mut app = self.app.borrow_mut();
                return open_in(&mut app, &self.host, &path, &bytes);
            }
            "file.save" | "file.saveAs" | "file.saveTemplate" => return self.save(command, &p),
            "file.export" => return self.export(&p),
            c if plan::READS_DATA.contains(&c) && p.get("data").is_none() => {
                if let Some(path) = p.get("path").and_then(Value::as_str) {
                    let path = self.host.opts.resolve(path);
                    let bytes = self.calls.file(&path)?;
                    if let Some(o) = p.as_object_mut() {
                        o.remove("path");
                        o.insert("data".into(), json!(base64_encode(&bytes)));
                        o.insert("name".into(), json!(file_name(&path)));
                    }
                }
            }
            _ => {}
        }
        self.control("engine.execute", json!({"command": command, "params": p}))
    }

    /// `file.save` / `file.saveAs`: the presentation's bytes, written by the host (the answer
    /// waits for it); then that version is saved and the file is its file, as in the engine.
    fn save(&mut self, command: &str, p: &Value) -> Result<Value, String> {
        let app = self.app.borrow();
        let st = app.session.active().ok_or("no presentation is open")?;
        let path = match p.get("path").and_then(Value::as_str) {
            Some(path) => self.host.opts.resolve(path),
            None if command == "file.save" => {
                self.host.files.borrow().get(&st.uid).cloned().ok_or(
                    "the presentation has no file in the workspace yet: save it with a `path`",
                )?
            }
            None => return Err(format!("{command}: missing `path`")),
        };
        let format = p
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or(dfile::format_for_path(&path));
        let bytes = dfile::save_bytes(&st.doc, format).map_err(|e| e.to_string())?;
        let n = bytes.len();
        self.calls.write(
            self.host
                .saving(path.clone(), bytes, st.uid, st.doc.clone()),
        );
        Ok(json!({"path": path, "bytes": n}))
    }

    /// `file.export`, as the engine does it, with the files written by the host.
    fn export(&mut self, p: &Value) -> Result<Value, String> {
        let app = self.app.borrow();
        let st = app.session.active().ok_or("no presentation is open")?;
        let doc = &st.doc;
        let count = doc.slides.len();
        let path = p
            .get("path")
            .and_then(Value::as_str)
            .ok_or("file.export: missing `path`")?;
        let path = self.host.opts.resolve(path);
        let format = p
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or(dfile::format_for_path(&path))
            .to_owned();
        let transparent = p
            .get("transparentBackground")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if transparent && format != "png" {
            return Err(format!(
                "file.export: a transparent background is for PNG export, not {format}"
            ));
        }
        let mut writes = Vec::new();
        let answer = match format.as_str() {
            "png" | "jpeg" | "jpg" => {
                let slides: Vec<usize> = match p.get("slide").and_then(Value::as_u64) {
                    Some(i) => vec![i as usize],
                    None if p.get("all").and_then(Value::as_bool) == Some(true) => {
                        (0..count).collect()
                    }
                    None => vec![st.selection.slide],
                };
                if let Some(i) = slides.iter().find(|i| **i >= count) {
                    return Err(format!("file.export: no slide {i}"));
                }
                let scale = p.get("scale").and_then(Value::as_f64).unwrap_or(2.0);
                let scale = dfile::image_scale(doc, scale);
                let dpi = render::dpi_for_scale(scale);
                let mut files = Vec::new();
                for (k, i) in slides.iter().enumerate() {
                    let opts = render::RenderOpts {
                        scale,
                        transparent_background: transparent,
                        ..Default::default()
                    };
                    let img = render::render_slide(doc, *i, &opts);
                    let bytes = if format == "png" {
                        img.to_png_at(dpi)
                    } else {
                        img.to_jpeg_at(92, Some(dpi))
                    };
                    let out = if slides.len() == 1 {
                        path.clone()
                    } else {
                        plan::numbered(&path, k + 1, &format)
                    };
                    files.push(out.clone());
                    writes.push(Write::new(out, bytes));
                }
                json!({"files": files})
            }
            "pdf" => {
                let bytes = dfile::pdf_bytes(doc, p).map_err(|e| e.to_string())?;
                let answer = json!({"path": path, "bytes": bytes.len()});
                writes.push(Write::new(path.clone(), bytes));
                answer
            }
            "gif" => {
                let mut gp = p.clone();
                if let Some(text) = p.get("slides").and_then(Value::as_str) {
                    gp["slides"] =
                        json!(dfile::parse_slide_range(text, count).map_err(|e| e.to_string())?);
                }
                let options =
                    gif_export::GifOptions::from_params(&gp).map_err(|e| e.to_string())?;
                let out = gif_export::encode(doc, &options).map_err(|e| e.to_string())?;
                let answer = json!({
                    "path": path,
                    "bytes": out.bytes.len(),
                    "frames": out.frames,
                    "width": out.width,
                    "height": out.height,
                    "secondsPerSlide": f64::from(out.delay_cs) / 100.0,
                });
                writes.push(Write::new(path.clone(), out.bytes));
                answer
            }
            "pptx" | "potx" | "ppsx" | "deckcraft" | "outline" | "txt" | "rtf" => {
                let bytes = dfile::save_bytes(doc, &format).map_err(|e| e.to_string())?;
                let answer = json!({"path": path, "bytes": bytes.len()});
                writes.push(Write::new(path.clone(), bytes));
                answer
            }
            other => return Err(format!("file.export: unknown format `{other}`")),
        };
        for w in writes {
            self.calls.write(w);
        }
        Ok(answer)
    }
}

impl deckcraft_mcp::Backend for Live {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let outcome = match method {
            "engine.execute" | "ui.menu.invoke" | "command" => {
                let command = params
                    .get("command")
                    .or(params.get("id"))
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
            "app.open" => self.execute("file.open", params),
            "app.save" => self.execute("file.save", params),
            "app.export" => self.execute("file.export", params),
            _ => self.control(method, params),
        };
        self.ctx.request_repaint();
        outcome
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "the DeckCraft editor open in LoAgent".into()
    }
}

struct Shell {
    app: Rc<RefCell<SlideApp>>,
    server: deckcraft_mcp::Server,
    calls: Calls,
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
            let reply = match answer.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(v) => plan::screenshot_reply(id, &v),
                Err(TryRecvError::Disconnected) => {
                    mcp::tool_reply(id, "the editor dropped the screenshot", true)
                }
            };
            link.send(&reply);
            false
        });
    }

    /// Presentations an agent's call wrote since the last frame: saved as the version written.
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

    /// Presentations LoAgent or the picker asked to open.
    fn open_requested(&mut self) {
        let opens = std::mem::take(&mut *self.host.opens.borrow_mut());
        let mut app = self.app.borrow_mut();
        for (path, bytes) in opens {
            if let Err(e) = open_in(&mut app, &self.host, &path, &bytes) {
                app.set_status(format!("Could not open {path}: {e}"));
            }
        }
    }
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_saved();
        self.open_requested();
        {
            let messages = std::mem::take(&mut *self.host.messages.borrow_mut());
            let mut app = self.app.borrow_mut();
            for m in messages {
                app.set_status(m);
            }
            app.logic(ctx);
        }
        // Written through the file service outside an agent's call (screenshots).
        let writes = std::mem::take(&mut *self.host.writes.borrow_mut());
        self.host.write_in_background(writes);
        // The agent's requests, between frames, on the editor the user sees. A screenshot needs a
        // drawn frame, so it goes through the app's own control channel, which captures the next
        // one, instead of the synchronous handler; `answer_shots` replies once it is there.
        let opts = self.host.opts.clone();
        let host = self.host.clone();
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
                    shots.push((call.id, answer));
                    return None;
                }
                host.in_call.set(true);
                let reply = server.handle_line(line);
                host.in_call.set(false);
                reply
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

    /// Dropped files, read asynchronously (browsers can't read them synchronously) and fed
    /// through the app's intake, as DeckCraft's web app does.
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
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let bytes = match f.bytes_async().await {
                        Ok(bytes) => Some(bytes.into()),
                        Err(e) => {
                            log::error!("couldn't read dropped file {name}: {e}");
                            None
                        }
                    };
                    files.push(DroppedFile {
                        path: None,
                        name,
                        bytes,
                    });
                }
                drops.dropped(files);
            });
        }
        self.app.borrow_mut().raw_input_hook(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut app = self.app.borrow_mut();
        *self.host.subject.borrow_mut() = Subject {
            uid: app.session.active().map(|d| d.uid),
            title: app.session.active().map(|d| d.title()).unwrap_or_default(),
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

/// DeckCraft mounted on a canvas; `index.js` wraps it for the window.
#[wasm_bindgen]
pub struct Mounted {
    runner: eframe::WebRunner,
    link: Link,
    host: Rc<Host>,
}

#[wasm_bindgen]
impl Mounted {
    /// Opens another presentation of the workspace in this editor.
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

thread_local! {
    /// Whether the font catalog was started: once per page, before the first editor.
    static CATALOG: Cell<bool> = const { Cell::new(false) };
}

/// Starts DeckCraft on `canvas`. `options` is the object [`Options`] describes.
#[wasm_bindgen]
pub async fn mount(
    canvas: web_sys::HtmlCanvasElement,
    options: JsValue,
) -> Result<Mounted, JsValue> {
    let _ = eframe::WebLogger::init(log::LevelFilter::Info);
    // As DeckCraft's web app, before anything uses the font catalog.
    if !CATALOG.replace(true) {
        craft::font_catalog::app::start(craft::font_catalog::app::AppFonts {
            store_poll: None,
            ..Default::default()
        });
    }
    let json = js_sys::JSON::stringify(&options)
        .map_err(|_| js_err("mount: options must be an object"))?;
    let value: Value = serde_json::from_str(&String::from(json)).map_err(js_err)?;
    let opts = Options::parse(&value).map_err(js_err)?;
    let picker = Picker::from_options(&options);

    // The host's fonts (the Simplified Chinese face DeckCraft's web build leaves out) before
    // anything is laid out; the font database falls back to them for missing glyphs.
    for url in &opts.fonts {
        match craft_web_host::fetch_bytes(url, None).await {
            Ok(bytes) => {
                if deckcraft_fonts::FontDb::global().add_font(bytes) == 0 {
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
        last_dir: RefCell::new(None),
        subject: RefCell::new(Subject::default()),
        writes: RefCell::new(Vec::new()),
        saved: RefCell::new(Vec::new()),
        messages: RefCell::new(Vec::new()),
        opens: RefCell::new(Vec::new()),
        dirty: Cell::new(false),
        in_call: Cell::new(false),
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

    let runner = eframe::WebRunner::new();
    let (shell_host, shell_calls, shell_link) = (host.clone(), calls.clone(), link.clone());
    let started = runner
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(move |cc| {
                let ctx = cc.egui_ctx.clone();
                *shell_host.ctx.borrow_mut() = Some(ctx.clone());
                // As DeckCraft's web app: the UI runtime on the canvas, the files through the
                // host (here LoAgent's window and loagentd), the control channel.
                let repaint = ctx.clone();
                let install = InstallSpec::new(ShellInfo::default(), Arc::new(NoWindows))
                    .system(SystemReader::start(move || repaint.request_repaint()))
                    .app_id(deckcraft_ui_egui::os_window::app_id());
                let wake = ctx.clone();
                let files =
                    WindowFiles::new(&shell_host, Wake::new(move || wake.request_repaint()));
                let app_host = craft::host::Host::builder(AppInfo {
                    id: "deckcraft",
                    name: "DeckCraft",
                    version: deckcraft_ui_egui::flavor::version(),
                })
                .files(Arc::new(files))
                .build();
                let wake = ctx.clone();
                let (intake, drops) = FileIntake::new(Wake::new(move || wake.request_repaint()));
                let (control, requests) = std::sync::mpsc::channel();
                let platform = Platform {
                    install,
                    host: app_host,
                    settings: Location::Memory,
                    intake: Some(intake),
                    audio_out: None,
                    control: Some(ControlChannel::new(requests)),
                    frame: Frame::Native,
                    at_exit: None,
                };
                let mut app = SlideApp::new(&ctx, platform)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                // No sample deck: the file LoAgent opened, else the start screen.
                if let Some((path, bytes)) = first
                    && let Err(e) = open_in(&mut app, &shell_host, &path, &bytes)
                {
                    app.set_status(format!("Could not open {path}: {e}"));
                }
                let app = Rc::new(RefCell::new(app));
                let live = Live {
                    app: app.clone(),
                    ctx: ctx.clone(),
                    host: shell_host.clone(),
                    calls: shell_calls.clone(),
                };
                Ok(Box::new(Shell {
                    app,
                    server: deckcraft_mcp::Server::new(Box::new(live)),
                    calls: shell_calls,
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
