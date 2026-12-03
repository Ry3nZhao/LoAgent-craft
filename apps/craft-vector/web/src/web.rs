use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};

use craft::host::target::ShellInfo;
use craft::host::{
    AppInfo, FileError, Files, InlineJobs, PendingPick, PickId, PickKind, PickRequest, Picked,
    WriteIntent,
};
use craft::ui::InstallSpec;
use craft::ui::shell::embed;
use craft::window::system::SystemWindows;
use craft_web_host::calls::{Write, write_files};
use craft_web_host::mcp::{self, editor};
use craft_web_host::{Link, Options, Picker, file_name, is_absolute, parent};
use serde_json::Value;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::{Inbox, Services, VectorcraftApp, i18n};
use wasm_bindgen::prelude::*;

use crate::plan;

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// The files VectorCraft's File › Open asks the window's picker for.
const OPENS: &[&str] = &[
    "svg",
    "svgz",
    "vectorcraft",
    "pdf",
    "eps",
    "ai",
    "png",
    "jpg",
    "jpeg",
];

/// VectorCraft's file service in LoAgent's window (`craft::host::Files`, which its pickers go
/// through): the window's pickers, in the workspace. A file picked to open is read through
/// loagentd before the answer (its path) comes, so the app's read of that path
/// (`Services::read`, [`Files::read`]) has it; files written go to the workspace through loagentd
/// in the background ([`Shell::write_queued`]). The window's pickers are the frame's
/// ([`Shell::show_picks`]): this keeps only what the app and the frame share.
struct WorkspaceFiles {
    opts: Options,
    state: Mutex<FilesState>,
}

#[derive(Default)]
struct FilesState {
    next: u64,
    /// Picks not yet shown, oldest first; one shows at a time.
    waiting: VecDeque<(PickId, PickRequest)>,
    /// The pick the window shows.
    showing: Option<(PickId, PickRequest)>,
    answered: Vec<(PickId, Picked)>,
    /// What [`Files::save`] writes once its pick is answered.
    saves: HashMap<PickId, Vec<u8>>,
    /// The files picked to open, read: what the app reads next.
    picked: HashMap<String, Vec<u8>>,
    /// Files to write, for the frame: (path, bytes).
    writes: Vec<(String, Vec<u8>)>,
    /// The folder each purpose's last pick chose.
    folders: HashMap<String, PathBuf>,
    /// The folder of the last document opened or saved (save dialogs start there).
    last_dir: Option<String>,
}

impl WorkspaceFiles {
    fn state(&self) -> MutexGuard<'_, FilesState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn last_dir(&self) -> Option<String> {
        self.state().last_dir.clone()
    }

    fn set_last_dir(&self, dir: &str) {
        self.state().last_dir = Some(dir.to_owned());
    }

    /// Queues `path` (in the workspace) to be written.
    fn queue_write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        if !plan::inside(&self.opts.root, path) {
            return Err(format!(
                "{path}: outside the workspace ({})",
                self.opts.root
            ));
        }
        let mut state = self.state();
        state.last_dir = Some(parent(path).to_owned());
        state.writes.push((path.to_owned(), bytes.to_vec()));
        Ok(())
    }

    /// Ticket `id`'s answer: a save's bytes go to the path it chose.
    fn answer(&self, id: PickId, request: &PickRequest, picked: Picked) {
        let mut state = self.state();
        state.showing = None;
        if let Some(dir) = picked
            .first_path()
            .and_then(|p| p.parent().map(Path::to_path_buf))
        {
            state.folders.insert(request.purpose.clone(), dir);
        }
        if let Some(bytes) = state.saves.remove(&id)
            && let Picked::Saved { path, .. } = &picked
        {
            let path = path.to_string_lossy().into_owned();
            state.last_dir = Some(parent(&path).to_owned());
            state.writes.push((path, bytes));
        }
        state.answered.push((id, picked));
    }
}

impl Files for WorkspaceFiles {
    fn pick(&self, request: PickRequest) -> PickId {
        let mut state = self.state();
        state.next += 1;
        let id = PickId(state.next);
        state.waiting.push_back((id, request));
        id
    }

