use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use cadcraft_engine::Session;
use cadcraft_engine::cmd::file::{
    EntityCodec, IoHooks, set_deliver, set_entity_codec, set_io, set_write_as,
};
use cadcraft_ui_egui::control::{self, ControlRequest, Outcome};
use cadcraft_ui_egui::{CadApp, Services};
use craft_web_host::calls::{Calls, Write, write_files};
use craft_web_host::{Link, Options, Picker, b64, file_name, mcp, parent};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::plan;

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// The name CADCraft's font search knows the host's CJK face by.
const CJK_FONT: &str = "NotoSansCJKsc-Regular";

/// A drawing to open: its workspace file (none for a dropped file), its name, its bytes.
type Open = (Option<String>, String, Vec<u8>);

/// What the editor's hooks, the agent's calls and the frame share.
struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    picker: Picker,
    /// Files CADCraft handed over (its deliver hook): (name, bytes).
    delivered: RefCell<Vec<(String, Vec<u8>)>>,
    /// Drawings to open: (workspace file, or none for a dropped file; name; bytes).
    opens: RefCell<Vec<Open>>,
    /// The folder of the last drawing opened or saved (new files go there).
    last_dir: RefCell<Option<String>>,
    /// Status-bar messages from writes that finished between frames.
    messages: RefCell<Vec<String>>,
    dirty: Cell<bool>,
}

impl Host {
    fn repaint(&self) {
        if let Some(ctx) = self.ctx.borrow().as_ref() {
            ctx.request_repaint();
        }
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
            host.messages.borrow_mut().push(message);
            host.repaint();
        });
    }

    /// File › Open: the window's picker, then the file is read through loagentd.
    async fn pick(self: Rc<Self>) {
        let Some(path) = self.picker.pick("open", &["dxf", "dwg"]).await else {
            return;
        };
        match craft_web_host::read_file(&self.opts, &path).await {
            Ok(bytes) => {
                let name = file_name(&path).to_owned();
                self.opens.borrow_mut().push((Some(path), name, bytes));
            }
            Err(e) => self
                .messages
                .borrow_mut()
                .push(format!("Could not open {path}: {e}")),
        }
        self.repaint();
    }
}

thread_local! {
    /// The editor whose frame or call is running: CADCraft's deliver hook is one global `fn`.
    static CURRENT: RefCell<Weak<Host>> = const { RefCell::new(Weak::new()) };
}

fn set_current(host: &Rc<Host>) {
    CURRENT.with(|c| *c.borrow_mut() = Rc::downgrade(host));
}

/// CADCraft's deliver hook: every file it writes in the browser (SAVE, SAVEAS, EXPORT, PLOT …)
/// comes here by name; the editor running it places it ([`Shell::place_delivered`], or the
/// agent's call it belongs to).
fn deliver(name: &str, _mime: &str, bytes: &[u8]) -> Result<(), String> {
    let host = CURRENT
        .with(|c| c.borrow().upgrade())
        .ok_or("no editor is taking files")?;
    host.delivered
        .borrow_mut()
        .push((name.to_owned(), bytes.to_vec()));
    host.repaint();
    Ok(())
}

/// The file formats, as CADCraft's own web build installs them (process-wide, first one wins).
fn install_io() {
    set_io(IoHooks {
        read: |b, name| cadcraft_io::read(b, name).map_err(|e| e.to_string()),
        write: |d, name| cadcraft_io::write(d, name).map_err(|e| e.to_string()),
        plot: Some(|d, space, opts| {
            cadcraft_io::plotter::plot(d, space, opts).map_err(|e| e.to_string())
        }),
    });
    set_write_as(|d, name, o| {
        cadcraft_io::write_with(
            d,
            name,
            &cadcraft_io::SaveOptions {
                version: o.version,
                binary: o.binary,
            },
        )
        .map_err(|e| e.to_string())
    });
    set_entity_codec(EntityCodec {
        groups: cadcraft_io::entity_groups,
        entity: cadcraft_io::entity_from_groups,
    });
    set_deliver(deliver);
}

