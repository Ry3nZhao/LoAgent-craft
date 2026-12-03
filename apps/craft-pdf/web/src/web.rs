use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use craft::host::{FileError, Files as FileService, PickId, PickRequest, Picked, WriteIntent};
use craft::platform::browser_files::BrowserFiles;
use craft_web_host::mcp::{self, editor};
use craft_web_host::{Link, Options, Picker, file_name, parent};
use pdfcraft_ui_egui::{AppServices, PdfCraftApp};
use serde_json::Value;
use wasm_bindgen::prelude::*;

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// The directory new files go to: that of the PDF last opened or saved.
#[derive(Default)]
struct Files {
    last_dir: Option<String>,
}

impl Files {
    fn opened(&mut self, path: &str) {
        self.last_dir = Some(parent(path).to_owned());
    }

    /// The workspace path a file PdfCraft writes as `path` goes to: a workspace file (a tab's
    /// own) as it is, a bare name (Save As, exports) beside the last PDF.
    fn target(&self, opts: &Options, path: &str) -> String {
        if craft_web_host::is_absolute(path) {
            return path.to_owned();
        }
        let dir = self.last_dir.as_deref().unwrap_or(&opts.root);
        format!("{}/{}", dir.trim_end_matches('/'), file_name(path))
    }
}

thread_local! {
    /// The mounted editors, for their file services (which must be `Send`, so they name their
    /// editor by key).
    static HOSTS: RefCell<HashMap<u64, Weak<Host>>> = RefCell::new(HashMap::new());
}

static NEXT_KEY: AtomicU64 = AtomicU64::new(1);

/// The tickets [`WorkspaceFiles`] answers itself, apart from the browser service's.
const OWN_TICKETS: u64 = 1 << 62;

/// PdfCraft's file service in LoAgent: saves and Save As write to the workspace through
/// loagentd (the browser service would download them or ask the browser's save picker); picks
/// (File › Open) are the browser's.
struct WorkspaceFiles {
    browser: BrowserFiles,
    /// The editor's key in [`HOSTS`].
    key: u64,
    /// Save As answers, taken on a later pass.
    answers: Mutex<Vec<(PickId, Picked)>>,
    next: AtomicU64,
}

impl WorkspaceFiles {
    fn host(&self) -> Option<Rc<Host>> {
        HOSTS.with(|h| h.borrow().get(&self.key).and_then(Weak::upgrade))
    }

    fn answers(&self) -> std::sync::MutexGuard<'_, Vec<(PickId, Picked)>> {
        self.answers.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl FileService for WorkspaceFiles {
    fn pick(&self, request: PickRequest) -> PickId {
        self.browser.pick(request)
    }

    fn take_answer(&self, id: PickId) -> Option<Picked> {
        let mut answers = self.answers();
        match answers.iter().position(|(a, _)| *a == id) {
            Some(at) => Some(answers.remove(at).1),
            None => {
                drop(answers);
                self.browser.take_answer(id)
            }
        }
    }

    fn forget(&self, id: PickId) {
        self.answers().retain(|(a, _)| *a != id);
        self.browser.forget(id);
    }

    fn pick_pending(&self) -> bool {
        self.browser.pick_pending()
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        self.browser.read(path)
    }

    /// Written in the background; `Ok(true)`: the host took the bytes and says when they are
    /// written (as WordCraft's, PdfCraft marks the document saved now; a failed write shows as a
    /// notice). In the browser PdfCraft writes a document here only to its own file (Save); a
    /// write to a new place (`SaveAs`) is an export, which the tab does not follow.
    fn write(&self, path: &Path, bytes: &[u8], _intent: WriteIntent) -> Result<bool, FileError> {
        let host = self.host().ok_or(FileError::Unsupported)?;
        let path = host
            .files
            .borrow()
            .target(&host.opts, &path.to_string_lossy());
        host.save(path, bytes, false);
        Ok(true)
    }

    fn last_folder(&self, purpose: &str) -> Option<std::path::PathBuf> {
        self.browser.last_folder(purpose)
    }

    /// Save As: the file goes beside the last PDF under the name PdfCraft proposes, and the
    /// document takes it as its file.
    fn save(&self, request: PickRequest, bytes: Vec<u8>) -> PickId {
        let id = PickId(OWN_TICKETS + self.next.fetch_add(1, Ordering::Relaxed));
        let picked = match self.host() {
            Some(host) => {
                let name = request.file_name.as_deref().unwrap_or("document.pdf");
                let path = host.files.borrow().target(&host.opts, file_name(name));
                host.save(path.clone(), &bytes, true);
                host.repaint();
                Picked::Paths(vec![path.into()])
            }
            None => Picked::Failed("the editor was closed".into()),
        };
        self.answers().push((id, picked));
        id
    }

    fn can_pick(&self) -> bool {
        self.browser.can_pick()
    }

    fn browser_saves(&self) -> bool {
        self.browser.browser_saves()
    }
}

/// What PdfCraft's hooks and the frame share.
struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    files: RefCell<Files>,
    /// The window's callbacks: only `opened` (the tab follows the PDF's file).
    picker: Picker,
    /// Workspace files to open as tabs on the next frame: (path, bytes).
    opens: RefCell<Vec<(String, Vec<u8>)>>,
    /// Notices from saves that finished between frames.
    messages: RefCell<Vec<String>>,
    /// Whether a tab has unsaved work (PdfCraft reports it every frame).
    dirty: Cell<bool>,
    /// The backend's `editor.flush` requests waiting for their file's write: path → ids.
    flushing: RefCell<HashMap<String, Vec<Value>>>,
    /// The connection back to loagentd, set once the link is up.
    link: RefCell<Option<Link>>,
    /// Files changed on disk elsewhere (the window's `changed`), handled on the next frame.
    changed: RefCell<Vec<String>>,
    /// When each file was last opened again (ms): the window's notice for a change the
    /// backend already had reopened is not acted on twice.
    reopened: RefCell<HashMap<String, f64>>,
}

