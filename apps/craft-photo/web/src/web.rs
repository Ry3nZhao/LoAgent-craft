use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use craft_web_host::calls::{Write, write_files};
use craft_web_host::mcp::{self, editor};
use craft_web_host::{Link, Options, Picker, file_name, parent};
use photocraft_doc::Document;
use photocraft_engine::Session;
use photocraft_ui_egui::served_fonts;
use photocraft_ui_egui::theme::ThemeKind;
use photocraft_ui_egui::{FileDialogAnswer, FileDialogRequest, PhotocraftApp, Services};
use serde_json::Value;
use wasm_bindgen::prelude::*;

use crate::plan;

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// PhotoCraft's inbox of files to open, by name.
type Inbox = Arc<Mutex<Vec<(String, Vec<u8>)>>>;
/// PhotoCraft's inbox of files to place, by name, on the document they were dropped on.
type PlaceInbox = photocraft_ui_egui::PlaceInbox;

/// The images File › Open picks from, as PhotoCraft's web build offers them.
const OPENS: &[&str] = &[
    "psd", "psb", "png", "jpg", "jpeg", "gif", "webp", "tif", "tiff", "bmp", "heic", "heif",
    "avif", "svg", "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "pcraft", "exr", "hdr",
    "tga", "ico",
];

/// What the editor's services and the frame share.
struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    picker: Picker,
    /// Workspace files picked or asked to open, until their documents show up: then they are
    /// their files, so Save writes back to them.
    pending: RefCell<Vec<String>>,
    /// Workspace images to open: (path, bytes).
    opens: RefCell<Vec<(String, Vec<u8>)>>,
    last_dir: RefCell<Option<String>>,
    /// The host's fonts, installed into PhotoCraft's served fonts at the first frame.
    fonts: RefCell<Vec<(String, Vec<u8>)>>,
    dirty: Cell<bool>,
    /// The connection back to loagentd: the backend keeps this editor in step with its tools.
    link: RefCell<Option<Link>>,
    /// The backend's `editor.flush` requests waiting for their file's write: path → ids.
    flushing: RefCell<HashMap<String, Vec<Value>>>,
    /// Files written since the last frame: one that is the shown document's file (Save, Save As)
    /// is told to the window ([`Shell::note_files`]).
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
}