/// Opens drawing bytes in the editor; `path` (a workspace file) becomes its file, so QSAVE
/// writes back to it.
fn open_in(
    app: &mut CadApp,
    host: &Host,
    path: Option<&str>,
    name: &str,
    bytes: &[u8],
) -> Result<Value, String> {
    let r = app.run("open", json!({"data": b64::encode(bytes), "name": name}))?;
    if let Some(path) = path {
        if let Ok(st) = app.session.state_mut() {
            st.path = Some(path.to_owned());
        }
        *host.last_dir.borrow_mut() = Some(parent(path).to_owned());
        host.picker.opened(path);
    }
    Ok(r)
}

/// The active drawing's file, if it has one in the workspace.
fn active_file(app: &CadApp) -> Option<String> {
    app.session
        .state()
        .ok()
        .and_then(|st| st.path.clone())
        .filter(|p| craft_web_host::is_absolute(p))
}

/// The active drawing's file as it will be once made absolute ([`Shell::absolute_files`]): a
/// file CADCraft delivered to this path is the drawing's own (QSAVE, SAVEAS), not an export.
fn active_file_to_be(app: &CadApp, host: &Host) -> Option<String> {
    let path = app.session.state().ok()?.path.clone()?;
    Some(plan::absolute(
        &host.opts,
        &path,
        host.last_dir.borrow().as_deref(),
    ))
}

/// A write of the active drawing's own file tells the window, once written, that it is the file.
fn written(host: &Host, path: String, bytes: Vec<u8>, own: Option<&str>) -> Write {
    let write = Write::new(path.clone(), bytes);
    if own != Some(path.as_str()) {
        return write;
    }
    let picker = host.picker.clone();
    write.then(move || picker.opened(&path))
}

/// The open editor as an MCP backend: each call runs through CADCraft's control handler; the
/// files a call names are read by the host first, and what it writes is written before the
/// answer goes back ([`Calls`]).
struct Live {
    app: Rc<RefCell<CadApp>>,
    ctx: egui::Context,
    host: Rc<Host>,
    calls: Calls,
}

