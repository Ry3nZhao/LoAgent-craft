use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use craft_web_host::calls::{Write, write_files};
use craft_web_host::mcp::{self, ToolCall};
use craft_web_host::staged::{self, Files, Prepare, Staged};
use craft_web_host::{Link, Options, Picker, extension, file_name, parent};
use filmcraft_engine::Session;
use filmcraft_ui_egui::control::{self, Outcome};
use filmcraft_ui_egui::{ControlRequest, FilmcraftApp};
use filmcraft_web::{audio, fs, webcodecs};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::plan;

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

thread_local! {
    /// Files the engine wrote (`fs::set_on_write`: saves, exports, captions), not placed yet.
    static WRITTEN: RefCell<Vec<(String, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
}

fn take_written() -> Vec<(String, Vec<u8>)> {
    WRITTEN.with(|w| std::mem::take(&mut *w.borrow_mut()))
}

/// Reads a project and the media it names (media that cannot be read stays offline).
async fn read_project(opts: &Options, path: &str, files: &mut Files) -> Result<(), String> {
    let bytes = craft_web_host::read_file(opts, path)
        .await
        .map_err(|e| format!("{path}: {e}"))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    for (stored, m) in plan::media_paths(&text, path)? {
        if files.contains_key(&m) || fs::list().iter().any(|(p, _, _)| *p == m) {
            continue;
        }
        match craft_web_host::read_file(opts, &m).await {
            Ok(b) => {
                if stored != m {
                    files.insert(stored, b.clone());
                }
                files.insert(m, b);
            }
            Err(e) => log::warn!("{m}: {e}"),
        }
    }
    files.insert(path.to_owned(), bytes);
    Ok(())
}

/// What a file picked in the window is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    Project,
    Media,
}

/// What the editor's hooks, the agent's calls and the frame share.
struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    picker: Picker,
    /// Files read for the editor (put in the file table at the next frame), and what to do with
    /// them: open a project, import media.
    reads: RefCell<Vec<(Pick, String, Files)>>,
    messages: RefCell<Vec<String>>,
    dirty: Cell<bool>,
}

impl Host {
    fn repaint(&self) {
        if let Some(ctx) = self.ctx.borrow().as_ref() {
            ctx.request_repaint();
        }
    }

    /// Asks the window for files and reads them for the editor.
    async fn pick(self: Rc<Self>, what: Pick, exts: Vec<String>) {
        let exts: Vec<&str> = exts.iter().map(String::as_str).collect();
        let purpose = if what == Pick::Project {
            "open"
        } else {
            "import"
        };
        let Some(path) = self.picker.pick(purpose, &exts).await else {
            return;
        };
        let mut files = Files::new();
        let read = match what {
            Pick::Project => read_project(&self.opts, &path, &mut files).await,
            Pick::Media => craft_web_host::read_file(&self.opts, &path)
                .await
                .map(|b| {
                    files.insert(path.clone(), b);
                })
                .map_err(|e| format!("{path}: {e}")),
        };
        match read {
            Ok(()) => self.reads.borrow_mut().push((what, path, files)),
            Err(e) => self
                .messages
                .borrow_mut()
                .push(format!("Could not open {e}")),
        }
        self.repaint();
    }

    /// Writes what the engine wrote; the outcome shows as a status message.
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

/// Puts files read through loagentd in the browser's file table at their workspace paths, where
/// the engine reads them (in memory).
fn put_all(files: Files) {
    for (path, bytes) in files {
        if !path.starts_with('\u{0}') {
            fs::put(&path, bytes);
        }
    }
}

/// The written files, placed in the workspace; a save of the project's own file (Save, Save As)
/// tells the window, once written, that it is the project's file.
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

/// A screenshot or an export waiting: the call's id and what it waits for.
enum Waiting {
    /// The app's answer to `ui.screenshot`, and the longest side the agent asked for.
    Shot(Receiver<Value>, u32),
    /// An export job (`file.exportMedia` with `wait: true`).
    Job(u64),
}

struct Shell {
    app: FilmcraftApp,
    audio: Option<audio::Handle>,
    host: Rc<Host>,
    staged: Staged,
    control: Sender<ControlRequest>,
    waiting: Vec<(Value, Waiting)>,
}

impl Shell {
    fn project(&self) -> Option<String> {
        self.app
            .session
            .path
            .clone()
            .filter(|p| craft_web_host::is_absolute(p))
    }