fn services(host: &Rc<Host>, inbox: &Inbox, place_inbox: &PlaceInbox) -> Services {
    let (dialogs, writer) = (host.clone(), host.clone());
    let prefs = plan::prefs(host.opts.language.as_deref());
    Services {
        import: Some(Box::new(
            |name: &str, bytes: &[u8], opts: &photocraft_io::ImportOptions| {
                photocraft_io::import_with_options(name, bytes, opts)
                    .map(|r| (r.document, r.warnings))
                    .map_err(|e| e.to_string())
            },
        )),
        export: Some(Box::new(
            |doc: &Document, path: &str, settings: &photocraft_ui_egui::ExportSettings| {
                photocraft_io::export(doc, path, &settings.io_options())
                    .map(|r| (r.bytes, r.warnings))
                    .map_err(|e| e.to_string())
            },
        )),
        file_dialog: Some(Box::new(move |request, _parent, reply| match request {
            // The window's picker, in the workspace; PhotoCraft gets the file's contents and the
            // host notes the file, which becomes the document's.
            FileDialogRequest::Open { extensions, .. } => {
                let host = dialogs.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let exts: Vec<String> =
                        extensions.unwrap_or_else(|| OPENS.iter().map(|e| e.to_string()).collect());
                    let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
                    let answer = match host.picker.pick("open", &refs).await {
                        None => None,
                        Some(path) => match craft_web_host::read_file(&host.opts, &path).await {
                            Ok(bytes) => {
                                host.pending.borrow_mut().push(path.clone());
                                Some(FileDialogAnswer::Contents(
                                    file_name(&path).to_owned(),
                                    bytes,
                                ))
                            }
                            Err(e) => Some(FileDialogAnswer::Unavailable(format!("{path}: {e}"))),
                        },
                    };
                    reply.send(answer);
                    host.repaint();
                });
            }
            FileDialogRequest::Folder { .. } => reply.send(None),
            // No save dialog yet (LoAgent has none): the suggested name, next to the last image.
            FileDialogRequest::Save { suggested } => {
                let last_dir = dialogs.last_dir.borrow().clone();
                reply.send(Some(FileDialogAnswer::SaveTo(plan::save_path(
                    &dialogs.opts.root,
                    &suggested,
                    last_dir.as_deref(),
                ))));
            }
        })),
        // Saves and exports, to the workspace through loagentd. PhotoCraft marks the document saved
        // once this returns; the write finishes in the background.
        write: Some(Box::new(move |path: &str, bytes: &[u8]| {
            let last_dir = writer.last_dir.borrow().clone();
            let path = plan::save_path(&writer.opts.root, path, last_dir.as_deref());
            if !plan::inside(&writer.opts.root, &path) {
                return Err(format!(
                    "{path}: outside the workspace ({})",
                    writer.opts.root
                ));
            }
            *writer.last_dir.borrow_mut() = Some(parent(&path).to_owned());
            let host = writer.clone();
            let write = Write::new(path.clone(), bytes.to_vec());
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
                match written {
                    Ok(done) => {
                        log::info!("saved {}", done.join(", "));
                        host.written.borrow_mut().push(path);
                        host.repaint();
                    }
                    Err(e) => log::error!("could not save {e}"),
                }
            });
            Ok(())
        })),
        write_unconfirmed: false,
        encode_png: Some(Box::new(|w, h, rgba| {
            let img = photocraft_codecs::Image::from_u8(
                w,
                h,
                photocraft_codecs::ChannelLayout::Rgba,
                rgba.to_vec(),
            )
            .map_err(|e| e.to_string())?;
            photocraft_codecs::encode(
                &img,
                photocraft_codecs::Format::Png,
                &photocraft_codecs::EncodeOptions::default(),
            )
            .map_err(|e| e.to_string())
        })),
        inbox: Some(inbox.clone()),
        place_inbox: Some(place_inbox.clone()),
        // LoAgent's language; the preferences are not kept (the window's storage is LoAgent's).
        load_prefs: Some(Box::new(move || prefs.clone())),
        save_prefs: Some(Box::new(|_: &str| Ok(()))),
        ..Default::default()
    }
}

struct Shell {
    app: PhotocraftApp,
    host: Rc<Host>,
    inbox: Inbox,
    place_inbox: PlaceInbox,
    /// How many documents were open after the last frame: a new one is the file picked or asked
    /// to open.
    documents: usize,
    /// Frames run so far: the host's fonts go in after the first (egui has no font table before
    /// its first pass, and adding a UI face then panics).
    frames: u64,
}

impl Shell {
    fn open_requested(&mut self) {
        for (path, bytes) in std::mem::take(&mut *self.host.opens.borrow_mut()) {
            self.host.pending.borrow_mut().push(path.clone());
            self.inbox
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((file_name(&path).to_owned(), bytes));
        }
    }

    /// A document that showed up for a file picked or asked to open: that file is its file. The
    /// window is told the shown document's file when it opens or is written.
    fn note_files(&mut self) {
        let written = std::mem::take(&mut *self.host.written.borrow_mut());
        if let Some(path) = self.app.session.active().and_then(|d| d.path.as_ref())
            && written.contains(path)
        {
            self.host.picker.opened(path);
        }
        let count = self.app.session.documents().len();
        if count > self.documents {
            let next = {
                let mut pending = self.host.pending.borrow_mut();
                (!pending.is_empty()).then(|| pending.remove(0))
            };
            if let Some(path) = next
                && let Some(d) = self.app.session.active_mut()
                && d.path.is_none()
            {
                *self.host.last_dir.borrow_mut() = Some(parent(&path).to_owned());
                self.host.picker.opened(&path);
                d.path = Some(path);
            }
        }
        self.documents = count;
    }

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