impl Live {
    fn handle(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let (request, _reply) = ControlRequest::new(method, params);
        let mut app = self.app.borrow_mut();
        match control::handle(&mut app, &self.ctx, &request) {
            Outcome::Done(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => {
                Ok(v.get("result").cloned().unwrap_or(Value::Null))
            }
            Outcome::Done(v) => Err(v
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_owned()),
            // `screenshot` calls are answered from the frame (`Shell`).
            Outcome::Screenshot { .. } => {
                Err("ask for a screenshot with the `screenshot` tool".into())
            }
        }
    }

    /// A command whose `path` names a file to read: its bytes as `data` instead.
    fn with_data(&self, mut p: Value) -> Result<Value, String> {
        if let Some(path) = p.get("path").and_then(Value::as_str) {
            let path = self.host.opts.resolve(path);
            let bytes = self.calls.file(&path)?;
            if let Some(o) = p.as_object_mut() {
                o.remove("path");
                o.insert("data".into(), json!(b64::encode(&bytes)));
                o.insert("name".into(), json!(file_name(&path)));
            }
        }
        Ok(p)
    }

    fn open(&mut self, p: &Value) -> Result<Value, String> {
        let path = p
            .get("path")
            .and_then(Value::as_str)
            .ok_or("open: missing `path`")?;
        let path = self.host.opts.resolve(path);
        let bytes = self.calls.file(&path)?;
        let mut app = self.app.borrow_mut();
        open_in(&mut app, &self.host, Some(&path), file_name(&path), &bytes)
    }
}

impl cadcraft_mcp::Backend for Live {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        set_current(&self.host);
        let file = active_file(&self.app.borrow());
        let target = plan::target(method, &params, file.as_deref(), &self.host.opts);
        if let Some(t) = &target
            && !plan::inside(&self.host.opts.root, t)
        {
            return Err(format!(
                "{t}: outside the workspace ({})",
                self.host.opts.root
            ));
        }
        let outcome = match method {
            "app.open" => self.open(&params),
            "engine.execute" => match plan::command(&params) {
                Some(("open", p)) if p.get("path").is_some() => {
                    let p = p.clone();
                    self.open(&p)
                }
                Some((c, p)) if plan::READS_DATA.contains(&c) => {
                    let (c, p) = (c.to_owned(), self.with_data(p.clone())?);
                    self.handle("engine.execute", json!({"command": c, "params": p}))
                }
                _ => self.handle(method, params),
            },
            // The picture's file: CADCraft's handler leaves `path` out in the browser.
            "ui.render" => {
                let path = params
                    .get("path")
                    .and_then(Value::as_str)
                    .map(|p| self.host.opts.resolve(p));
                let mut p = params.clone();
                if let Some(o) = p.as_object_mut() {
                    o.remove("path");
                }
                let r = self.handle(method, p);
                if let (Ok(v), Some(path)) = (&r, path)
                    && let Some(png) = v.get("pngBase64").and_then(Value::as_str)
                {
                    self.calls.write(Write::new(path, b64::decode(png)?));
                }
                r
            }
            _ => self.handle(method, params),
        };
        // What CADCraft delivered during the call: where the call said (it answers once written).
        let delivered = std::mem::take(&mut *self.host.delivered.borrow_mut());
        let own = active_file_to_be(&self.app.borrow(), &self.host);
        for (i, (name, bytes)) in delivered.into_iter().enumerate() {
            let path = match &target {
                Some(t) => plan::placed(t, i, &name),
                None => plan::route(
                    &self.host.opts,
                    &name,
                    file.as_deref(),
                    self.host.last_dir.borrow().as_deref(),
                ),
            };
            *self.host.last_dir.borrow_mut() = Some(parent(&path).to_owned());
            self.calls
                .write(written(&self.host, path, bytes, own.as_deref()));
        }
        self.ctx.request_repaint();
        outcome
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "the CADCraft editor open in LoAgent".into()
    }
}

/// A `screenshot` call waiting for its frame.
struct Shot {
    id: Value,
    path: Option<String>,
    image: Receiver<Arc<egui::ColorImage>>,
}

struct Shell {
    app: Rc<RefCell<CadApp>>,
    server: cadcraft_mcp::Server,
    calls: Calls,
    link: Link,
    host: Rc<Host>,
    shots: Vec<Shot>,
}

impl Shell {
    /// Files CADCraft delivered outside an agent's call (the user's saves and exports).
    fn place_delivered(&mut self) {
        let delivered = std::mem::take(&mut *self.host.delivered.borrow_mut());
        if delivered.is_empty() {
            return;
        }
        let file = active_file(&self.app.borrow());
        let own = active_file_to_be(&self.app.borrow(), &self.host);
        let mut writes = Vec::new();
        for (name, bytes) in delivered {
            let path = plan::route(
                &self.host.opts,
                &name,
                file.as_deref(),
                self.host.last_dir.borrow().as_deref(),
            );
            writes.push(written(&self.host, path, bytes, own.as_deref()));
        }
        self.host.write_in_background(writes);
    }

    /// SAVEAS with a bare name leaves a relative file; it was written by [`plan::route`]'s rule.
    fn absolute_files(&mut self) {
        let last_dir = self.host.last_dir.borrow().clone();
        let mut app = self.app.borrow_mut();
        for st in &mut app.session.docs {
            if let Some(p) = &st.path
                && !craft_web_host::is_absolute(p)
            {
                st.path = Some(plan::absolute(&self.host.opts, p, last_dir.as_deref()));
            }
        }
    }

