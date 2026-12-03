use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use craft_web_host::calls::{Write, write_files};
use craft_web_host::mcp::{self, ToolCall};
use craft_web_host::staged::{self, Files, Prepare, Staged};
use craft_web_host::{Link, Options, Picker, extension, file_name, parent, stem};
use serde_json::{Value, json};
use soundcraft_engine::{Engine, cmd, io};
use soundcraft_ui_egui::dialogs::Dialog;
use soundcraft_ui_egui::localization;
use soundcraft_ui_egui::localized_format;
use soundcraft_ui_egui::sampler_window::SampleRead;
use soundcraft_ui_egui::{ControlRequest, Services, SoundApp};
use wasm_bindgen::prelude::*;

use crate::plan::{self, Need};

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

thread_local! {
    /// Files the engine handed over (its delivery hook: saves and exports in the browser), not
    /// placed yet.
    static DELIVERED: RefCell<Vec<(String, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
}

/// The engine's delivery hook (`io::set_deliver`): it only takes a function, so the files wait
/// here for the shell, which places them right after the call or frame that made them.
fn deliver(name: &str, bytes: &[u8]) -> Result<(), String> {
    DELIVERED.with(|d| d.borrow_mut().push((name.to_owned(), bytes.to_vec())));
    Ok(())
}

fn take_delivered() -> Vec<(String, Vec<u8>)> {
    DELIVERED.with(|d| std::mem::take(&mut *d.borrow_mut()))
}

/// What a file read for the editor is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Session,
    Audio,
    Midi,
}

impl Purpose {
    /// The command whose path prompt the window's picker replaces.
    fn for_command(cmd: &str) -> Option<Self> {
        match cmd {
            "session.open" => Some(Self::Session),
            "file.import_audio" => Some(Self::Audio),
            "file.import_midi" => Some(Self::Midi),
            _ => None,
        }
    }

    /// A dropped file goes where its extension says.
    fn of(name: &str) -> Self {
        match extension(name).as_str() {
            plan::SESSION | plan::BUNDLE => Self::Session,
            "mid" | "midi" | "smf" => Self::Midi,
            _ => Self::Audio,
        }
    }

    fn picker(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Session => ("open", &[plan::SESSION, plan::BUNDLE]),
            Self::Audio => (
                "import-audio",
                &[
                    "wav", "aif", "aiff", "flac", "mp3", "ogg", "m4a", "aac", "caf",
                ],
            ),
            Self::Midi => ("import-midi", &["mid", "midi", "smf"]),
        }
    }
}

/// A session read from the workspace, ready to open: its file, a bundle of it, and the files in
/// its folder (relative paths).
struct Prepared {
    path: String,
    bundle: Vec<u8>,
    existing: HashSet<String>,
}

/// Reads the session at `path` for opening: a bundle as it is; a session file with the audio it
/// names (missing audio is left out; the engine reports it) and its folder's listing.
async fn read_session(opts: Options, path: String) -> Result<Prepared, String> {
    let bytes = craft_web_host::read_file(&opts, &path)
        .await
        .map_err(|e| format!("{path}: {e}"))?;
    let existing = listing(&opts, &path).await?;
    if extension(&path) == plan::BUNDLE {
        return Ok(Prepared {
            path,
            bundle: bytes,
            existing,
        });
    }
    let text = String::from_utf8(bytes).map_err(|_| format!("{path}: not a SoundCraft session"))?;
    let mut files = Vec::new();
    for (stored, abs) in plan::media_of(&text, &path)? {
        match craft_web_host::read_file(&opts, &abs).await {
            Ok(b) => files.push((stored, b)),
            Err(e) => log::warn!("{abs}: {e}"),
        }
    }
    let bundle = plan::bundle(&path, &text, &files)?;
    Ok(Prepared {
        path,
        bundle,
        existing,
    })
}

/// The relative paths in the folder of the session file `path` (and its `Audio Files/`).
async fn listing(opts: &Options, path: &str) -> Result<HashSet<String>, String> {
    let dir = parent(path).to_owned();
    let folder = staged::list_dir(opts, &dir).await?;
    let audio = if folder.iter().any(|(n, d)| *d && n == plan::AUDIO_DIR) {
        staged::list_dir(
            opts,
            &format!("{}/{}", dir.trim_end_matches('/'), plan::AUDIO_DIR),
        )
        .await?
    } else {
        Vec::new()
    };
    Ok(plan::existing(&folder, &audio))
}

