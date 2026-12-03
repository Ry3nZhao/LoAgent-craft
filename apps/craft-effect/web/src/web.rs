use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use craft_web_host::calls::{Write, write_files};
use craft_web_host::mcp;
use craft_web_host::staged::{self, Files, Prepare, Staged};
use craft_web_host::{Link, Options, Picker, extension, file_name};
use effectcraft_engine::{Services, Session};
use effectcraft_ui_egui::EffectcraftApp;
use effectcraft_web::{audio, files, frames, persist, worker};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::plan;

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

thread_local! {
    /// The footage pool of the editor's session (the engine only sees it as a footage source).
    static POOL: RefCell<Option<Arc<effectcraft_media::MediaPool>>> = const { RefCell::new(None) };
    /// Files the engine wrote (saves, Render Queue outputs), not placed in the workspace yet.
    static WRITTEN: RefCell<Vec<(String, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
}

fn take_written() -> Vec<(String, Vec<u8>)> {
    WRITTEN.with(|w| std::mem::take(&mut *w.borrow_mut()))
}

/// The engine's file access in LoAgent: EffectCraft's web table for reads (the workspace files
/// the interface read through loagentd are put there under their paths); writes go to the table
/// quietly and to the workspace, not to the browser's downloads.
struct LoServices;

impl Services for LoServices {
    fn read_file(&self, path: &str) -> std::io::Result<Vec<u8>> {
        files::WebServices.read_file(path)
    }
    fn read_pcraft(&self, path: &str) -> std::io::Result<Vec<u8>> {
        files::WebServices.read_pcraft(path)
    }
    fn write_file(&self, path: &str, data: &[u8]) -> std::io::Result<()> {
        files::STORE.put_file(path, data.into(), false);
        WRITTEN.with(|w| w.borrow_mut().push((path.to_owned(), data.to_vec())));
        Ok(())
    }
    fn store_file(&self, path: &str, data: &[u8]) -> std::io::Result<()> {
        files::WebServices.store_file(path, data)
    }
    fn list_dir(&self, dir: &str) -> Vec<String> {
        files::WebServices.list_dir(dir)
    }
    fn exists(&self, path: &str) -> bool {
        files::WebServices.exists(path)
    }
    fn is_dir(&self, path: &str) -> bool {
        files::WebServices.is_dir(path)
    }
    fn full_path(&self, path: &str) -> Option<String> {
        files::WebServices.full_path(path)
    }
}

/// A session wired as EffectCraft's web build wires it (`effectcraft_web::session`), with the
/// engine's writes and the Render Queue's outputs going to the workspace.
fn session() -> Session {
    let pool = Arc::new(effectcraft_media::MediaPool::new());
    POOL.with(|p| *p.borrow_mut() = Some(pool.clone()));
    let sink: Arc<effectcraft_export::Sink> = Arc::new(|path: &str, data: Vec<u8>| {
        WRITTEN.with(|w| w.borrow_mut().push((path.to_owned(), data)))
    });
    worker::set_job_worker_gpu(true);
    Session {
        services: Arc::new(LoServices),
        footage: pool.clone(),
        importer: Some(Arc::new(files::WebImporter { pool })),
        expr: Some(Arc::new(effectcraft_expr::Expressions)),
        expr_check: Some(effectcraft_expr::check_syntax),
        script: Some(effectcraft_host::script::runner),
        exporter: Some(Arc::new(effectcraft_host::FileExporter {
            sink: Some(sink),
        })),
        config: Some(Arc::new(persist::config())),
        offload: Some(
            Arc::new(worker::WorkerOffload) as Arc<dyn effectcraft_engine::offload::Offload>
        ),
        // The check after opening runs in a job worker, which does not have the workspace files
        // the interface read for the page (they are not kept in browser storage): it marked every
        // footage item missing. The footage is there; the footage check still runs on demand.
        check_footage_on_open: false,
        ..Default::default()
    }
}

/// Puts files read through loagentd where the engine and its workers read them: the web file
/// table (not kept in browser storage) and the footage pool.
fn put_all(read: Files) {
    let Some(pool) = POOL.with(|p| p.borrow().clone()) else {
        return;
    };
    for (path, bytes) in read {
        if path.starts_with('\u{0}') {
            continue;
        }
        let data: Arc<[u8]> = bytes.into();
        files::STORE.put_file(&path, data.clone(), false);
        if extension(&path) != plan::PROJECT {
            pool.add_bytes(&path, data);
        }
    }
}

/// Reads a project and the footage it names (footage that cannot be read stays missing).
async fn read_project(opts: &Options, path: &str, out: &mut Files) -> Result<(), String> {
    let bytes = craft_web_host::read_file(opts, path)
        .await
        .map_err(|e| format!("{path}: {e}"))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    for (stored, f) in plan::footage_paths(&text, path)? {
        if out.contains_key(&f) {
            continue;
        }
        match craft_web_host::read_file(opts, &f).await {
            Ok(b) => {
                if stored != f {
                    out.insert(stored, b.clone());
                }
                out.insert(f, b);
            }
            Err(e) => log::warn!("{f}: {e}"),
        }
    }
    out.insert(path.to_owned(), bytes);
    Ok(())
}

struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    picker: Picker,
    /// Files read for the editor, to open (a project) or import, at the next frame.
    reads: RefCell<Vec<(String, Files)>>,
    messages: RefCell<Vec<String>>,
    dirty: Cell<bool>,
}