    fn open_requested(&mut self) {
        let opens = std::mem::take(&mut *self.host.opens.borrow_mut());
        let mut app = self.app.borrow_mut();
        for (path, name, bytes) in opens {
            if let Some(e) = CadApp::open_size_error(&name, bytes.len() as u64) {
                app.open_failed(e);
                continue;
            }
            if let Err(e) = open_in(&mut app, &self.host, path.as_deref(), &name, &bytes) {
                app.open_failed(e);
            }
        }
    }

    /// Asks for the next drawn frame for a `screenshot` call.
    fn screenshot(&mut self, ctx: &egui::Context, call: &mcp::ToolCall) {
        let (tx, image) = std::sync::mpsc::channel();
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
            egui::ScreenshotCallback::new(move |img| {
                let _ = tx.send(img);
            }),
        ));
        ctx.request_repaint();
        let path = call
            .arguments
            .get("path")
            .and_then(Value::as_str)
            .map(|p| self.host.opts.resolve(p));
        self.shots.push(Shot {
            id: call.id.clone(),
            path,
            image,
        });
    }

    /// Answers the screenshots whose frame arrived (written to their `path` first, if any).
    fn answer_shots(&mut self, ctx: &egui::Context) {
        let mut waiting = Vec::new();
        for shot in std::mem::take(&mut self.shots) {
            let image = match shot.image.try_recv() {
                Err(TryRecvError::Empty) => {
                    waiting.push(shot);
                    continue;
                }
                Ok(image) => image,
                Err(TryRecvError::Disconnected) => {
                    self.link.send(&mcp::tool_reply(
                        &shot.id,
                        "the editor dropped the screenshot",
                        true,
                    ));
                    continue;
                }
            };
            let [w, h] = image.size;
            let rgba: Vec<u8> = image
                .pixels
                .iter()
                .flat_map(|c| c.to_srgba_unmultiplied())
                .collect();
            let png = match craft_web_host::png::encode_base64(w as u32, h as u32, &rgba) {
                Ok(png) => png,
                Err(e) => {
                    self.link.send(&mcp::tool_reply(&shot.id, &e, true));
                    continue;
                }
            };
            let reply = mcp::image_reply(
                &shot.id,
                &png,
                &plan::screenshot_info(w, h, shot.path.as_deref()),
            );
            match shot.path {
                None => self.link.send(&reply),
                Some(path) => {
                    let (opts, link) = (self.host.opts.clone(), self.link.clone());
                    wasm_bindgen_futures::spawn_local(async move {
                        let written = match b64::decode(&png) {
                            Ok(bytes) => craft_web_host::write_file(&opts, &path, &bytes).await,
                            Err(e) => Err(e),
                        };
                        match written {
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
        set_current(&self.host);
        self.open_requested();
        {
            let messages = std::mem::take(&mut *self.host.messages.borrow_mut());
            let mut app = self.app.borrow_mut();
            for m in messages {
                app.set_status(m);
            }
            app.logic(ctx);
        }
        self.place_delivered();
        self.absolute_files();
        // The agent's requests, between frames, on the editor the user sees. A screenshot needs a
        // drawn frame, so it is answered once one arrives (`answer_shots`).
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
            self.screenshot(ctx, &call);
        }
        self.answer_shots(ctx);
        self.place_delivered();
        let dirty = self.app.borrow().session.docs.iter().any(|d| d.is_dirty());
        self.host.dirty.set(dirty);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Dropped files, read in the background (the browser can't read them synchronously);
        // they have no workspace file, so their saves go next to the last drawing.
        for f in std::mem::take(&mut raw.dropped_files) {
            let host = self.host.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let name = f
                    .path()
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "dropped.dxf".into());
                match f.bytes_async().await {
                    Ok(bytes) => host.opens.borrow_mut().push((None, name, bytes)),
                    Err(e) => log::error!("couldn't read dropped file {name}: {e}"),
                }
                host.repaint();
            });
        }
        self.app.borrow_mut().raw_input_hook(ctx, raw);
        cadcraft_ui_egui::cmdline::capture_tab(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        set_current(&self.host);
        self.app.borrow_mut().ui(ui);
        if !self.host.delivered.borrow().is_empty() {
            ui.ctx().request_repaint();
        }
    }
}

/// CADCraft mounted on a canvas; `index.js` wraps it for the window.
#[wasm_bindgen]
pub struct Mounted {
    runner: eframe::WebRunner,
    link: Link,
    host: Rc<Host>,
}

#[wasm_bindgen]
impl Mounted {
    /// Opens another drawing of the workspace in this editor.
    pub async fn open(&self, path: String) -> Result<(), JsValue> {
        let bytes = craft_web_host::read_file(&self.host.opts, &path)
            .await
            .map_err(js_err)?;
        let name = file_name(&path).to_owned();
        self.host.opens.borrow_mut().push((Some(path), name, bytes));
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

/// Starts CADCraft on `canvas`. `options` is the object [`Options`] describes.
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
    install_io();

    // The host's CJK face, for drawing text (TEXT, MTEXT, dimensions): CADCraft's web build has
    // none, and its font search falls back to the faces registered here (FONTFALLBACK).
    let mut fonts = Vec::new();
    for url in &opts.fonts {
        match craft_web_host::fetch_bytes(url, None).await {
            Ok(bytes) => {
                let name = if fonts.is_empty() {
                    CJK_FONT.to_owned()
                } else {
                    craft_web_host::stem(url).to_owned()
                };
                cadcraft_fonts::ttf::register(&name, bytes);
                fonts.push(name);
            }
            Err(e) => log::warn!("font {url}: {e}"),
        }
    }
    if !fonts.is_empty() {
        cadcraft_fonts::ttf::set_fallback_fonts(&fonts.join(";"));
    }

    let host = Rc::new(Host {
        opts: opts.clone(),
        ctx: RefCell::new(None),
        picker,
        delivered: RefCell::new(Vec::new()),
        opens: RefCell::new(Vec::new()),
        last_dir: RefCell::new(None),
        messages: RefCell::new(Vec::new()),
        dirty: Cell::new(false),
    });
    if let Some(path) = opts.path.clone() {
        let bytes = craft_web_host::read_file(&opts, &path)
            .await
            .map_err(js_err)?;
        let name = file_name(&path).to_owned();
        host.opens.borrow_mut().push((Some(path), name, bytes));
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
                set_current(&shell_host);
                // No Drawing1: the file LoAgent opened, else the Start tab.
                let mut app = CadApp::new(
                    Session::empty(),
                    Services {
                        pick_save: Some(Box::new(|name: &str| Some(name.to_owned()))),
                        no_file_system: true,
                        ..Services::default()
                    },
                );
                if let Some(rs) = &cc.wgpu_render_state {
                    // eframe's web runner has no stencil buffer (as CADCraft's web build).
                    app.set_wgpu(rs, None);
                }
                let pick = shell_host.clone();
                if pick.picker.available() {
                    app.services.pick_open = Some(Box::new(move || {
                        wasm_bindgen_futures::spawn_local(pick.clone().pick());
                        None
                    }));
                }
                // LoAgent's language rather than the browser's. CADCraft's web build shows Chinese
                // only with a compiled-in Chinese face (it has none), so `zh` stays English there.
                if let Some(language) = &shell_host.opts.language
                    && let Some(p) =
                        cadcraft_ui_egui::i18n::Preference::parse(&plan::language(language))
                {
                    app.ui.interface_language = p;
                    if app.language() != plan::language(language) {
                        log::info!(
                            "interface language {language}: CADCraft shows {}",
                            app.language()
                        );
                    }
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
                    server: cadcraft_mcp::Server::new(Box::new(live)),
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