fn listing_bytes(existing: &HashSet<String>) -> Vec<u8> {
    existing
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
        .into_bytes()
}

fn listing_of(bytes: &[u8]) -> HashSet<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Audio dropped on a sampler, and its bytes as read.
type SampleBytes = (SampleRead, Result<Vec<u8>, String>);

/// What the editor's services, the agent's calls and the frame share.
struct Host {
    opts: Options,
    ctx: RefCell<Option<egui::Context>>,
    picker: Picker,
    /// The open session's workspace file, and the engine's own path for it at the time: when the
    /// engine's path changes (another session was opened or made), the file no longer applies.
    file: RefCell<Option<(String, Option<String>)>>,
    /// The files in the open session's folder (relative paths), for its folder saves.
    existing: RefCell<HashSet<String>>,
    /// Sessions read for opening.
    opens: RefCell<Vec<Prepared>>,
    /// Files picked for an import: (purpose, name, bytes).
    imports: RefCell<Vec<(Purpose, String, Vec<u8>)>>,
    /// Audio dropped on a sampler, read.
    samples: RefCell<Vec<SampleBytes>>,
    /// Session revisions written (marked saved at the next frame if still current).
    saved: RefCell<Vec<u64>>,
    /// Status-bar messages from writes that finished between frames.
    messages: RefCell<Vec<String>>,
    /// Whether the session has unsaved changes (checked after each frame).
    dirty: Cell<bool>,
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

    /// The open session's workspace file, if it still is the session the engine has.
    /// The engine's own Save (the user's) renames it to the bundle it delivered, so that name
    /// is the same session.
    fn file(&self, engine: &Engine) -> Option<String> {
        match &*self.file.borrow() {
            Some((f, path)) if *path == engine.path => Some(f.clone()),
            Some((f, _)) if engine.path.as_deref() == Some(plan::bundle_name(f).as_str()) => {
                Some(f.clone())
            }
            _ => None,
        }
    }

    fn set_file(&self, file: String, engine: &Engine) {
        *self.file.borrow_mut() = Some((file, engine.path.clone()));
    }