    fn take_answer(&self, id: PickId) -> Option<Picked> {
        let mut state = self.state();
        let at = state.answered.iter().position(|(a, _)| *a == id)?;
        Some(state.answered.remove(at).1)
    }

    fn forget(&self, id: PickId) {
        let mut state = self.state();
        state.answered.retain(|(a, _)| *a != id);
        state.waiting.retain(|(w, _)| *w != id);
        state.saves.remove(&id);
    }

    fn pending_pick(&self) -> Option<PendingPick> {
        let state = self.state();
        let (_, request) = state.showing.as_ref().or(state.waiting.front())?;
        Some(PendingPick {
            request: request.clone(),
            sheet: false,
        })
    }

    fn read_metadata(&self, path: &Path) -> Result<(bool, u64), FileError> {
        let state = self.state();
        let bytes = state
            .picked
            .get(path.to_string_lossy().as_ref())
            .ok_or_else(|| FileError::NotFound(path.to_owned()))?;
        Ok((true, bytes.len() as u64))
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        self.state()
            .picked
            .get(path.to_string_lossy().as_ref())
            .cloned()
            .ok_or_else(|| FileError::NotFound(path.to_owned()))
    }

    fn write(&self, path: &Path, bytes: &[u8], _intent: WriteIntent) -> Result<bool, FileError> {
        self.queue_write(&path.to_string_lossy(), bytes)
            .map_err(|_| FileError::PermissionDenied(path.to_owned()))?;
        Ok(false)
    }

    fn last_folder(&self, purpose: &str) -> Option<PathBuf> {
        self.state().folders.get(purpose).cloned()
    }

    fn save(&self, request: PickRequest, bytes: Vec<u8>) -> PickId {
        let id = self.pick(request);
        self.state().saves.insert(id, bytes);
        id
    }

    fn can_pick(&self) -> bool {
        true
    }

    fn browser_saves(&self) -> bool {
        false
    }
}

/// What the editor's services, the agent's calls and the frame share.
struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    picker: Picker,
    files: Arc<WorkspaceFiles>,
    /// Bare names VectorCraft saved a document under (its web Save names no folder), and the
    /// workspace files they went to.
    named: RefCell<HashMap<String, String>>,
    /// Workspace documents to open: (path, bytes).
    opens: RefCell<Vec<(String, Vec<u8>)>>,
    /// Status-bar messages from writes that finished between frames.
    messages: RefCell<Vec<String>>,
    dirty: Cell<bool>,
    /// The connection back to loagentd: the backend keeps this editor in step with its tools.
    link: RefCell<Option<Link>>,
    /// The backend's `editor.flush` requests waiting for their file's write: path → ids.
    flushing: RefCell<HashMap<String, Vec<Value>>>,
    /// Files written since the last frame: one that is the shown document's file (Save, Save As)
    /// is told to the window ([`Shell::note_written`]).
    written: RefCell<Vec<String>>,
    /// Files changed on disk elsewhere (the window's `changed`), handled on the next frame.
    changed: RefCell<Vec<String>>,
    /// When each file was last opened again (ms), so one change is not followed twice.
    reopened: RefCell<HashMap<String, f64>>,
}

impl Host {
    fn repaint(&self) {
        if let Some(ctx) = self.ctx.borrow().as_ref() {
            ctx.request_repaint();
        }
    }