    /// Closes document `i` and opens `path` again from disk.
    fn reopen(&mut self, i: usize, path: &str) {
        self.app.session.close(i);
        self.documents = self.app.session.documents().len();
        self.host
            .reopened
            .borrow_mut()
            .insert(path.to_owned(), js_sys::Date::now());
        let (host, path) = (self.host.clone(), path.to_owned());
        wasm_bindgen_futures::spawn_local(async move {
            match craft_web_host::read_file(&host.opts, &path).await {
                Ok(bytes) => host.opens.borrow_mut().push((path, bytes)),
                Err(e) => log::error!("could not open {path} again: {e}"),
            }
            host.repaint();
        });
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
            if changed.contains(&path) && !dirty && !recent {
                self.reopen(i, &path);
            }
        }
    }

    /// The backend's requests (`loagent/ui.request`): keeping this editor in step with the
    /// tools it runs on the files (`loagent_app_sdk::bridge`).
    fn answer(&mut self, link: &Link, line: &str) {
        if let Some(reply) = mcp::interface_only_reply(line, "craft-photo-ui") {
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
                    // PhotoCraft's own Save of that document; answered once it is written.
                    self.host
                        .flushing
                        .borrow_mut()
                        .entry(path.clone())
                        .or_default()
                        .push(call.id.clone());
                    let active = self.app.session.active_index();
                    let _ = self.app.session.set_active(i);
                    let saved = self.app.run("file.save", serde_json::json!({}));
                    if let Some(a) = active {
                        let _ = self.app.session.set_active(a);
                    }
                    if let Err(e) = saved {
                        self.host.flushing.borrow_mut().remove(&path);
                        link.send(&mcp::error_reply(&call.id, -32000, &e));
                    }
                }
                _ => link.send(&ok(serde_json::json!({"saved": false}))),
            },
            editor::RELOAD => match doc {
                Some((i, path, false)) => {
                    self.reopen(i, &path);
                    link.send(&ok(serde_json::json!({"reloaded": true})));
                }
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

    fn serve_fonts(&mut self, ctx: &egui::Context) {
        let _ = served_fonts::take_requests();
        let delivered = std::mem::take(&mut *self.host.fonts.borrow_mut());
        served_fonts::install(&mut self.app, ctx, delivered);
    }
}

impl eframe::App for Shell {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        photocraft_ui_egui::touch_twins::drop_twins(ctx, raw_input);
        eframe::App::raw_input_hook(&mut self.app, ctx, raw_input);
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Dropped files: on the canvas placed as layers, elsewhere opened (as PhotoCraft's web build).
        let dropped = ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files));
        if !dropped.is_empty() {
            let names: Vec<String> = dropped
                .iter()
                .map(|f| {
                    f.path()
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "dropped".into())
                })
                .collect();
            let places = self.app.dropped_on_canvas(ctx, &names);
            // Placed on the document they were dropped on.
            let target = self.app.session.active().map(|d| d.doc.id);
            let files: Vec<_> = dropped.into_iter().zip(names).zip(places).collect();
            let (inbox, place_inbox, ctx) =
                (self.inbox.clone(), self.place_inbox.clone(), ctx.clone());
            wasm_bindgen_futures::spawn_local(async move {
                for ((f, name), place) in files {
                    match f.bytes_async().await {
                        Ok(bytes) => {
                            if !place {
                                inbox
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .push((name, bytes));
                            } else if let Some(doc) = target {
                                let mut queued =
                                    place_inbox.lock().unwrap_or_else(|e| e.into_inner());
                                let held = queued
                                    .iter()
                                    .fold(0usize, |sum, (_, _, b)| sum.saturating_add(b.len()));
                                // Bounded like PhotoCraft's own drop queue.
                                if photocraft_ui_egui::file_open::place_inbox_takes(
                                    queued.len(),
                                    held,
                                    bytes.len(),
                                ) {
                                    queued.push((doc, name, bytes));
                                } else {
                                    log::warn!(
                                        "dropped file {name} wasn't placed: too many dropped files are waiting"
                                    );
                                }
                            }
                            ctx.request_repaint();
                        }
                        Err(e) => log::error!("couldn't read dropped file {name}: {e}"),
                    }
                }
            });
        }
        self.open_requested();
        if self.frames > 0 {
            self.serve_fonts(ctx);
        }
        self.frames += 1;
        self.app.logic_frame(ctx, frame);
        self.note_files();
        self.app.finish_type_reset_logic(ctx);
        self.host.dirty.set(self.app.has_unsaved_work());
        self.follow_changes();
        let link = self.host.link.borrow().clone();
        if let Some(link) = link {
            for line in link.take() {
                self.answer(&link, &line);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui_frame(ui, frame);
        self.app.finish_type_reset_pass(ui.ctx());
    }
}