    /// A write of the session's own file that marks revision `rev` saved once it is done (and
    /// tells the window it is the session's file).
    fn saving(self: &Rc<Self>, path: String, bytes: Vec<u8>, rev: u64) -> Write {
        let (host, file) = (self.clone(), path.clone());
        Write::new(path, bytes).then(move || {
            host.picker.opened(&file);
            host.saved.borrow_mut().push(rev);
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

    /// Asks the window for a file for a path prompt and reads it.
    async fn pick(self: Rc<Self>, purpose: Purpose) {
        let (what, exts) = purpose.picker();
        let Some(path) = self.picker.pick(what, exts).await else {
            return;
        };
        if purpose == Purpose::Session {
            match read_session(self.opts.clone(), path.clone()).await {
                Ok(p) => self.opens.borrow_mut().push(p),
                Err(e) => self.status(format!("Could not open {path}: {e}")),
            }
        } else {
            match craft_web_host::read_file(&self.opts, &path).await {
                Ok(bytes) => {
                    self.imports
                        .borrow_mut()
                        .push((purpose, file_name(&path).to_owned(), bytes));
                }
                Err(e) => self.status(format!("Could not read {path}: {e}")),
            }
        }
        self.repaint();
    }
}

/// Opens a prepared session in the editor, as an open from the agent or the window: the open
/// session's changes are dropped (the window and the agent asked for this one), and the session
/// becomes the workspace file's. The answer is `session.open`'s.
fn open_prepared(app: &mut SoundApp, host: &Host, p: Prepared) -> Result<Value, String> {
    let _ = app.run("transport.stop", json!({}));
    app.engine.mark_clean();
    soundcraft_ui_egui::dialogs::open_session_bytes(app, file_name(&p.path).to_owned(), p.bundle);
    let expected = format!("{}.{}", plan::sanitize_name(stem(&p.path)), plan::BUNDLE);
    if app.engine.path.as_deref() != Some(expected.as_str()) {
        return Err(app.ui.status.clone());
    }
    host.set_file(p.path.clone(), &app.engine);
    host.picker.opened(&p.path);
    *host.existing.borrow_mut() = p.existing;
    let s = app.engine.session();
    let missing: Vec<&str> = s
        .sources
        .iter()
        .filter(|src| s.pool.get(src.id).is_none())
        .map(|src| src.path.as_str())
        .collect();
    Ok(json!({"name": s.name, "tracks": s.tracks.len(), "missing": missing}))
}

/// The open session written to `target` in that file's form; the writes are returned with what
/// the save answers. `copy`: the open session keeps its file and stays as it is.
fn save_session(
    app: &mut SoundApp,
    host: &Rc<Host>,
    target: &str,
    existing: &HashSet<String>,
    copy: bool,
) -> Result<(Vec<Write>, Value), String> {
    let rev = app.engine.revision;
    if extension(target) == plan::BUNDLE {
        let mut s = app.engine.session().clone();
        s.name = stem(target).to_owned();
        let (bytes, fresh) = io::session_bundle(&s).map_err(|e| e.to_string())?;
        let n = fresh
            .sources
            .iter()
            .filter(|x| fresh.pool.get(x.id).is_some())
            .count();
        if copy {
            return Ok((
                vec![Write::new(target.to_owned(), bytes)],
                json!({"path": target, "audio_files_written": n}),
            ));
        }
        *app.engine.session_mut() = fresh;
        app.engine.path = Some(file_name(target).to_owned());
        let rev2 = app.engine.revision;
        host.set_file(target.to_owned(), &app.engine);
        return Ok((
            vec![host.saving(target.to_owned(), bytes, rev2)],
            json!({"path": target, "audio_files_written": n}),
        ));
    }
    let saved = plan::folder_save(app.engine.session(), target, existing)?;
    let n = saved.audio.len();
    let mut writes: Vec<Write> = saved
        .audio
        .into_iter()
        .map(|(p, b)| Write::new(p, b))
        .collect();
    if copy {
        writes.push(Write::new(target.to_owned(), saved.text.into_bytes()));
    } else {
        *app.engine.session_mut() = saved.session;
        app.engine.path = Some(target.to_owned());
        let rev2 = app.engine.revision;
        let _ = rev;
        host.set_file(target.to_owned(), &app.engine);
        let mut now = existing.clone();
        let dir = parent(target);
        for w in &writes {
            if let Some(rel) = w.path.strip_prefix(dir) {
                now.insert(rel.trim_start_matches('/').to_owned());
            }
        }
        now.insert(file_name(target).to_owned());
        *host.existing.borrow_mut() = now;
        writes.push(host.saving(target.to_owned(), saved.text.into_bytes(), rev2));
    }
    Ok((writes, json!({"path": target, "audio_files_written": n})))
}

/// Imports audio bytes as `file.import_audio` does (one undo step).
fn import_audio(
    app: &mut SoundApp,
    files: &[(String, String, Vec<u8>)],
    p: &Value,
) -> Result<Value, String> {
    let e = &mut app.engine;
    let at = cmd::position_param(e, "file.import_audio", p, "at")
        .map_err(|e| e.to_string())?
        .unwrap_or(0)
        .max(0);
    let target =
        match cmd::track_param(e, "file.import_audio", p, "track").map_err(|e| e.to_string())? {
            Some(t) => Some(t),
            None if cmd::bool_or(p, "new_tracks", true) => None,
            None => {
                let s = e.session();
                let selected = s.edit.selected_tracks.iter().find_map(|id| {
                    s.track(*id)
                        .filter(|t| t.kind == soundcraft_engine::model::TrackKind::Audio)
                        .map(|t| t.id)
                });
                Some(selected.ok_or(
                "file.import_audio: `new_tracks: false` needs `track` or a selected audio track",
            )?)
            }
        };
    let before = e.session_arc();
    let mut out = Vec::new();
    for (path, name, bytes) in files {
        out.push(
            io::import_audio_bytes(e, name, bytes, Some(path.as_str()), target, at)
                .map_err(|e| e.to_string())?,
        );
    }
    e.push_undo("Import Audio", before);
    Ok(json!({"imported": out}))
}

/// The open editor as the backend of SoundCraft's MCP server: each call goes through the app's
/// control channel and is handled at once (between frames); the commands that read or write
/// session files are done by the host ([`Staged`]).
struct Live {
    app: Rc<RefCell<SoundApp>>,
    ctx: egui::Context,
    host: Rc<Host>,
    staged: Staged,
    control: Sender<ControlRequest>,
    /// The tool call being handled (where the files the engine hands over go).
    call: Option<ToolCall>,
}

impl Live {
    fn control(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let (request, reply) = ControlRequest::new(method, params);
        self.control
            .send(request)
            .map_err(|_| "the editor is not taking requests".to_owned())?;
        {
            let mut app = self.app.borrow_mut();
            soundcraft_ui_egui::control::drain(&mut app, &self.ctx);
        }
        let v = match reply.try_recv() {
            Ok(v) => v,
            Err(_) => {
                return Err(format!(
                    "`{method}` needs the editor to draw; it cannot be asked here"
                ));
            }
        };
        if v.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(v.get("result").cloned().unwrap_or(Value::Null))
        } else {
            Err(v
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_owned())
        }
    }

    /// Places what the engine handed over during this call: where the call said.
    fn place_delivered(&mut self) {
        let delivered = take_delivered();
        if delivered.is_empty() {
            return;
        }
        let file = self.host.file(&self.app.borrow().engine);
        let args = self.call.as_ref().map(|c| c.arguments.clone());
        for (name, bytes) in delivered {
            let path = plan::delivered_to(&self.host.opts, &name, args.as_ref(), file.as_deref());
            self.staged.write(Write::new(path, bytes));
        }
    }

    fn execute(&mut self, command: &str, p: Value) -> Result<Value, String> {
        let opts = self.host.opts.clone();
        match command {
            "session.open" => {
                let path = opts.resolve(
                    p.get("path")
                        .and_then(Value::as_str)
                        .ok_or("session.open: `path` required")?,
                );
                let bytes = self.staged.file(&path)?;
                let existing = self
                    .staged
                    .file(plan::LISTING)
                    .map(|b| listing_of(&b))
                    .unwrap_or_default();
                let bundle = if extension(&path) == plan::BUNDLE {
                    bytes
                } else {
                    let text = String::from_utf8(bytes)
                        .map_err(|_| format!("{path}: not a SoundCraft session"))?;
                    let files: Vec<(String, Vec<u8>)> = plan::media_of(&text, &path)?
                        .into_iter()
                        .filter_map(|(stored, abs)| {
                            self.staged.file(&abs).ok().map(|b| (stored, b))
                        })
                        .collect();
                    plan::bundle(&path, &text, &files)?
                };
                let mut app = self.app.borrow_mut();
                open_prepared(
                    &mut app,
                    &self.host,
                    Prepared {
                        path,
                        bundle,
                        existing,
                    },
                )
            }
            "session.save" | "session.save_as" | "session.save_copy" => {
                let mut app = self.app.borrow_mut();
                let file = self.host.file(&app.engine);
                if command != "session.save" && p.get("path").is_none() {
                    return Err(format!("{command}: `path` required"));
                }
                let target = plan::save_target(&p, &opts, file.as_deref())
                    .ok_or("session.save: no path yet: pass `path` (Save As)")?;
                let existing = self
                    .staged
                    .file(plan::LISTING)
                    .map(|b| listing_of(&b))
                    .unwrap_or_default();
                let replace = p.get("replace").and_then(Value::as_bool) == Some(true);
                if !replace
                    && file.as_deref() != Some(target.as_str())
                    && existing.contains(file_name(&target))
                {
                    return Err(format!(
                        "{command}: {target} already exists: pass `replace: true` to save over it"
                    ));
                }
                let copy = command == "session.save_copy";
                let (writes, answer) =
                    save_session(&mut app, &self.host, &target, &existing, copy)?;
                for w in writes {
                    self.staged.write(w);
                }
                Ok(answer)
            }
            "file.import_audio" => {
                let paths = plan::paths_of(&p, &opts);
                if paths.is_empty() {
                    return Err("file.import_audio: `path` or `paths` required".into());
                }
                let mut files = Vec::new();
                for path in paths {
                    let bytes = self.staged.file(&path)?;
                    files.push((path.clone(), file_name(&path).to_owned(), bytes));
                }
                let mut app = self.app.borrow_mut();
                import_audio(&mut app, &files, &p)
            }
            "file.import_midi" | "file.import_video" => {
                let path = opts.resolve(
                    p.get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| format!("{command}: `path` required"))?,
                );
                let bytes = self.staged.file(&path)?;
                let mut app = self.app.borrow_mut();
                let e = &mut app.engine;
                let at = cmd::position_param(e, command, &p, "at")
                    .map_err(|e| e.to_string())?
                    .unwrap_or(0)
                    .max(0);
                let before = e.session_arc();
                let answer = if command == "file.import_midi" {
                    let tracks =
                        io::import_midi_bytes(e, &bytes, at, cmd::bool_or(&p, "tempo_map", true))
                            .map_err(|e| e.to_string())?;
                    json!({"tracks": tracks})
                } else {
                    io::import_video_bytes(e, &path, bytes, at).map_err(|e| e.to_string())?
                };
                e.push_undo(
                    if command == "file.import_midi" {
                        "Import MIDI"
                    } else {
                        "Import Video"
                    },
                    before,
                );
                Ok(answer)
            }
            _ => self.control("engine.execute", json!({"command": command, "params": p})),
        }
    }
}

impl soundcraft_automation::Backend for Live {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let outcome = match method {
            "engine.execute" | "command" => {
                let command = params
                    .get("command")
                    .or(params.get("id"))
                    .and_then(Value::as_str)
                    .ok_or("`command` required")?
                    .to_owned();
                let p = params
                    .get("params")
                    .cloned()
                    .filter(|v| !v.is_null())
                    .unwrap_or_else(|| json!({}));
                self.execute(&command, p)
            }
            "ui.screenshot" => Err("ask for a screenshot with the `screenshot` tool".into()),
            _ => self.control(method, params),
        };
        self.place_delivered();
        self.ctx.request_repaint();
        outcome
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "the SoundCraft editor open in LoAgent".into()
    }
}