    /// Answers VectorCraft's pick `request`: files to open from the window's picker, read through
    /// loagentd; where to save, the suggested name next to the last document (LoAgent's window
    /// asks nothing).
    async fn pick(&self, request: &PickRequest) -> Picked {
        match request.kind {
            PickKind::Open | PickKind::OpenMany => {
                let mut exts: Vec<&str> = request
                    .filters
                    .iter()
                    .flat_map(|f| f.extensions.iter().map(String::as_str))
                    .collect();
                if exts.is_empty() {
                    exts = OPENS.to_vec();
                }
                if !self.picker.available() {
                    return Picked::Unavailable("the window has no file picker".into());
                }
                let Some(path) = self.picker.pick(&request.purpose, &exts).await else {
                    return Picked::Cancelled;
                };
                match craft_web_host::read_file(&self.opts, &path).await {
                    Ok(bytes) => {
                        let mut state = self.files.state();
                        state.picked.clear();
                        state.picked.insert(path.clone(), bytes);
                        state.last_dir = Some(parent(&path).to_owned());
                        Picked::Paths(vec![PathBuf::from(path)])
                    }
                    Err(e) => Picked::Failed(format!("Could not open {path}: {e}")),
                }
            }
            PickKind::Save => {
                let name = request.file_name.clone().unwrap_or_default();
                let folder = request
                    .directory
                    .as_ref()
                    .or(request.default_directory.as_ref())
                    .map(|d| d.to_string_lossy().into_owned());
                let last_dir = self.files.last_dir();
                let path =
                    plan::save_target(&self.opts, &name, folder.as_deref(), last_dir.as_deref());
                Picked::Saved {
                    path: PathBuf::from(path),
                    file_type: None,
                }
            }
            PickKind::Folder => {
                Picked::Unavailable("LoAgent's window picks files, not folders".into())
            }
        }
    }

    fn write_in_background(self: &Rc<Self>, write: Write) {
        let host = self.clone();
        let path = write.path.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let written = write_files(&host.opts, vec![write]).await;
            // The backend waited for this file to be on disk before its tool reads it.
            let waiting = host.flushing.borrow_mut().remove(&path).unwrap_or_default();
            if let Some(link) = host.link.borrow().as_ref() {
                for id in waiting {
                    link.send(&match &written {
                        Ok(_) => mcp::result_reply(&id, &serde_json::json!({"saved": true})),
                        Err(e) => mcp::error_reply(&id, -32000, e),
                    });
                }
            }
            let message = match written {
                Ok(done) => {
                    host.written.borrow_mut().push(path);
                    format!("Saved {}", done.join(", "))
                }
                Err(e) => {
                    log::error!("saving: {e}");
                    format!("Could not save {e}")
                }
            };
            host.messages.borrow_mut().push(message);
            host.repaint();
        });
    }
}

/// VectorCraft's file services in LoAgent's window: paths are the workspace's, written through
/// loagentd in the background. A file reads only once picked ([`WorkspaceFiles`]): the browser
/// cannot read synchronously.
fn services(host: &Rc<Host>, inbox: &Inbox) -> Services {
    let (reader, writer) = (host.files.clone(), host.clone());
    Services {
        read: Some(Box::new(move |path: &str| {
            reader
                .read(Path::new(path))
                .map_err(|_| format!("{path}: open it through File › Open"))
        })),
        write: Some(Box::new(move |path: &str, bytes: &[u8]| {
            // A Save that names no folder (VectorCraft's web Save of a new document) goes next to
            // the last document; the document's file is set to it on the next frame.
            let target = if is_absolute(path) {
                path.to_owned()
            } else {
                let last_dir = writer.files.last_dir();
                plan::save_target(&writer.opts, path, None, last_dir.as_deref())
            };
            writer.files.queue_write(&target, bytes)?;
            if target != path {
                writer.named.borrow_mut().insert(path.to_owned(), target);
            }
            writer.repaint();
            Ok(())
        })),
        inbox: Some(inbox.clone()),
        ..Default::default()
    }
}

struct Shell {
    app: VectorcraftApp,
    host: Rc<Host>,
    inbox: Inbox,
}