impl Host {
    fn repaint(&self) {
        if let Some(ctx) = self.ctx.borrow().as_ref() {
            ctx.request_repaint();
        }
    }

    /// Hands a workspace file to PdfCraft: it opens as a tab on the next frame, its file `path`
    /// (where Save writes it back).
    fn deliver(&self, path: &str, bytes: Vec<u8>) {
        self.opens.borrow_mut().push((path.to_owned(), bytes));
        self.repaint();
    }

    /// A save of PdfCraft's ([`WorkspaceFiles`]): writes the PDF to the workspace in the
    /// background.
    fn save(self: &Rc<Self>, path: String, bytes: &[u8], save_as: bool) {
        if save_as {
            self.files.borrow_mut().opened(&path);
        }
        let (host, bytes) = (self.clone(), bytes.to_vec());
        wasm_bindgen_futures::spawn_local(async move {
            let written = craft_web_host::write_file(&host.opts, &path, &bytes).await;
            // The backend waited for this file to be on disk before its tool reads it.
            let waiting = host.flushing.borrow_mut().remove(&path).unwrap_or_default();
            if let Some(link) = host.link.borrow().as_ref() {
                for id in waiting {
                    link.send(&match &written {
                        Ok(()) => mcp::result_reply(&id, &serde_json::json!({"saved": true})),
                        Err(e) => mcp::error_reply(&id, -32000, e),
                    });
                }
            }
            let message = match written {
                Ok(()) => {
                    if save_as {
                        host.picker.opened(&path);
                    }
                    format!("Saved {path}")
                }
                Err(e) => {
                    log::error!("saving {path}: {e}");
                    format!("Could not save {path}: {e}")
                }
            };
            host.messages.borrow_mut().push(message);
            host.repaint();
        });
    }
}

struct Shell {
    app: PdfCraftApp,
    /// The intake's sender, kept while the editor runs.
    _opens: craft::platform::open::IntakeSender,
    host: Rc<Host>,
}

impl Shell {
    /// The workspace files open as tabs, with their tab index and whether they have unsaved
    /// edits.
    fn open_files(&self) -> Vec<(usize, String, bool)> {
        self.app
            .views
            .iter()
            .enumerate()
            .filter_map(|(i, v)| {
                let doc = self.app.session.get(v.id)?;
                let path = doc
                    .path
                    .clone()
                    .filter(|p| craft_web_host::is_absolute(p))?;
                Some((i, path, doc.dirty))
            })
            .collect()
    }

    /// Opens the workspace files handed over since the last frame, each with its file.
    fn open_requested(&mut self, ctx: &egui::Context) {
        let opens = std::mem::take(&mut *self.host.opens.borrow_mut());
        for (path, bytes) in opens {
            self.host.files.borrow_mut().opened(&path);
            self.host.picker.opened(&path);
            if let Err(e) = self
                .app
                .open_bytes(ctx, file_name(&path), Some(path.clone()), bytes)
            {
                self.app.notify(format!("Could not open {path}: {e}"));
            }
        }
    }