impl Host {
    fn repaint(&self) {
        if let Some(ctx) = self.ctx.borrow().as_ref() {
            ctx.request_repaint();
        }
    }

    async fn pick(self: Rc<Self>, exts: Vec<String>) {
        let exts: Vec<&str> = exts.iter().map(String::as_str).collect();
        let purpose = if exts == [plan::PROJECT] {
            "open"
        } else {
            "import"
        };
        let Some(path) = self.picker.pick(purpose, &exts).await else {
            return;
        };
        let mut read = Files::new();
        let r = if extension(&path) == plan::PROJECT {
            read_project(&self.opts, &path, &mut read).await
        } else {
            craft_web_host::read_file(&self.opts, &path)
                .await
                .map(|b| {
                    read.insert(path.clone(), b);
                })
                .map_err(|e| format!("{path}: {e}"))
        };
        match r {
            Ok(()) => self.reads.borrow_mut().push((path, read)),
            Err(e) => self
                .messages
                .borrow_mut()
                .push(format!("Could not open {e}")),
        }
        self.repaint();
    }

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
            host.messages.borrow_mut().push(message);
            host.repaint();
        });
    }
}

/// Footage of an opened project, marked missing although the interface read its file.
///
/// On `wasm32-unknown-unknown`, `Path::is_absolute` is false for every path (it is neither unix
/// nor wasi), so the engine's footage path check on opening (`doc_path::resolve_footage`, through
/// `craft_docpath::resolve_absolute`) refuses every footage path and marks the item missing. The
/// interface clears that for footage whose file it put in the table (a relative path resolved
/// from the project's folder), in the open and the saved project alike, so the project stays as
/// saved; the paths' bookkeeping is reset (it only remembers the refusals).
fn find_footage(s: &mut Session) {
    let folder = s
        .path
        .as_deref()
        .map(craft_web_host::parent)
        .map(str::to_owned);
    let fix = |p: &mut effectcraft_project::Project| -> bool {
        let mut changed = false;
        for item in p.items.values_mut() {
            let effectcraft_project::ItemKind::Footage(f) = &mut item.kind else {
                continue;
            };
            if !f.missing || f.path.is_empty() {
                continue;
            }
            let path = match &folder {
                Some(dir) if !craft_web_host::is_absolute(&f.path) => {
                    plan::stored_path(&f.path, &format!("{dir}/x"))
                }
                _ => f.path.clone(),
            };
            if files::STORE.file(&path).is_some() {
                f.path = path;
                f.missing = false;
                changed = true;
            }
        }
        changed
    };
    let mut project = (*s.project).clone();
    if !fix(&mut project) {
        return;
    }
    let clean = !s.is_dirty();
    s.project = Arc::new(project);
    let mut saved = (*s.saved_project).clone();
    fix(&mut saved);
    s.saved_project = Arc::new(saved);
    s.stored_paths = Default::default();
    s.revision += 1;
    if clean {
        s.saved_revision = s.revision;
    }
}

/// Opens a project or imports footage (from table paths), as EffectCraft's web build does with
/// picked and dropped files.
fn open_or_import(app: &mut EffectcraftApp, path: &str) {
    let r = if extension(path) == plan::PROJECT {
        let r = app.session.execute("file.open", json!({"path": path}));
        find_footage(&mut app.session);
        r
    } else {
        app.session.execute("file.import", json!({"paths": [path]}))
    };
    if let Err(e) = r {
        app.ui.status = e.to_string();
    }
}

/// The engine's writes, placed in the workspace; a save of the project's own file (Save, Save
/// As) tells the window, once written, that it is the project's file.
fn placed(host: &Host, project: Option<&str>) -> Vec<Write> {
    take_written()
        .into_iter()
        .map(|(path, bytes)| {
            let path = plan::written_to(&host.opts, &path, project);
            let write = Write::new(path.clone(), bytes);
            if project != Some(path.as_str()) {
                return write;
            }
            let picker = host.picker.clone();
            write.then(move || picker.opened(&path))
        })
        .collect()
}