impl Shell {
    /// Shows the next pick VectorCraft asked for in the window's picker (one at a time); a file
    /// picked to open is read before the answer.
    fn show_picks(&mut self) {
        let next = {
            let mut state = self.host.files.state();
            if state.showing.is_some() {
                return;
            }
            let Some(next) = state.waiting.pop_front() else {
                return;
            };
            state.showing = Some(next.clone());
            next
        };
        let host = self.host.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let (id, request) = next;
            let picked = host.pick(&request).await;
            host.files.answer(id, &request, picked);
            host.repaint();
        });
    }

    /// What VectorCraft wrote since the last frame, written to the workspace through loagentd.
    fn write_queued(&mut self) {
        let writes = std::mem::take(&mut self.host.files.state().writes);
        for (path, bytes) in writes {
            self.host.write_in_background(Write::new(path, bytes));
        }
    }

    /// A document saved under a bare name has the workspace file it went to as its file.
    fn place_named(&mut self) {
        let named = std::mem::take(&mut *self.host.named.borrow_mut());
        if named.is_empty() {
            return;
        }
        let saved: Vec<(u64, String)> = self
            .app
            .session
            .documents()
            .iter()
            .filter_map(|d| Some((d.uid, named.get(d.path.as_ref()?)?.clone())))
            .collect();
        for (uid, path) in saved {
            if let Some(d) = self.app.session.document_mut(uid) {
                d.path = Some(path.clone());
            }
        }
        if let Some(path) = shown_file(&self.app).filter(|p| named.values().any(|n| n == p)) {
            self.host.picker.opened(path);
        }
    }

    fn open_requested(&mut self) {
        let opens = std::mem::take(&mut *self.host.opens.borrow_mut());
        let app = &mut self.app;
        for (path, bytes) in opens {
            self.host.files.set_last_dir(parent(&path));
            match vectorcraft_ui_egui::io::open_bytes(
                app,
                file_name(&path),
                &bytes,
                Some(path.clone()),
            ) {
                // Not every file opens as a document (a plug-in, a script …).
                Ok(_) if shown_file(app) == Some(path.as_str()) => self.host.picker.opened(&path),
                Ok(_) => {}
                Err(e) => app.status(format!("Could not open {path}: {e}")),
            }
        }
    }

    /// A file written that is the shown document's own tells the window it is its file.
    fn note_written(&mut self) {
        let written = std::mem::take(&mut *self.host.written.borrow_mut());
        if let Some(path) = shown_file(&self.app)
            && written.iter().any(|w| w == path)
        {
            self.host.picker.opened(path);
        }
    }
}

/// The shown document's file.
fn shown_file(app: &VectorcraftApp) -> Option<&str> {
    app.session.active().and_then(|d| d.path.as_deref())
}

impl Shell {
    /// The workspace files open as documents: (index, path, unsaved changes).
    fn open_files(&self) -> Vec<(usize, String, bool)> {
        self.app
            .session
            .documents()
            .iter()
            .enumerate()
            .filter_map(|(i, d)| Some((i, d.path.clone()?, d.is_dirty())))
            .filter(|(_, p, _)| plan::inside(&self.host.opts.root, p))
            .collect()
    }

    /// Closes document `i` (no unsaved changes) and opens `path` again from disk.
    fn reopen(&mut self, i: usize, path: &str) -> Result<(), String> {
        vectorcraft_ui_egui::unsaved::close(&mut self.app, i)?;
        self.host
            .reopened
            .borrow_mut()
            .insert(path.to_owned(), js_sys::Date::now());
        let (host, path) = (self.host.clone(), path.to_owned());
        wasm_bindgen_futures::spawn_local(async move {
            match craft_web_host::read_file(&host.opts, &path).await {
                Ok(bytes) => host.opens.borrow_mut().push((path, bytes)),
                Err(e) => host
                    .messages
                    .borrow_mut()
                    .push(format!("Could not open {path} again: {e}")),
            }
            host.repaint();
        });
        Ok(())
    }

    /// Files changed elsewhere: documents without unsaved changes open them again (not a change
    /// the backend had this editor reopen a moment ago).
    fn follow_changes(&mut self) {
        let changed = std::mem::take(&mut *self.host.changed.borrow_mut());
        if changed.is_empty() {
            return;
        }
        let now = js_sys::Date::now();
        for (i, path, dirty) in self.open_files().into_iter().rev() {
            let recent = self
                .host
                .reopened
                .borrow()
                .get(&path)
                .is_some_and(|t| now - t < 3000.0);
            if changed.contains(&path)
                && !dirty
                && !recent
                && let Err(e) = self.reopen(i, &path)
            {
                self.app.status(format!("Could not open {path} again: {e}"));
            }
        }
    }