    /// Closes tab `i` and opens `path` again from disk.
    fn reopen(&mut self, i: usize, path: &str) {
        self.app.close_tab(i);
        self.host
            .reopened
            .borrow_mut()
            .insert(path.to_owned(), js_sys::Date::now());
        let (host, path) = (self.host.clone(), path.to_owned());
        wasm_bindgen_futures::spawn_local(async move {
            match craft_web_host::read_file(&host.opts, &path).await {
                Ok(bytes) => host.deliver(&path, bytes),
                Err(e) => {
                    host.messages
                        .borrow_mut()
                        .push(format!("Could not open {path} again: {e}"));
                    host.repaint();
                }
            }
        });
    }

    /// Files changed elsewhere: tabs without unsaved edits open them again (not a change the
    /// backend had this editor reopen a moment ago).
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
            if changed.contains(&path) && !dirty && !recent {
                self.reopen(i, &path);
            }
        }
    }

    /// The backend's requests (`loagent/ui.request`): keeping this editor in step with the
    /// tools it runs on the files (`loagent_app_sdk::bridge`).
    fn answer(&mut self, ctx: &egui::Context, link: &Link, line: &str) {
        if let Some(reply) = mcp::interface_only_reply(line, "craft-pdf-ui") {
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
        let tab = self.open_files().into_iter().find(|(_, p, _)| *p == path);
        match call.method.as_str() {
            editor::FILES => {
                let files: Vec<Value> = self
                    .open_files()
                    .into_iter()
                    .map(|(_, path, dirty)| serde_json::json!({"path": path, "dirty": dirty}))
                    .collect();
                link.send(&mcp::result_reply(
                    &call.id,
                    &serde_json::json!({"files": files}),
                ));
            }
            editor::FLUSH => match tab {
                Some((i, path, true)) => {
                    // PdfCraft's own Save of that tab; the answer goes out once it is written.
                    self.host
                        .flushing
                        .borrow_mut()
                        .entry(path)
                        .or_default()
                        .push(call.id);
                    let active = self.app.active;
                    self.app.active = Some(i);
                    self.app.run_command(ctx, "file.save");
                    self.app.active = active;
                }
                _ => link.send(&mcp::result_reply(
                    &call.id,
                    &serde_json::json!({"saved": false}),
                )),
            },
            editor::RELOAD => match tab {
                Some((i, path, _)) => {
                    self.reopen(i, &path);
                    link.send(&mcp::result_reply(
                        &call.id,
                        &serde_json::json!({"reloaded": true}),
                    ));
                }
                None => link.send(&mcp::result_reply(
                    &call.id,
                    &serde_json::json!({"reloaded": false}),
                )),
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
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        eframe::App::raw_input_hook(&mut self.app, ctx, raw);
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        for m in std::mem::take(&mut *self.host.messages.borrow_mut()) {
            self.app.notify(m);
        }
        self.open_requested(ctx);
        eframe::App::logic(&mut self.app, ctx, frame);
        self.follow_changes();
        let link = self.host.link.borrow().clone();
        if let Some(link) = link {
            for line in link.take() {
                self.answer(ctx, &link, &line);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut self.app, ui, frame);
    }
}

/// PdfCraft mounted on a canvas; `index.js` wraps it for the window.
#[wasm_bindgen]
pub struct Mounted {
    runner: eframe::WebRunner,
    host: Rc<Host>,
}

#[wasm_bindgen]
impl Mounted {
    /// Opens another PDF of the workspace in this editor (a new tab).
    pub async fn open(&self, path: String) -> Result<(), JsValue> {
        let bytes = craft_web_host::read_file(&self.host.opts, &path)
            .await
            .map_err(js_err)?;
        self.host.deliver(&path, bytes);
        Ok(())
    }

    /// Whether there are unsaved changes (the window asks before closing the editor).
    pub fn dirty(&self) -> bool {
        self.host.dirty.get()
    }

    /// Workspace files changed on disk elsewhere (the window's notice).
    pub fn changed(&self, paths: Vec<String>) {
        self.host.changed.borrow_mut().extend(paths);
        self.host.repaint();
    }

    /// In front: nothing to do (the agent's calls go to the backend, which reaches this editor
    /// through loagentd).
    pub fn focus(&self) {}

    /// Stops the editor.
    pub fn destroy(&self) {
        if let Some(link) = self.host.link.borrow().as_ref() {
            link.close();
        }
        self.runner.destroy();
        HOSTS.with(|h| h.borrow_mut().retain(|_, w| w.strong_count() > 0));
    }
}

/// PdfCraft's code for LoAgent's interface language (`zh-hans`, else its primary subtag), when
/// its catalogs are in this build.
fn language_code(language: &str) -> Option<&'static str> {
    use pdfcraft_ui_egui::i18n::normalize_pref;
    let primary = language.split(['-', '_']).next().unwrap_or(language);
    normalize_pref(language).or_else(|| normalize_pref(primary))
}

/// Installs the framework runtime on eframe's context with the interface fonts of `lang`, as
/// PdfCraft's web build does: once, before the app is built.
fn install_runtime(
    cc: &eframe::CreationContext<'_>,
    lang: pdfcraft_ui_egui::i18n::Lang,
) -> Result<(), String> {
    use craft::host::target::ShellInfo;
    use craft::ui::InstallSpec;
    let ctx = cc.egui_ctx.clone();
    let system = craft::ui::runtime::env::SystemReader::start(move || ctx.request_repaint());
    let spec = InstallSpec::new(
        ShellInfo::default(),
        Arc::new(craft::window::system::SystemWindows),
    )
    .system(system);
    craft::ui::shell::embed::install(&cc.egui_ctx, spec, &pdfcraft_ui_egui::fonts::ui_fonts(lang))
        .map(drop)
        .map_err(|error| format!("the runtime could not be installed: {error}"))
}

/// Starts PdfCraft on `canvas`. `options` is the object [`Options`] describes.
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

    let host = Rc::new(Host {
        opts: opts.clone(),
        ctx: RefCell::new(None),
        files: RefCell::new(Files::default()),
        picker: Picker::from_options(&options),
        opens: RefCell::new(Vec::new()),
        messages: RefCell::new(Vec::new()),
        dirty: Cell::new(false),
        flushing: RefCell::new(HashMap::new()),
        link: RefCell::new(None),
        changed: RefCell::new(Vec::new()),
        reopened: RefCell::new(HashMap::new()),
    });
    let key = NEXT_KEY.fetch_add(1, Ordering::Relaxed);
    HOSTS.with(|h| h.borrow_mut().insert(key, Rc::downgrade(&host)));
    if let Some(path) = opts.path.clone() {
        let bytes = craft_web_host::read_file(&opts, &path)
            .await
            .map_err(js_err)?;
        host.deliver(&path, bytes);
    }

    let runner = eframe::WebRunner::new();
    let shell_host = host.clone();
    runner
        .start(
            canvas,
            eframe::WebOptions {
                renderer: eframe::Renderer::Glow,
                ..Default::default()
            },
            Box::new(move |cc| {
                *shell_host.ctx.borrow_mut() = Some(cc.egui_ctx.clone());
                // LoAgent's language rather than the browser's.
                let language = shell_host.opts.language.as_deref().and_then(|l| {
                    let code = language_code(l);
                    if code.is_none() {
                        log::warn!("interface language {l}: not in this build of PdfCraft");
                    }
                    code
                });
                let lang = pdfcraft_ui_egui::i18n::Lang::from_pref(
                    language.unwrap_or(pdfcraft_ui_egui::i18n::AUTO),
                );
                install_runtime(cc, lang)?;
                let ctx = cc.egui_ctx.clone();
                let wake = craft::host::Wake::new(move || ctx.request_repaint());
                // Files from the browser (a drop) open through the intake; the workspace's go
                // straight in with their file (`Shell::open_requested`).
                let (intake, opens) = craft::platform::open::FileIntake::new(wake.clone());
                let files = WorkspaceFiles {
                    browser: BrowserFiles::new(move || wake.wake()),
                    key,
                    answers: Mutex::new(Vec::new()),
                    next: AtomicU64::new(0),
                };
                let app_host = craft::host::Host::builder(pdfcraft_ui_egui::APP_INFO)
                    .files(Arc::new(files))
                    .i18n(pdfcraft_ui_egui::i18n::host_catalogs())
                    .build();
                // No stored settings: the page's storage belongs to LoAgent's window.
                let mut app = PdfCraftApp::with_host(
                    Arc::new(app_host),
                    AppServices::system(&cc.egui_ctx, intake),
                );
                if let Some(code) = language
                    && let Err(e) = app.set_option(&cc.egui_ctx, "language", code)
                {
                    log::warn!("interface language {code}: {e}");
                }
                let dirty = shell_host.clone();
                app.host_dirty = Some(Box::new(move |d: bool| dirty.dirty.set(d)));
                Ok(Box::new(Shell {
                    app,
                    _opens: opens,
                    host: shell_host,
                }))
            }),
        )
        .await?;
    // Connected back, the backend's tools keep this editor in step (`editor.*` methods).
    let wake = Rc::downgrade(&host);
    *host.link.borrow_mut() = Some(Link::connect(&opts, move || {
        if let Some(h) = wake.upgrade() {
            h.repaint();
        }
    }));
    Ok(Mounted { runner, host })
}