    fn run(&mut self, ctx: &egui::Context, id: &str, params: Value) -> Result<Value, String> {
        if let Some(p) = plan::outside_root(&params, &self.host.opts) {
            return Err(format!(
                "{p}: outside the workspace ({})",
                self.host.opts.root
            ));
        }
        let params = plan::absolute_params(params, &self.host.opts);
        // Through the control handler, as the desktop bridge runs commands.
        let (request, _reply) =
            ControlRequest::new("engine.execute", json!({"command": id, "params": params}));
        let r = match control::handle(&mut self.app, ctx, &request) {
            Outcome::Done(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => {
                Ok(v.get("result").cloned().unwrap_or(Value::Null))
            }
            Outcome::Done(v) => Err(v
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_owned()),
            _ => self
                .app
                .session
                .execute(id, params)
                .map_err(|e| e.to_string()),
        };
        if id == "file.open" && r.is_ok() {
            opened(&self.host, &self.app.session);
        }
        r
    }

    /// One tool call of the headless server's set, on the open editor; `None` when the answer
    /// comes later (screenshots, exports that wait).
    fn tool(&mut self, ctx: &egui::Context, call: &ToolCall) -> Option<String> {
        let a = &call.arguments;
        let id = &call.id;
        let wrap = |r: Result<Value, String>| match r {
            Ok(v) => plan::ok_json(id, &v),
            Err(e) => mcp::tool_reply(id, &e, true),
        };
        put_all(self.staged.take_files());
        Some(match call.name.as_str() {
            "command_list" => {
                let r = self.run(ctx, "command.list", json!({}));
                wrap(r.map(|v| {
                    plan::filter_commands(
                        &v,
                        a.get("filter").and_then(Value::as_str),
                        a.get("enabled_only").and_then(Value::as_bool) == Some(true),
                    )
                }))
            }
            "command_run" => {
                let Some(cmd) = a.get("id").and_then(Value::as_str) else {
                    return Some(mcp::tool_reply(id, "`id` required", true));
                };
                let mut p = a
                    .get("params")
                    .cloned()
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({}));
                if plan::waits(cmd, &p) {
                    p["wait"] = json!(false);
                    match self.run(ctx, cmd, p) {
                        Ok(v) => match v.get("job").and_then(Value::as_u64) {
                            Some(job) => {
                                self.waiting.push((id.clone(), Waiting::Job(job)));
                                return None;
                            }
                            None => wrap(Err(format!("{cmd} started no job: {v}"))),
                        },
                        Err(e) => wrap(Err(e)),
                    }
                } else {
                    wrap(self.run(ctx, cmd, p))
                }
            }
            "command_batch" => {
                let stop = a
                    .get("stop_on_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let (mut completed, mut failed, mut results) = (0u32, 0u32, Vec::new());
                for st in a
                    .get("steps")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                {
                    let Some(cmd) = st.get("id").and_then(Value::as_str) else {
                        continue;
                    };
                    let p = st
                        .get("params")
                        .cloned()
                        .filter(Value::is_object)
                        .unwrap_or_else(|| json!({}));
                    match self.run(ctx, cmd, p) {
                        Ok(v) => {
                            completed += 1;
                            results.push(json!({"ok": true, "result": v}));
                        }
                        Err(e) => {
                            failed += 1;
                            results.push(json!({"ok": false, "error": e}));
                            if stop {
                                break;
                            }
                        }
                    }
                }
                let v = json!({"completed": completed, "failed": failed, "results": results});
                if failed > 0 {
                    mcp::tool_reply(id, &v.to_string(), true)
                } else {
                    plan::ok_json(id, &v)
                }
            }
            "doc_inspect" => {
                let r = self.run(ctx, "project.inspect", json!({})).map(|project| {
                    let sequence = project
                        .get("activeSequence")
                        .and_then(Value::as_u64)
                        .and_then(|s| self.run(ctx, "sequence.inspect", json!({"item": s})).ok());
                    json!({"project": project, "sequence": sequence})
                });
                wrap(r)
            }
            "project_inspect" => wrap(self.run(ctx, "project.inspect", json!({}))),
            "sequence_inspect" => wrap(self.run(ctx, "sequence.inspect", json!({}))),
            "media_import" => wrap(self.run(ctx, "file.import", plan::media_import_params(a))),
            "render_frame" | "render_preview" => {
                let max = a.get("max_side").and_then(Value::as_u64).unwrap_or(960) as u32;
                let s = &self.app.session;
                let t = a
                    .get("seconds")
                    .and_then(Value::as_f64)
                    .map_or_else(|| s.playhead(), filmcraft_time::Tick::from_seconds_f64);
                let r = (|| -> Result<Vec<u8>, String> {
                    let (w, h) = s
                        .active_sequence()
                        .map(|q| (q.settings.width, q.settings.height))
                        .ok_or("no sequence")?;
                    let img = s
                        .try_render_program_at(plan::render_scale(max, w, h), t)
                        .map_err(|e| e.to_string())?;
                    png(img.w as u32, img.h as u32, img.over_black_rgba8(), max)
                })();
                match r {
                    Ok(png) => plan::png_reply(
                        id,
                        &filmcraft_ui_egui::control::base64(&png),
                        "rendered frame",
                    ),
                    Err(e) => mcp::tool_reply(id, &e, true),
                }
            }
            "ui_screenshot" => {
                let max = a.get("max_side").and_then(Value::as_u64).unwrap_or(1600) as u32;
                let (request, answer) =
                    ControlRequest::new("ui.screenshot", json!({"panel": a.get("panel")}));
                if self.control.send(request).is_err() {
                    return Some(mcp::tool_reply(
                        id,
                        "the editor is not taking requests",
                        true,
                    ));
                }
                self.waiting.push((id.clone(), Waiting::Shot(answer, max)));
                return None;
            }
            other => mcp::tool_reply(
                id,
                &format!("`{other}` is not available in FilmCraft's editor in LoAgent"),
                true,
            ),
        })
    }

    /// Answers the screenshots taken and the exports finished.
    fn answer_waiting(&mut self, ctx: &egui::Context) {
        let waiting = std::mem::take(&mut self.waiting);
        for (id, w) in waiting {
            match w {
                Waiting::Shot(answer, max) => match answer.try_recv() {
                    Err(TryRecvError::Empty) => self.waiting.push((id, Waiting::Shot(answer, max))),
                    Err(TryRecvError::Disconnected) => self.staged.send(&mcp::tool_reply(
                        &id,
                        "the editor dropped the screenshot",
                        true,
                    )),
                    Ok(v) => self.staged.send(&shot_reply(&id, &v, max)),
                },
                Waiting::Job(job) => {
                    let jobs = self
                        .app
                        .session
                        .execute("jobs.list", json!({}))
                        .unwrap_or(Value::Null);
                    match plan::finished_job(&jobs, job) {
                        None => self.waiting.push((id, Waiting::Job(job))),
                        Some(result) => {
                            let reply = match result {
                                Ok(v) => plan::ok_json(&id, &v),
                                Err(e) => mcp::tool_reply(&id, &e, true),
                            };
                            // The file the job wrote, then the answer.
                            let writes = placed(&self.host, self.project().as_deref());
                            let (staged, opts) = (self.staged.clone(), self.host.opts.clone());
                            wasm_bindgen_futures::spawn_local(async move {
                                match write_files(&opts, writes).await {
                                    Ok(_) => staged.send(&reply),
                                    Err(e) => staged.send(&mcp::into_tool_error(&reply, &e)),
                                }
                            });
                        }
                    }
                }
            }
        }
        if !self.waiting.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Files the window's picker read: projects open, media imports.
    fn take_reads(&mut self) {
        let reads = std::mem::take(&mut *self.host.reads.borrow_mut());
        for (what, path, files) in reads {
            put_all(files);
            let r = match what {
                Pick::Project => {
                    let r = self.app.session.execute("file.open", json!({"path": path}));
                    if r.is_ok() {
                        opened(&self.host, &self.app.session);
                    }
                    r
                }
                Pick::Media => self.app.session.execute(
                    "file.import",
                    json!({"paths": [path], "bin": self.app.import_bin().0}),
                ),
            };
            if let Err(e) = r {
                self.app.status(format!("{path}: {e}"));
            }
        }
    }
}

/// RGBA8 as PNG, its longest side at most `max_side` (0: as it is).
fn png(w: u32, h: u32, rgba: Vec<u8>, max_side: u32) -> Result<Vec<u8>, String> {
    let mut img = image::RgbaImage::from_raw(w, h, rgba).ok_or("bad image")?;
    if max_side > 0 && w.max(h) > max_side {
        let s = max_side as f32 / w.max(h) as f32;
        img = image::imageops::resize(
            &img,
            ((w as f32 * s) as u32).max(1),
            ((h as f32 * s) as u32).max(1),
            image::imageops::FilterType::Triangle,
        );
    }
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// `ui_screenshot`'s answer from the app's `ui.screenshot` reply, scaled to `max`.
fn shot_reply(id: &Value, v: &Value, max: u32) -> String {
    if v.get("ok").and_then(Value::as_bool) != Some(true) {
        return mcp::tool_reply(
            id,
            v.get("error")
                .and_then(Value::as_str)
                .unwrap_or("screenshot failed"),
            true,
        );
    }
    let r = &v["result"];
    let Some(b64) = r.get("pngBase64").and_then(Value::as_str) else {
        return mcp::tool_reply(id, "the editor sent no picture", true);
    };
    let scaled = base64_decode(b64)
        .and_then(|b| image::load_from_memory(&b).ok())
        .map(|img| img.to_rgba8())
        .and_then(|rgba| {
            let (w, h) = rgba.dimensions();
            png(w, h, rgba.into_raw(), max).ok()
        });
    let b64 = scaled.map_or_else(
        || b64.to_owned(),
        |p| filmcraft_ui_egui::control::base64(&p),
    );
    plan::png_reply(id, &b64, "screenshot of the live FilmCraft window")
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let bytes: Vec<u8> = s.bytes().filter(|c| *c != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        for i in 0..chunk.len().saturating_sub(1) {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

impl eframe::App for Shell {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Files dropped on the editor (only the canvas takes drops: the window's own drop
        // handlers are not installed): projects open, media imports, from the file table.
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
                        let path = format!("/dropped/{name}");
                        let what = if extension(&name) == plan::PROJECT {
                            Pick::Project
                        } else {
                            Pick::Media
                        };
                        host.reads.borrow_mut().push((
                            what,
                            path.clone(),
                            Files::from([(path, bytes)]),
                        ));
                        host.repaint();
                    }
                    Err(e) => log::error!("couldn't read dropped file {name}: {e}"),
                }
            });
        }
        self.app.raw_input_hook(ctx, raw);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.take_reads();
        for m in std::mem::take(&mut *self.host.messages.borrow_mut()) {
            self.app.status(m);
        }
        self.app.logic_inner(ctx);
        // Exports advance between frames (no threads), as in FilmCraft's web build.
        if self
            .app
            .session
            .pump_jobs(std::time::Duration::from_millis(30))
        {
            ctx.request_repaint();
        }
        if let Some(a) = &self.audio {
            a.pump();
        }
        self.app.finish_ime_reset_logic(ctx);
        // Written outside the agent's calls (the user's saves and exports) go to the workspace;
        // a waiting export's file goes with its answer.
        if !self
            .waiting
            .iter()
            .any(|(_, w)| matches!(w, Waiting::Job(_)))
        {
            let writes = placed(&self.host, self.project().as_deref());
            self.host.write_in_background(writes);
        }
        // The agent's requests, between frames, on the editor the user sees.
        let host = self.host.clone();
        let staged = self.staged.clone();
        let ctx2 = ctx.clone();
        staged.pump(
            |call| {
                let r = plan::reads(call, &host.opts);
                if r.projects.is_empty() && r.files.is_empty() {
                    return None;
                }
                let opts = host.opts.clone();
                Some(Box::pin(async move {
                    let mut files = Files::new();
                    for p in &r.projects {
                        read_project(&opts, p, &mut files).await?;
                    }
                    let more = staged::read_all(opts.clone(), r.files).await?;
                    files.extend(more);
                    Ok(files)
                }) as Prepare)
            },
            |line| {
                let Some(call) = mcp::tool_call(line) else {
                    return answer_protocol(line);
                };
                let reply = self.tool(&ctx2, &call);
                // What the call wrote (saves, exports that do not wait) goes with its answer.
                let project = self.project();
                for w in placed(&self.host, project.as_deref()) {
                    self.staged.write(w);
                }
                ctx2.request_repaint();
                reply
            },
        );
        self.answer_waiting(ctx);
        self.host.dirty.set(self.app.session.is_dirty());
        // Last in the logic pass, as FilmCraft's web build: the craft runtime's close path.
        filmcraft_ui_egui::framework::close_path(ctx, &mut self.app);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut self.app, ui, frame);
    }
}

/// The MCP requests other than tool calls: the handshake and pings (loagentd only calls tools).
fn answer_protocol(line: &str) -> Option<String> {
    let msg: Value = serde_json::from_str(line).ok()?;
    let id = msg.get("id")?.clone();
    let result = match msg.get("method").and_then(Value::as_str).unwrap_or("") {
        "initialize" => json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "filmcraft (LoAgent editor)", "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": []}),
        other => {
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not found: {other}")}}).to_string());
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())
}