    /// The backend's requests (`loagent/ui.request`): keeping this editor in step with the
    /// tools it runs on the files (`loagent_app_sdk::bridge`).
    fn answer(&mut self, link: &Link, line: &str) {
        if let Some(reply) = mcp::interface_only_reply(line, "craft-vector-ui") {
            link.send(&reply);
            return;
        }
        let Some(call) = mcp::ui_request(line) else {
            return;
        };
        let path = call
            .params
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let doc = self.open_files().into_iter().find(|(_, p, _)| *p == path);
        let ok = |v: Value| mcp::result_reply(&call.id, &v);
        match call.method.as_str() {
            editor::FILES => {
                let files: Vec<Value> = self
                    .open_files()
                    .into_iter()
                    .map(|(_, path, dirty)| serde_json::json!({"path": path, "dirty": dirty}))
                    .collect();
                link.send(&ok(serde_json::json!({"files": files})));
            }
            editor::FLUSH => match doc {
                Some((i, path, true)) => {
                    // VectorCraft's own Save of that document; answered once it is written.
                    self.host
                        .flushing
                        .borrow_mut()
                        .entry(path.clone())
                        .or_default()
                        .push(call.id.clone());
                    let _ = self.app.session.set_active(i);
                    let saved = vectorcraft_ui_egui::io::save(
                        &mut self.app,
                        vectorcraft_engine::cmd::fileio::SaveMode::Save,
                        &serde_json::json!({}),
                        false,
                    );
                    let refused = match saved {
                        Err(e) => Some(e),
                        Ok(v) if v.get("pending").is_some() => {
                            Some(format!("saving {path} needs the user ({v})"))
                        }
                        Ok(_) => None,
                    };
                    if let Some(e) = refused {
                        self.host.flushing.borrow_mut().remove(&path);
                        link.send(&mcp::error_reply(&call.id, -32000, &e));
                    }
                }
                _ => link.send(&ok(serde_json::json!({"saved": false}))),
            },
            editor::RELOAD => match doc {
                Some((i, path, false)) => link.send(&match self.reopen(i, &path) {
                    Ok(()) => ok(serde_json::json!({"reloaded": true})),
                    Err(e) => mcp::error_reply(&call.id, -32000, &e),
                }),
                // Changed by the user meanwhile: theirs stays.
                _ => link.send(&ok(serde_json::json!({"reloaded": false}))),
            },
            other => link.send(&mcp::error_reply(
                &call.id,
                -32601,
                &format!("no method {other}"),
            )),
        }
    }
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.show_picks();
        self.open_requested();
        self.write_queued();
        self.place_named();
        self.note_written();
        for m in std::mem::take(&mut *self.host.messages.borrow_mut()) {
            self.app.status(m);
        }
        self.follow_changes();
        let link = self.host.link.borrow().clone();
        if let Some(link) = link {
            for line in link.take() {
                self.answer(&link, &line);
            }
        }
        self.app.tick(ctx);
        let app = &mut self.app;
        embed::logic(ctx, || app.close_decision());
        self.host
            .dirty
            .set(vectorcraft_ui_egui::unsaved::any_dirty(&self.app));
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Dropped files open as VectorCraft's web build opens them (through its inbox).
        for f in std::mem::take(&mut raw.dropped_files) {
            let (inbox, ctx) = (self.inbox.clone(), ctx.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let name = f
                    .path()
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "dropped".into());
                match f.bytes_async().await {
                    Ok(bytes) => inbox
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((name, bytes)),
                    Err(e) => log::error!("couldn't read dropped file {name}: {e}"),
                }
                ctx.request_repaint();
            });
        }
        let app = &mut self.app;
        app.raw_input(ctx, raw);
        embed::before_input(ctx, |out| app.frame_input(out));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.ui(ui);
        // What VectorCraft wrote or asked to pick in this pass goes on in the next frame.
        let state = self.host.files.state();
        if !state.writes.is_empty() || !state.waiting.is_empty() {
            ui.ctx().request_repaint();
        }
    }
}