/// Tells the window the open project's file, when it is a workspace file (not a dropped one).
fn opened(host: &Host, session: &Session) {
    let root = format!("{}/", host.opts.root.trim_end_matches('/'));
    if let Some(path) = session.path.as_deref().filter(|p| p.starts_with(&root)) {
        host.picker.opened(path);
    }
}

struct Shell {
    app: EffectcraftApp,
    /// EffectCraft's own MCP server (the headless backend's), run on the editor's session.
    server: effectcraft_automation::McpServer,
    host: Rc<Host>,
    staged: Staged,
}

impl Shell {
    fn project(&self) -> Option<String> {
        self.app.session.path.clone()
    }

    /// One request through EffectCraft's MCP server on the editor's own session: the session is
    /// lent to the server's headless backend for the call, so the tools are the headless ones.
    fn handle(&mut self, line: &str) -> Option<String> {
        let mut msg: Value = serde_json::from_str(line).ok()?;
        if let Some(call) = mcp::tool_call(line) {
            if plan::runs_script(&call) {
                return Some(mcp::tool_reply(&call.id, plan::NO_SCRIPTS, true));
            }
            if let Some(p) = plan::outside_root(&call, &self.host.opts) {
                return Some(mcp::tool_reply(
                    &call.id,
                    &format!("{p}: outside the workspace ({})", self.host.opts.root),
                    true,
                ));
            }
            put_all(self.staged.take_files());
            msg["params"]["arguments"] = plan::absolute_args(call.arguments, &self.host.opts);
        }
        let Some(lent) = self.server.backend().session() else {
            return Some(mcp::tool_reply(
                &msg["id"],
                "the editor's session is not available",
                true,
            ));
        };
        std::mem::swap(lent, &mut self.app.session);
        let reply = self.server.handle(&msg);
        if let Some(lent) = self.server.backend().session() {
            std::mem::swap(lent, &mut self.app.session);
        }
        if mcp::tool_call(line).is_some_and(|c| plan::opens_project(&c)) {
            find_footage(&mut self.app.session);
            opened(&self.host, &self.app.session);
        }
        reply.map(|r| r.to_string())
    }
}

impl eframe::App for Shell {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Files dropped on the editor's canvas: read, put in the table, opened or imported.
        for f in std::mem::take(&mut raw.dropped_files) {
            let name = f
                .path()
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "dropped".into());
            let host = self.host.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match f.bytes_async().await {
                    Ok(bytes) => {
                        let path = format!("/{name}");
                        host.reads
                            .borrow_mut()
                            .push((path.clone(), Files::from([(path, bytes)])));
                        host.repaint();
                    }
                    Err(e) => log::error!("couldn't read dropped file {name}: {e}"),
                }
            });
        }
        eframe::App::raw_input_hook(&mut self.app, ctx, raw);
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        for (path, read) in std::mem::take(&mut *self.host.reads.borrow_mut()) {
            put_all(read);
            open_or_import(&mut self.app, &path);
            if self.app.session.path.as_deref() == Some(path.as_str()) {
                opened(&self.host, &self.app.session);
            }
        }
        let messages = std::mem::take(&mut *self.host.messages.borrow_mut());
        if let Some(m) = messages.into_iter().next_back() {
            self.app.ui.status = m;
        }
        self.app.tick(ctx, frame);
        // The user's saves and renders go to the workspace.
        let writes = placed(&self.host, self.project().as_deref());
        self.host.write_in_background(writes);
        // The agent's requests, between frames, on the editor the user sees.
        let host = self.host.clone();
        let staged = self.staged.clone();
        staged.pump(
            |call| {
                let r = plan::reads(call, &host.opts);
                if r.projects.is_empty() && r.files.is_empty() {
                    return None;
                }
                let opts = host.opts.clone();
                Some(Box::pin(async move {
                    let mut read = Files::new();
                    for p in &r.projects {
                        read_project(&opts, p, &mut read).await?;
                    }
                    read.extend(staged::read_all(opts.clone(), r.files).await?);
                    Ok(read)
                }) as Prepare)
            },
            |line| {
                let reply = self.handle(line);
                let project = self.project();
                for w in placed(&self.host, project.as_deref()) {
                    self.staged.write(w);
                }
                ctx.request_repaint();
                reply
            },
        );
        self.app.finish_ime_logic(ctx);
        self.host.dirty.set(self.app.session.is_dirty());
        // Last, as EffectCraft's web build: the craft runtime's close path.
        self.app.close_path(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut self.app, ui, frame);
    }
}

/// EffectCraft mounted on a canvas; `index.js` wraps it for the window.
#[wasm_bindgen]
pub struct Mounted {
    runner: eframe::WebRunner,
    link: Link,
    host: Rc<Host>,
}