/// A screenshot waiting for its frame: the call's id, the app's answer, and the workspace file
/// to write it to.
type Shot = (Value, Receiver<Value>, Option<String>);

struct Shell {
    app: Rc<RefCell<SoundApp>>,
    server: soundcraft_automation::mcp::Server<Live>,
    staged: Staged,
    host: Rc<Host>,
    control: Sender<ControlRequest>,
    shots: Vec<Shot>,
}

impl Shell {
    fn answer_shots(&mut self) {
        let (staged, opts) = (self.staged.clone(), self.host.opts.clone());
        self.shots.retain(|(id, answer, path)| {
            let v = match answer.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(v) => v,
                Err(TryRecvError::Disconnected) => {
                    staged.send(&mcp::tool_reply(
                        id,
                        "the editor dropped the screenshot",
                        true,
                    ));
                    return false;
                }
            };
            let reply = plan::screenshot_reply(id, &v, path.as_deref());
            match (
                path,
                v["result"]["png_base64"]
                    .as_str()
                    .and_then(plan::base64_decode),
            ) {
                (Some(p), Some(png)) => {
                    let (staged, opts, p) = (staged.clone(), opts.clone(), p.clone());
                    wasm_bindgen_futures::spawn_local(async move {
                        match craft_web_host::write_file(&opts, &p, &png).await {
                            Ok(()) => staged.send(&reply),
                            Err(e) => {
                                staged.send(&mcp::into_tool_error(&reply, &format!("{p}: {e}")))
                            }
                        }
                    });
                }
                _ => staged.send(&reply),
            }
            false
        });
    }

    /// Revisions written since the last frame: saved, if the session did not change since.
    fn apply_saved(&mut self) {
        let saved = std::mem::take(&mut *self.host.saved.borrow_mut());
        let mut app = self.app.borrow_mut();
        if saved.contains(&app.engine.revision) {
            app.engine.mark_clean();
        }
    }

    /// What the engine handed over outside the agent's calls (the user's Save, bounces, exports):
    /// the session's own bundle is its save, written back in its file's form; the rest goes next
    /// to it.
    /// `file` is the session's workspace file before the frame: the engine's own save changes
    /// its path to the bundle's name.
    fn place_delivered(&mut self, file: Option<String>) {
        let delivered = take_delivered();
        if delivered.is_empty() {
            return;
        }
        let mut app = self.app.borrow_mut();
        let mut writes = Vec::new();
        for (name, bytes) in delivered {
            let own = extension(&name) == plan::BUNDLE
                && file
                    .as_deref()
                    .is_some_and(|f| plan::sanitize_name(stem(f)) == stem(&name));
            match (&file, own) {
                (Some(f), true) if extension(f) == plan::BUNDLE => {
                    let rev = app.engine.revision;
                    self.host.set_file(f.clone(), &app.engine);
                    writes.push(self.host.saving(f.clone(), bytes, rev));
                }
                (Some(f), true) => {
                    let existing = self.host.existing.borrow().clone();
                    match save_session(&mut app, &self.host, f, &existing, false) {
                        Ok((w, _)) => writes.extend(w),
                        Err(e) => self.host.status(format!("Could not save {f}: {e}")),
                    }
                }
                (None, _) if extension(&name) == plan::BUNDLE => {
                    // A session without a workspace file, saved: it becomes one in the root.
                    let path = self.host.opts.save_path(None, &name);
                    let rev = app.engine.revision;
                    self.host.set_file(path.clone(), &app.engine);
                    writes.push(self.host.saving(path, bytes, rev));
                }
                _ => writes.push(Write::new(
                    self.host.opts.save_path(file.as_deref(), &name),
                    bytes,
                )),
            }
        }
        drop(app);
        self.host.write_in_background(writes);
    }

    /// File › Open Session…, Import › Audio…/MIDI… show a text box for a path, which the browser
    /// can't read: the window's picker instead (when it gave one).
    fn take_path_prompt(&mut self) {
        if !self.host.picker.available() {
            return;
        }
        let mut app = self.app.borrow_mut();
        let purpose = match &app.dialogs.open {
            Some(Dialog::PathPrompt { cmd, .. }) => Purpose::for_command(cmd),
            _ => None,
        };
        let Some(purpose) = purpose else { return };
        app.dialogs.open = None;
        wasm_bindgen_futures::spawn_local(self.host.clone().pick(purpose));
    }

    /// Files dropped on the editor, read: sessions open (without a workspace file), MIDI and
    /// audio import; audio on a sampler loads into it. As SoundCraft's web build does.
    fn take_drops(&mut self) {
        let mut app = self.app.borrow_mut();
        for read in app.take_sample_reads() {
            let host = self.host.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let bytes = read.file.bytes_async().await;
                host.samples.borrow_mut().push((read, bytes));
                host.repaint();
            });
        }
        for f in app.take_dropped_files() {
            let name = f
                .path()
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Audio.wav".into());
            let host = self.host.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match f.bytes_async().await {
                    Ok(bytes) => {
                        host.imports
                            .borrow_mut()
                            .push((Purpose::of(&name), name, bytes));
                        host.repaint();
                    }
                    Err(e) => log::error!("couldn't read dropped file {name}: {e}"),
                }
            });
        }
    }

    /// Sessions and files read for the editor since the last frame.
    fn take_reads(&mut self) {
        let opens = std::mem::take(&mut *self.host.opens.borrow_mut());
        let imports = std::mem::take(&mut *self.host.imports.borrow_mut());
        let samples = std::mem::take(&mut *self.host.samples.borrow_mut());
        let mut app = self.app.borrow_mut();
        for p in opens {
            let path = p.path.clone();
            if let Err(e) = open_prepared(&mut app, &self.host, p) {
                app.ui.status = format!("Could not open {path}: {e}");
            }
        }
        for (purpose, name, bytes) in imports {
            let _language = localization::enter(app.ui.language);
            let e = &mut app.engine;
            let at = e.session().edit.selection.start.max(0);
            let before = e.session_arc();
            let result = match purpose {
                // Asks first when the open session has changes.
                Purpose::Session => {
                    soundcraft_ui_egui::dialogs::open_session_bytes(&mut app, name, bytes);
                    continue;
                }
                Purpose::Audio => {
                    io::import_audio_bytes(e, &name, &bytes, None, None, at).map(|_| {
                        e.push_undo(localization::text("Import Audio"), before);
                        localized_format!("Imported {name}", name = name)
                    })
                }
                Purpose::Midi => io::import_midi_bytes(e, &bytes, at, true).map(|_| {
                    e.push_undo(localization::text("Import MIDI"), before);
                    localized_format!("Imported {name}", name = name)
                }),
            };
            app.ui.status = result.unwrap_or_else(|err| err.to_string());
        }
        for (read, bytes) in samples {
            app.load_sample_bytes(&read, bytes);
        }
    }

    /// What a tool call needs before it runs.
    fn prepare(host: &Rc<Host>, file: Option<String>, call: &ToolCall) -> Option<Prepare> {
        let opts = host.opts.clone();
        match plan::need(call, &opts, file.as_deref()) {
            Need::Nothing => None,
            Need::Files(paths) => Some(staged::read_all(opts, paths)),
            Need::Session(path) => Some(Box::pin(async move {
                let bytes = craft_web_host::read_file(&opts, &path)
                    .await
                    .map_err(|e| format!("{path}: {e}"))?;
                let mut files = Files::new();
                if extension(&path) == plan::SESSION {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    for (_, abs) in plan::media_of(&text, &path)? {
                        match craft_web_host::read_file(&opts, &abs).await {
                            Ok(b) => {
                                files.insert(abs, b);
                            }
                            Err(e) => log::warn!("{abs}: {e}"),
                        }
                    }
                }
                files.insert(
                    plan::LISTING.into(),
                    listing_bytes(&listing(&opts, &path).await?),
                );
                files.insert(path, bytes);
                Ok(files)
            })),
            Need::Folder(target) => Some(Box::pin(async move {
                let mut files = Files::new();
                files.insert(
                    plan::LISTING.into(),
                    listing_bytes(&listing(&opts, &target).await?),
                );
                Ok(files)
            })),
        }
    }
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_saved();
        self.take_drops();
        self.take_path_prompt();
        self.take_reads();
        let file = self.host.file(&self.app.borrow().engine);
        {
            let messages = std::mem::take(&mut *self.host.messages.borrow_mut());
            let mut app = self.app.borrow_mut();
            if let Some(m) = messages.into_iter().last() {
                app.ui.status = m;
            }
            app.logic(ctx);
        }
        // A prompt opened during this frame becomes a picker now.
        self.take_path_prompt();
        self.place_delivered(file);
        // The agent's requests, between frames, on the editor the user sees. A screenshot needs a
        // drawn frame, so it goes through the app's own control channel, which captures a later
        // one; `answer_shots` replies once it is there.
        let file = self.host.file(&self.app.borrow().engine);
        let host = self.host.clone();
        let (server, shots, control) = (&mut self.server, &mut self.shots, &self.control);
        self.staged.pump(
            |call| Shell::prepare(&host, file.clone(), call),
            |line| {
                let call = mcp::tool_call(line);
                if let Some(call) = &call
                    && call.name == "screenshot"
                {
                    let path = call
                        .arguments
                        .get("path")
                        .and_then(Value::as_str)
                        .map(|p| host.opts.resolve(p));
                    let (request, answer) = ControlRequest::new("ui.screenshot", json!({}));
                    if control.send(request).is_err() {
                        return Some(mcp::tool_reply(
                            &call.id,
                            "the editor is not taking requests",
                            true,
                        ));
                    }
                    shots.push((call.id.clone(), answer, path));
                    return None;
                }
                server.backend().call = call;
                let msg: Value = serde_json::from_str(line).ok()?;
                let reply = server.handle(&msg);
                server.backend().call = None;
                reply.map(|r| r.to_string())
            },
        );
        self.answer_shots();
        if !self.shots.is_empty() {
            ctx.request_repaint();
        }
        self.host.dirty.set(self.app.borrow().engine.is_dirty());
        // Last, as SoundCraft's web build: the craft runtime's close path.
        self.app.borrow_mut().close_path(ctx);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let mut app = self.app.borrow_mut();
        app.raw_input_hook(ctx, raw);
        app.before_input(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.borrow_mut().ui(ui);
        self.answer_shots();
        if !self.shots.is_empty() {
            ui.ctx().request_repaint();
        }
    }
}