/// VectorCraft mounted on a canvas; `index.js` wraps it for the window.
#[wasm_bindgen]
pub struct Mounted {
    runner: eframe::WebRunner,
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

    /// The window brought this editor to the front. VectorCraft's interface takes no agent calls
    /// (they go to the backend, which keeps this editor in step through loagentd).
    pub fn focus(&self) {}

    /// Workspace files changed on disk elsewhere (the window's notice).
    pub fn changed(&self, paths: Vec<String>) {
        self.host.changed.borrow_mut().extend(paths);
        self.host.repaint();
    }

    /// Whether there are unsaved changes (the window asks before closing the editor).
    pub fn dirty(&self) -> bool {
        self.host.dirty.get()
    }

    /// Stops the editor.
    pub fn destroy(&self) {
        if let Some(link) = self.host.link.borrow().as_ref() {
            link.close();
        }
        self.runner.destroy();
    }
}

/// Starts VectorCraft on `canvas`. `options` is the object [`Options`] describes.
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

    // The host's CJK face: document text falls back to the faces added here (VectorCraft's web
    // build embeds only the Japanese BIZ UDPGothic).
    for url in &opts.fonts {
        match craft_web_host::fetch_bytes(url, None).await {
            Ok(bytes) => {
                if vectorcraft_text::FontDb::global().add_font(bytes) == 0 {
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
        files: Arc::new(WorkspaceFiles {
            opts: opts.clone(),
            state: Mutex::default(),
        }),
        named: RefCell::new(HashMap::new()),
        opens: RefCell::new(Vec::new()),
        messages: RefCell::new(Vec::new()),
        dirty: Cell::new(false),
        link: RefCell::new(None),
        flushing: RefCell::new(HashMap::new()),
        written: RefCell::new(Vec::new()),
        changed: RefCell::new(Vec::new()),
        reopened: RefCell::new(HashMap::new()),
    });
    if let Some(path) = opts.path.clone() {
        let bytes = craft_web_host::read_file(&opts, &path)
            .await
            .map_err(js_err)?;
        host.opens.borrow_mut().push((path, bytes));
    }
    let inbox = Inbox::default();

    let runner = eframe::WebRunner::new();
    let shell_host = host.clone();
    runner
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(move |cc| {
                let ctx = &cc.egui_ctx;
                *shell_host.ctx.borrow_mut() = Some(ctx.clone());
                // The framework's runtime and VectorCraft's interface fonts, as its web build
                // installs them; its file service is the window's ([`WorkspaceFiles`]).
                let spec = InstallSpec::new(ShellInfo::current(), Arc::new(SystemWindows));
                embed::install(ctx, spec, &vectorcraft_ui_egui::ui_fonts())
                    .map_err(|e| e.to_string())?;
                egui_extras::install_image_loaders(ctx);
                craft::host::Host::builder(AppInfo {
                    id: vectorcraft_ui_egui::os_window::SETTINGS_APP_ID,
                    name: vectorcraft_ui_egui::os_window::name(),
                    version: vectorcraft_ui_egui::os_window::version(),
                })
                .i18n(i18n::shared())
                .jobs(Arc::new(InlineJobs))
                .files(shell_host.files.clone())
                .install(ctx);
                let mut session = Session::new();
                // LoAgent's language rather than the browser's.
                if let Some(language) = &shell_host.opts.language {
                    session.prefs.interface_language = plan::language(language);
                }
                let mut app = VectorcraftApp::new(session, services(&shell_host, &inbox));
                app.adopt_context(ctx);
                Ok(Box::new(Shell {
                    app,
                    host: shell_host,
                    inbox,
                }))
            }),
        )
        .await?;
    let wake = Rc::downgrade(&host);
    *host.link.borrow_mut() = Some(Link::connect(&opts, move || {
        if let Some(h) = wake.upgrade() {
            h.repaint();
        }
    }));
    Ok(Mounted { runner, host })
}