/// PhotoCraft mounted on a canvas; `index.js` wraps it for the window.
#[wasm_bindgen]
pub struct Mounted {
    runner: eframe::WebRunner,
    host: Rc<Host>,
}

#[wasm_bindgen]
impl Mounted {
    /// Opens another image of the workspace in this editor.
    pub async fn open(&self, path: String) -> Result<(), JsValue> {
        let bytes = craft_web_host::read_file(&self.host.opts, &path)
            .await
            .map_err(js_err)?;
        self.host.opens.borrow_mut().push((path, bytes));
        self.host.repaint();
        Ok(())
    }

    /// The window brought this editor to the front. PhotoCraft's interface takes no agent calls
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

/// Starts PhotoCraft on `canvas`. `options` is the object [`Options`] describes.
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

    // The host's CJK face, as one of PhotoCraft's served fonts (its web build fetches them from
    // the page's own site, which LoAgent's window is not): the Simplified Chinese fallback.
    let mut fonts = Vec::new();
    for url in &opts.fonts {
        match craft_web_host::fetch_bytes(url, None).await {
            Ok(bytes) => fonts.push((plan::CJK_FAMILY.to_owned(), bytes)),
            Err(e) => log::warn!("font {url}: {e}"),
        }
    }
    if !fonts.is_empty() {
        served_fonts::add_fonts(&[photocraft_text::served::ServedFont {
            family: plan::CJK_FAMILY.into(),
            file: "fonts/NotoSansCJKsc-Regular.otf".into(),
            scripts: vec!["Hans".into()],
            integrity: None,
        }]);
    }

    let host = Rc::new(Host {
        opts: opts.clone(),
        ctx: RefCell::new(None),
        picker,
        pending: RefCell::new(Vec::new()),
        opens: RefCell::new(Vec::new()),
        last_dir: RefCell::new(None),
        fonts: RefCell::new(fonts),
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

    let mut web_options = eframe::WebOptions::default();
    photocraft_ui_egui::gpu_canvas::use_adapter_limits(&mut web_options.wgpu_options.wgpu_setup);
    let runner = eframe::WebRunner::new();
    let shell_host = host.clone();
    runner
        .start(
            canvas,
            web_options,
            Box::new(move |cc| {
                *shell_host.ctx.borrow_mut() = Some(cc.egui_ctx.clone());
                PhotocraftApp::install_type_reset_hooks(&cc.egui_ctx);
                PhotocraftApp::setup_context(&cc.egui_ctx, ThemeKind::Pro);
                let (inbox, place_inbox) = (Inbox::default(), PlaceInbox::default());
                let mut app =
                    PhotocraftApp::new(Session::new(), services(&shell_host, &inbox, &place_inbox));
                app.set_theme(&cc.egui_ctx, ThemeKind::Pro);
                if let Some(rs) = &cc.wgpu_render_state {
                    app.set_wgpu(rs.clone());
                }
                Ok(Box::new(Shell {
                    app,
                    host: shell_host,
                    inbox,
                    place_inbox,
                    documents: 0,
                    frames: 0,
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