/// SoundCraft mounted on a canvas; `index.js` wraps it for the window.
#[wasm_bindgen]
pub struct Mounted {
    runner: eframe::WebRunner,
    link: Link,
    host: Rc<Host>,
}

#[wasm_bindgen]
impl Mounted {
    /// Opens another session of the workspace in this editor.
    pub async fn open(&self, path: String) -> Result<(), JsValue> {
        let p = read_session(self.host.opts.clone(), path)
            .await
            .map_err(js_err)?;
        self.host.opens.borrow_mut().push(p);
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

    /// Stops the editor (and its sound) and disconnects from loagentd.
    pub fn destroy(&self) {
        self.link.close();
        self.runner.destroy();
    }
}

/// Starts SoundCraft on `canvas`. `options` is the object [`Options`] describes.
#[wasm_bindgen]
pub async fn mount(
    canvas: web_sys::HtmlCanvasElement,
    options: JsValue,
) -> Result<Mounted, JsValue> {
    let _ = eframe::WebLogger::init(log::LevelFilter::Info);
    io::set_deliver(deliver);
    let json = js_sys::JSON::stringify(&options)
        .map_err(|_| js_err("mount: options must be an object"))?;
    let value: Value = serde_json::from_str(&String::from(json)).map_err(js_err)?;
    let opts = Options::parse(&value).map_err(js_err)?;
    let picker = Picker::from_options(&options);

    let host = Rc::new(Host {
        opts: opts.clone(),
        ctx: RefCell::new(None),
        picker,
        file: RefCell::new(None),
        existing: RefCell::new(HashSet::new()),
        opens: RefCell::new(Vec::new()),
        imports: RefCell::new(Vec::new()),
        samples: RefCell::new(Vec::new()),
        saved: RefCell::new(Vec::new()),
        messages: RefCell::new(Vec::new()),
        dirty: Cell::new(false),
    });
    let first = match opts.path.clone() {
        Some(path) => Some(read_session(opts.clone(), path).await.map_err(js_err)?),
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
    let staged = Staged::new(link.clone(), opts.clone(), wake);

    let runner = eframe::WebRunner::new();
    let (shell_host, shell_staged) = (host.clone(), staged.clone());
    let started = runner
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(move |cc| {
                *shell_host.ctx.borrow_mut() = Some(cc.egui_ctx.clone());
                // The craft runtime without window services, as SoundCraft's web build.
                soundcraft_ui_egui::framework::install_headless(&cc.egui_ctx);
                // No demo session: the file LoAgent opened, else an empty session.
                let engine = Engine::default();
                let player = soundcraft_playback::Player::new(Arc::new(engine.session().clone()));
                let (control, requests) = std::sync::mpsc::channel();
                let mut app =
                    SoundApp::new(engine, Some(player), Services::default()).with_control(requests);
                // LoAgent's language (SoundCraft starts in English; its web build keeps no settings).
                if let Some(language) = &shell_host.opts.language
                    && let Err(e) = app.run("ui.language", json!({ "language": language }))
                {
                    log::warn!("interface language {language}: {e}");
                }
                if let Some(p) = first {
                    let path = p.path.clone();
                    if let Err(e) = open_prepared(&mut app, &shell_host, p) {
                        app.ui.status = format!("Could not open {path}: {e}");
                    }
                }
                let app = Rc::new(RefCell::new(app));
                let live = Live {
                    app: app.clone(),
                    ctx: cc.egui_ctx.clone(),
                    host: shell_host.clone(),
                    staged: shell_staged.clone(),
                    control: control.clone(),
                    call: None,
                };
                Ok(Box::new(Shell {
                    app,
                    server: soundcraft_automation::mcp::Server::new(live),
                    staged: shell_staged,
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