/// FilmCraft mounted on a canvas; `index.js` wraps it for the window.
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
        let mut files = Files::new();
        read_project(&self.host.opts, &path, &mut files)
            .await
            .map_err(js_err)?;
        self.host
            .reads
            .borrow_mut()
            .push((Pick::Project, path, files));
        self.host.repaint();
        Ok(())
    }

    /// The window brought this editor to the front: the agent's calls come here.
    pub fn focus(&self) {
        self.link.focus();
    }

    /// Whether there are unsaved changes.
    pub fn dirty(&self) -> bool {
        self.host.dirty.get()
    }

    /// Stops the editor (and its sound) and disconnects from loagentd.
    pub fn destroy(&self) {
        self.link.close();
        self.runner.destroy();
    }
}

/// Starts FilmCraft on `canvas`. `options` is the object [`Options`] describes.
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
    webcodecs::probe().await;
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
                // The craft runtime without window services, as FilmCraft's web build.
                filmcraft_ui_egui::framework::install_headless(&cc.egui_ctx);
                filmcraft_ui_egui::install_ime_reset_callbacks(&cc.egui_ctx);
                filmcraft_web::set_context(cc.egui_ctx.clone());
                *shell_host.ctx.borrow_mut() = Some(cc.egui_ctx.clone());
                let ctx = cc.egui_ctx.clone();
                fs::set_on_data(move || ctx.request_repaint());
                // What the engine writes goes to the workspace (not the browser's downloads).
                fs::set_on_write(|path, data| {
                    WRITTEN.with(|w| w.borrow_mut().push((path.to_owned(), data.to_vec())))
                });
                webcodecs::install();
                let mut session = Session::new(Arc::new(fs::WebServices));
                // LoAgent's language rather than the browser's (the web build keeps no prefs).
                if let Some(language) = &shell_host.opts.language {
                    session.prefs.general.interface_language = interface_language(language).into();
                }
                // No demo project, no recovered snapshot: the file LoAgent opened, else empty.
                if let Some(path) = shell_host.opts.path.clone() {
                    put_all(std::mem::take(&mut first));
                    match session.execute("file.open", json!({"path": path})) {
                        Ok(_) => opened(&shell_host, &session),
                        Err(e) => log::error!("{path}: {e}"),
                    }
                }
                let mut app = FilmcraftApp::new(session);
                hooks(&mut app, &shell_host);
                app.hooks.system_languages = Some(Box::new(|| {
                    web_sys::window()
                        .map(|w| {
                            w.navigator()
                                .languages()
                                .iter()
                                .filter_map(|v| v.as_string())
                                .collect()
                        })
                        .unwrap_or_default()
                }));
                let (control, requests) = std::sync::mpsc::channel();
                app = app.with_control(requests);
                let backend = cc
                    .wgpu_render_state
                    .as_ref()
                    .map(|rs| rs.adapter.get_info().backend);
                // The GPU compositor needs float render targets: WebGPU only, as FilmCraft's web build.
                if let Some(rs) = cc.wgpu_render_state.clone()
                    && backend == Some(eframe::wgpu::Backend::BrowserWebGpu)
                {
                    app.set_wgpu(rs);
                }
                let audio = audio::Handle::new();
                if let Some(a) = &audio {
                    app.audio = Some(Box::new(a.clone()));
                }
                Ok(Box::new(Shell {
                    app,
                    audio,
                    host: shell_host,
                    staged: shell_staged,
                    control,
                    waiting: Vec::new(),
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

/// FilmCraft's `general.interfaceLanguage` for LoAgent's language: its catalog when it can show
/// it, else English. FilmCraft refuses Chinese without a Chinese face, and its web build embeds
/// none (only BIZ UDPGothic), so `zh-hans` stays English there until upstream ships one.
fn interface_language(language: &str) -> &'static str {
    use filmcraft_ui_egui::i18n::{self, Language};
    match Language::from_locales(&[language.to_owned()]) {
        Language::ZhCn if !i18n::chinese_font_available() => Language::En.code(),
        l => l.code(),
    }
}

/// The editor's file dialogs: LoAgent's picker for opening and importing; saving writes into the
/// workspace (next to the project, or in the root) without a dialog, which the window has none of.
fn hooks(app: &mut FilmcraftApp, host: &Rc<Host>) {
    let h = host.clone();
    app.hooks.pick_files = Some(Box::new(move |exts: &[&str]| {
        if h.picker.available() {
            let exts = exts.iter().map(|e| (*e).to_owned()).collect();
            wasm_bindgen_futures::spawn_local(h.clone().pick(Pick::Media, exts));
        }
        Vec::new()
    }));
    let h = host.clone();
    app.hooks.pick_open_project = Some(Box::new(move || {
        if h.picker.available() {
            wasm_bindgen_futures::spawn_local(
                h.clone()
                    .pick(Pick::Project, vec![plan::PROJECT.to_owned()]),
            );
        }
        None
    }));
    let root = host.opts.root.clone();
    app.hooks.pick_save = Some(Box::new(move |name: &str| {
        Some(format!(
            "{}/{}",
            root.trim_end_matches('/'),
            file_name(name)
        ))
    }));
    let root = host.opts.root.clone();
    app.hooks.pick_save_as = Some(Box::new(
        move |_filter: &str, _exts: &[&str], name: &str| {
            let dir = if craft_web_host::is_absolute(name) {
                parent(name).to_owned()
            } else {
                root.clone()
            };
            Some(format!("{}/{}", dir.trim_end_matches('/'), file_name(name)))
        },
    ));
}