#[wasm_bindgen]
impl Mounted {
    /// Opens another project of the workspace in this editor.
    pub async fn open(&self, path: String) -> Result<(), JsValue> {
        let mut read = Files::new();
        read_project(&self.host.opts, &path, &mut read)
            .await
            .map_err(js_err)?;
        self.host.reads.borrow_mut().push((path, read));
        self.host.repaint();
        Ok(())
    }

    pub fn focus(&self) {
        self.link.focus();
    }

    pub fn dirty(&self) -> bool {
        self.host.dirty.get()
    }

    pub fn destroy(&self) {
        self.link.close();
        self.runner.destroy();
    }
}

/// Starts EffectCraft on `canvas`. `options` is the object [`Options`] describes. `index.js` has
/// compiled the wasm into `globalThis.effectcraftModule` (the workers instantiate it too) and
/// points the workers and the audio worklet at the package.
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
    // The interface language LoAgent shows ("Match System" in EffectCraft's settings).
    let browser: Vec<String> = web_sys::window()
        .map(|w| {
            w.navigator()
                .languages()
                .iter()
                .filter_map(|v| v.as_string())
                .collect()
        })
        .unwrap_or_default();
    effectcraft_ui_egui::i18n::set_system_locales(opts.language.clone(), browser);
    audio::install_unlock();
    let host = Rc::new(Host {
        opts: opts.clone(),
        ctx: RefCell::new(None),
        picker,
        reads: RefCell::new(Vec::new()),
        messages: RefCell::new(Vec::new()),
        dirty: Cell::new(false),
    });
    let mut first = Files::new();
    if let Some(path) = &opts.path {
        read_project(&opts, path, &mut first)
            .await
            .map_err(js_err)?;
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
    let staged = Staged::new(link.clone(), opts.clone(), wake);
    let runner = eframe::WebRunner::new();
    let (shell_host, shell_staged) = (host.clone(), staged.clone());
    let started = runner
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(move |cc| {
                // The craft runtime without window services, as EffectCraft's web build.
                effectcraft_ui_egui::framework::install_headless(&cc.egui_ctx);
                EffectcraftApp::install_ime_reset_hooks(&cc.egui_ctx);
                *shell_host.ctx.borrow_mut() = Some(cc.egui_ctx.clone());
                let gpu_failures =
                    effectcraft_ui_egui::gpu_failure::GpuFailureBridge::new(&cc.egui_ctx);
                let mut session = session();
                session.load_settings();
                // No demo, no restored browser session: the file LoAgent opened, else empty.
                if let Some(path) = shell_host.opts.path.clone() {
                    put_all(std::mem::take(&mut first));
                    match session.execute("file.open", json!({"path": path})) {
                        Ok(_) => opened(&shell_host, &session),
                        Err(e) => log::error!("{path}: {e}"),
                    }
                    find_footage(&mut session);
                }
                let mut app = EffectcraftApp::new(session);
                app.set_gpu_failure_bridge(gpu_failures);
                hooks(&mut app, &shell_host);
                // Viewer frames render in two frame workers, as EffectCraft's web build does.
                app.frames
                    .set_remote(Some(Arc::new(frames::WebFrames::start(2, true))));
                app.frames
                    .set_virtual_id(Arc::new(|path| files::STORE.file_identity(path)));
                let server = effectcraft_automation::McpServer::new(
                    effectcraft_automation::Backend::headless(Session::default()),
                );
                Ok(Box::new(Shell {
                    app,
                    server,
                    host: shell_host,
                    staged: shell_staged,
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

/// The editor's file dialogs: LoAgent's picker to open and import; saving goes into the
/// workspace (next to the project, or in the root) without a dialog.
fn hooks(app: &mut EffectcraftApp, host: &Rc<Host>) {
    let h = host.clone();
    app.hooks.pick_files = Some(Box::new(move |exts: &[&str]| {
        if h.picker.available() {
            wasm_bindgen_futures::spawn_local(
                h.clone()
                    .pick(exts.iter().map(|e| (*e).to_owned()).collect()),
            );
        }
        Vec::new()
    }));
    let h = host.clone();
    app.hooks.pick_open_project = Some(Box::new(move || {
        if h.picker.available() {
            wasm_bindgen_futures::spawn_local(h.clone().pick(vec![plan::PROJECT.to_owned()]));
        }
        None
    }));
    let root = host.opts.root.clone();
    app.hooks.pick_save = Some(Box::new(move |name: &str| {
        let name = if name.is_empty() {
            "Untitled Project.ecproj"
        } else {
            file_name(name)
        };
        Some(format!("{}/{name}", root.trim_end_matches('/')))
    }));
    app.hooks.audio_device = Some(Box::new(audio::open));
    app.hooks.audio_devices = Some(Box::new(|| vec!["Browser default output".into()]));
}
