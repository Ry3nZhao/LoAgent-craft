//! The interface's decisions, apart from the browser: which files a session names, how a
//! session folder read through loagentd becomes one bundle the web engine can open, how the open
//! session is written back to a folder, and where a file the engine hands over goes.
//!
//! SoundCraft keeps a session in two ways: a session folder (`<name>.scraft` with its audio in
//! `Audio Files/` beside it, what the desktop app and the headless backend write) and a bundle
//! (`<name>.scraftz`, one zip with the same layout, what its web build writes). In the browser
//! the engine can only open a bundle from bytes and only save one; the interface reads and writes
//! the folder form itself.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_audio::{BitDepth, EncodeFormat, EncodeOptions};
use craft_web_host::mcp::ToolCall;
use craft_web_host::{Options, extension, file_name, parent, stem};
use serde_json::{Value, json};
use soundcraft_model::{FileFormat, Session};

/// A session folder's session file.
pub const SESSION: &str = "scraft";
/// A session bundle.
pub const BUNDLE: &str = "scraftz";
/// Where a session folder keeps its audio.
pub const AUDIO_DIR: &str = "Audio Files";

/// Key of a prepared folder listing (`existing`): relative paths in the session's folder, one per
/// line. Not a path, so it cannot be confused with a file.
pub const LISTING: &str = "\u{0}listing";

/// Whether SoundCraft opens `path` as a session.
pub fn is_session(path: &str) -> bool {
    matches!(extension(path).as_str(), SESSION | BUNDLE)
}

/// The file a session saved to `path` goes to, as the engine names it: `.scraft` added to a
/// path without an extension.
pub fn session_file(path: &str) -> String {
    if extension(path).is_empty() {
        format!("{path}.{SESSION}")
    } else {
        path.to_owned()
    }
}

/// The name the web engine gives the bundle of a session opened or saved from `path`.
pub fn bundle_name(path: &str) -> String {
    format!("{}.{BUNDLE}", sanitize_name(stem(path)))
}

/// The absolute path of a media path stored in the session file `session`: relative ones are
/// taken from its folder.
pub fn media_path(stored: &str, session: &str) -> String {
    if craft_web_host::is_absolute(stored) {
        stored.to_owned()
    } else {
        let dir = parent(session).trim_end_matches('/');
        format!("{dir}/{}", stored.trim_start_matches("./"))
    }
}

/// The audio files a session file's text names: (as stored, absolute), each once.
pub fn media_of(text: &str, session: &str) -> Result<Vec<(String, String)>, String> {
    let s = Session::from_json(text).map_err(|e| format!("{session}: {e}"))?;
    let mut seen = HashSet::new();
    Ok(s.sources
        .iter()
        .filter(|src| seen.insert(src.path.clone()))
        .map(|src| (src.path.clone(), media_path(&src.path, session)))
        .collect())
}

/// One bundle from a session file's text and the audio it names (keyed as stored), for the
/// engine's `open_session_bytes`. Audio is stored uncompressed, with the engine's own bundle
/// writer (`craft_zip`).
pub fn bundle(name: &str, text: &str, files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    use craft_zip::Compression::Stored;
    let zerr = |e: craft_zip::Error| format!("bundle: {e}");
    let mut w = craft_zip::Writer::new();
    for (stored, bytes) in files {
        w.add(stored, bytes, Stored).map_err(zerr)?;
    }
    w.add(
        &format!("{}.{SESSION}", stem(name)),
        text.as_bytes(),
        Stored,
    )
    .map_err(zerr)?;
    w.finish().map_err(zerr)
}

/// A session written as a folder: the session file's text, the audio files to write (absolute
/// path, bytes), and the session as it now is (its sources pointing at those files, nothing
/// unsaved), which the editor keeps.
pub struct FolderSave {
    pub text: String,
    pub audio: Vec<(String, Vec<u8>)>,
    pub session: Session,
}

/// The engine's name for a file made from a source name (`io::render::sanitize_name`).
pub fn sanitize_name(n: &str) -> String {
    let s: String = n
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim().trim_start_matches('.').to_string();
    if s.is_empty() {
        "untitled".into()
    } else {
        s.chars().take(100).collect()
    }
}

/// `s` written as the session folder file `file`, as the engine's native save does it: audio
/// already in the folder (a relative path among `existing`, not unsaved) stays where it is;
/// any other audio is written as 32-bit float WAV under a free name in `Audio Files/` when
/// that folder exists, else beside the session file (loagentd cannot make folders). Sources
/// sharing one audio buffer share one file. `existing` lists the relative paths already in the
/// folder (`Audio Files/x.wav`, `x.wav`).
pub fn folder_save(
    s: &Session,
    file: &str,
    existing: &HashSet<String>,
) -> Result<FolderSave, String> {
    let dir = parent(file).trim_end_matches('/').to_owned();
    let audio_dir = existing
        .iter()
        .any(|p| p.starts_with(&format!("{AUDIO_DIR}/")) || p == AUDIO_DIR);
    let mut s = s.clone();
    let mut taken: HashSet<String> = existing.clone();
    let mut written: HashMap<*const soundcraft_model::SourceAudio, String> = HashMap::new();
    let mut audio = Vec::new();
    for src in &mut s.sources {
        let in_folder = !craft_web_host::is_absolute(&src.path) && existing.contains(&src.path);
        if in_folder && !src.unsaved {
            continue;
        }
        let Some(buf) = s.pool.get(src.id) else {
            // Missing media: left as it was named.
            continue;
        };
        let key = Arc::as_ptr(buf);
        if let Some(rel) = written.get(&key) {
            src.path.clone_from(rel);
            src.unsaved = false;
            src.format = FileFormat::Wav;
            continue;
        }
        let base = sanitize_name(&src.name);
        let prefix = if audio_dir {
            format!("{AUDIO_DIR}/")
        } else {
            String::new()
        };
        let rel = (0..10_000u32)
            .map(|k| {
                if k == 0 {
                    format!("{prefix}{base}.wav")
                } else {
                    format!("{prefix}{base}_{k:02}.wav")
                }
            })
            .find(|r| !taken.contains(r))
            .ok_or_else(|| format!("no free file name for {base}"))?;
        let opts = EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Float32);
        let bytes = craft_audio::encode(&buf.buffer, &opts).map_err(|e| e.to_string())?;
        audio.push((format!("{dir}/{rel}"), bytes));
        taken.insert(rel.clone());
        written.insert(key, rel.clone());
        src.path = rel;
        src.unsaved = false;
        src.format = FileFormat::Wav;
    }
    s.folder = Some(std::path::PathBuf::from(&dir));
    s.name = stem(file).to_owned();
    let text = s.to_json().map_err(|e| e.to_string())?;
    Ok(FolderSave {
        text,
        audio,
        session: s,
    })
}

/// The relative paths in a session's folder, from the listings of the folder and of its
/// `Audio Files/` (names, whether a folder).
pub fn existing(folder: &[(String, bool)], audio: &[(String, bool)]) -> HashSet<String> {
    let mut out: HashSet<String> = folder.iter().map(|(n, _)| n.clone()).collect();
    out.extend(
        audio
            .iter()
            .filter(|(_, dir)| !dir)
            .map(|(n, _)| format!("{AUDIO_DIR}/{n}")),
    );
    out
}

/// The command and its parameters a tool call runs, for the tools that touch files (the
/// headless server maps them so: `open_session` is `session.open` …). `None` for the others.
pub fn command_of(call: &ToolCall) -> Option<(String, Value)> {
    let a = &call.arguments;
    let command = match call.name.as_str() {
        "execute" => {
            let c = a.get("command")?.as_str()?.to_owned();
            let p = a.get("params").cloned().unwrap_or_else(|| json!({}));
            return Some((c, p));
        }
        "open_session" => "session.open",
        "save_session" => "session.save",
        "import_audio" => "file.import_audio",
        "bounce_mix" => "file.bounce_mix",
        _ => return None,
    };
    Some((command.to_owned(), a.clone()))
}

/// What the interface does before a call runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    /// Nothing.
    Nothing,
    /// Read these files (absolute).
    Files(Vec<String>),
    /// Read the session file and the audio it names.
    Session(String),
    /// Look at the folder the session is saved to (`target`, absolute): which files are there.
    Folder(String),
}

/// The paths a command's `path` / `paths` parameters name, resolved.
pub fn paths_of(p: &Value, opts: &Options) -> Vec<String> {
    let mut out: Vec<String> = p
        .get("paths")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|s| opts.resolve(s))
                .collect()
        })
        .unwrap_or_default();
    if let Some(one) = p.get("path").and_then(Value::as_str) {
        out.push(opts.resolve(one));
    }
    out
}

/// Where a save command writes the session: its `path`, else the session's own file.
pub fn save_target(p: &Value, opts: &Options, file: Option<&str>) -> Option<String> {
    p.get("path")
        .and_then(Value::as_str)
        .map(|s| session_file(&opts.resolve(s)))
        .or_else(|| file.map(str::to_owned))
}

/// What a call needs before it runs (`file`: the open session's workspace file).
pub fn need(call: &ToolCall, opts: &Options, file: Option<&str>) -> Need {
    let Some((command, p)) = command_of(call) else {
        return Need::Nothing;
    };
    match command.as_str() {
        "session.open" => match p.get("path").and_then(Value::as_str) {
            Some(path) => Need::Session(opts.resolve(path)),
            None => Need::Nothing,
        },
        "session.save" | "session.save_as" | "session.save_copy" => {
            match save_target(&p, opts, file) {
                Some(t) => Need::Folder(t),
                None => Need::Nothing,
            }
        }
        "file.import_audio" | "file.import_midi" | "file.import_video" => {
            Need::Files(paths_of(&p, opts))
        }
        _ => Need::Nothing,
    }
}

/// Where a file the engine handed over (`name`, during an agent's call with `args`) goes: the
/// call's `path` that has this file name, else into the call's `dir`, else next to the session's
/// file (or in the workspace root).
pub fn delivered_to(
    opts: &Options,
    name: &str,
    args: Option<&Value>,
    file: Option<&str>,
) -> String {
    if let Some(a) = args {
        let p = a.get("params").filter(|p| p.is_object()).unwrap_or(a);
        for v in [p, a] {
            if let Some(path) = v.get("path").and_then(Value::as_str) {
                let path = opts.resolve(path);
                if file_name(&path) == name || stem(&path) == stem(name) {
                    return path;
                }
            }
            if let Some(dir) = v.get("dir").and_then(Value::as_str) {
                let dir = opts.resolve(dir);
                return format!("{}/{}", dir.trim_end_matches('/'), file_name(name));
            }
        }
    }
    opts.save_path(file, name)
}

/// The screenshot tool's answer from the editor's `ui.screenshot` reply (`{ok, result: {png_base64,
/// width, height}}`): the picture, and `path` when the host also wrote it there.
pub fn screenshot_reply(id: &Value, reply: &Value, path: Option<&str>) -> String {
    let fail = |e: &str| craft_web_host::mcp::tool_reply(id, e, true);
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        return fail(
            reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("screenshot failed"),
        );
    }
    let r = &reply["result"];
    let Some(png) = r.get("png_base64").and_then(Value::as_str) else {
        return fail("the editor sent no picture");
    };
    let mut info = json!({"width": r["width"], "height": r["height"]});
    if let Some(p) = path {
        info["path"] = json!(p);
    }
    craft_web_host::mcp::image_reply(id, png, &info)
}

/// Base64 decoding (standard alphabet, padding optional), for the screenshot written to a path.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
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
    let bytes: Vec<u8> = s
        .bytes()
        .filter(|c| *c != b'=' && !c.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        let take = chunk.len().saturating_sub(1);
        for i in 0..take {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_engine::Engine;

    fn opts() -> Options {
        Options::parse(
            &json!({"api": "http://127.0.0.1:1", "token": "t", "app": "craft-sound", "root": "/w"}),
        )
        .unwrap_or_else(|e| unreachable!("{e}"))
    }

    fn call(name: &str, arguments: Value) -> ToolCall {
        ToolCall {
            id: json!(1),
            name: name.into(),
            arguments,
        }
    }

    #[test]
    fn names_files() {
        assert!(is_session("/w/a.scraft") && is_session("/w/A.SCRAFTZ") && !is_session("/w/a.wav"));
        assert_eq!(session_file("/w/song"), "/w/song.scraft");
        assert_eq!(session_file("/w/song.scraftz"), "/w/song.scraftz");
        assert_eq!(
            media_path("Audio Files/k.wav", "/w/s/a.scraft"),
            "/w/s/Audio Files/k.wav"
        );
        assert_eq!(
            media_path("/elsewhere/k.wav", "/w/s/a.scraft"),
            "/elsewhere/k.wav"
        );
        assert_eq!(sanitize_name("Kick: 1/2"), "Kick_ 1_2");
    }

    /// A session folder saved by the engine natively, read the way the interface reads it
    /// (its text and the audio it names), opens in the engine from one bundle with all audio.
    #[test]
    fn a_folder_session_opens_from_a_bundle() {
        let dir = std::env::temp_dir().join(format!("craft-sound-web-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("Song.scraft");
        // With `/` separators, as loagentd's paths are (on Windows too).
        let file = file.to_string_lossy().replace('\\', "/");
        let mut e = soundcraft_engine::demo::demo_engine();
        e.execute("session.save", &json!({"path": file}))
            .unwrap_or_else(|e| unreachable!("{e}"));
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let media = media_of(&text, &file).unwrap_or_default();
        assert!(!media.is_empty());
        let files: Vec<(String, Vec<u8>)> = media
            .iter()
            .map(|(stored, abs)| (stored.clone(), std::fs::read(abs).unwrap_or_default()))
            .collect();
        let bytes = bundle("Song.scraft", &text, &files).unwrap_or_default();
        let mut r = Engine::default();
        let missing = soundcraft_engine::io::open_session_bytes(&mut r, "Song.scraft", &bytes)
            .unwrap_or_else(|e| unreachable!("{e}"));
        assert!(missing.is_empty(), "{missing:?}");
        assert_eq!(r.session().tracks.len(), e.session().tracks.len());
        for src in &r.session().sources {
            assert!(
                r.session().pool.get(src.id).is_some(),
                "{} has no audio",
                src.name
            );
        }

        // Written back as a folder: the audio already there stays, nothing is rewritten.
        let listing: HashSet<String> = std::fs::read_dir(dir.join(AUDIO_DIR))
            .map(|d| {
                d.flatten()
                    .map(|f| format!("{AUDIO_DIR}/{}", f.file_name().to_string_lossy()))
                    .collect()
            })
            .unwrap_or_default();
        let mut have = listing.clone();
        have.insert("Song.scraft".into());
        let saved = folder_save(r.session(), &file, &have).unwrap_or_else(|e| unreachable!("{e}"));
        assert!(
            saved.audio.is_empty(),
            "{:?}",
            saved.audio.iter().map(|a| &a.0).collect::<Vec<_>>()
        );

        // An imported take is new: written under a free name in Audio Files/.
        let wav = craft_audio::encode(
            &craft_audio::AudioBuffer {
                sample_rate: 48_000,
                channels: vec![vec![0.25; 4800]],
            },
            &EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int16),
        )
        .unwrap_or_default();
        soundcraft_engine::io::import_audio_bytes(
            &mut r,
            "Take.wav",
            &wav,
            Some("/w/Take.wav"),
            None,
            0,
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        let saved = folder_save(r.session(), &file, &have).unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(saved.audio.len(), 1);
        assert!(
            saved.audio[0].0.ends_with("/Audio Files/Take.wav"),
            "{}",
            saved.audio[0].0
        );
        assert!(saved.text.contains("Audio Files/Take.wav"));
        assert_eq!(saved.session.name, "Song");
        // The text opens natively once the audio is in place.
        std::fs::write(&saved.audio[0].0, &saved.audio[0].1).unwrap_or_default();
        std::fs::write(&file, &saved.text).unwrap_or_default();
        let mut n = Engine::default();
        let missing = soundcraft_engine::io::open_session(&mut n, &file).unwrap_or_default();
        assert!(missing.is_empty(), "{missing:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_an_audio_folder_audio_goes_beside_the_session() {
        let mut e = Engine::default();
        let wav = craft_audio::encode(
            &craft_audio::AudioBuffer {
                sample_rate: 48_000,
                channels: vec![vec![0.5; 480]],
            },
            &EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int16),
        )
        .unwrap_or_default();
        soundcraft_engine::io::import_audio_bytes(&mut e, "a.wav", &wav, Some("/w/a.wav"), None, 0)
            .unwrap_or_else(|e| unreachable!("{e}"));
        let have: HashSet<String> = ["a.wav".to_owned()].into();
        let saved =
            folder_save(e.session(), "/w/s.scraft", &have).unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(saved.audio.len(), 1);
        assert_eq!(saved.audio[0].0, "/w/a_01.wav");
    }

    #[test]
    fn decides_what_calls_need() {
        let o = opts();
        assert_eq!(
            need(&call("open_session", json!({"path": "s.scraft"})), &o, None),
            Need::Session("/w/s.scraft".into())
        );
        assert_eq!(
            need(
                &call(
                    "execute",
                    json!({"command": "session.open", "params": {"path": "/w/x.scraftz"}})
                ),
                &o,
                None
            ),
            Need::Session("/w/x.scraftz".into())
        );
        assert_eq!(
            need(&call("save_session", json!({})), &o, Some("/w/a.scraft")),
            Need::Folder("/w/a.scraft".into())
        );
        assert_eq!(
            need(&call("save_session", json!({})), &o, None),
            Need::Nothing
        );
        assert_eq!(
            need(&call("save_session", json!({"path": "b"})), &o, None),
            Need::Folder("/w/b.scraft".into())
        );
        assert_eq!(
            need(
                &call(
                    "execute",
                    json!({"command": "file.import_audio", "params": {"paths": ["a.wav"], "path": "b.wav"}})
                ),
                &o,
                None
            ),
            Need::Files(vec!["/w/a.wav".into(), "/w/b.wav".into()])
        );
        assert_eq!(
            need(&call("import_audio", json!({"path": "/x/a.wav"})), &o, None),
            Need::Files(vec!["/x/a.wav".into()])
        );
        assert_eq!(
            need(&call("inspect_session", json!({})), &o, None),
            Need::Nothing
        );
    }

    #[test]
    fn places_delivered_files() {
        let o = opts();
        let args = json!({"path": "mix/out.wav"});
        assert_eq!(
            delivered_to(&o, "out.wav", Some(&args), None),
            "/w/mix/out.wav"
        );
        let args = json!({"command": "file.bounce_stems", "params": {"dir": "/w/stems"}});
        assert_eq!(
            delivered_to(&o, "Kick.wav", Some(&args), None),
            "/w/stems/Kick.wav"
        );
        assert_eq!(
            delivered_to(&o, "Song.mid", None, Some("/w/s/Song.scraft")),
            "/w/s/Song.mid"
        );
        assert_eq!(delivered_to(&o, "../x.mid", None, None), "/w/x.mid");
    }

    #[test]
    fn answers_screenshots() {
        let ok = json!({"ok": true, "result": {"png_base64": "iVBOR", "width": 2, "height": 1}});
        let v: Value = serde_json::from_str(&screenshot_reply(&json!(4), &ok, Some("/w/s.png")))
            .unwrap_or_default();
        assert_eq!(v["result"]["content"][0]["data"], json!("iVBOR"));
        assert!(
            v["result"]["content"][1]["text"]
                .as_str()
                .unwrap_or("")
                .contains("/w/s.png")
        );
        let bad: Value = serde_json::from_str(&screenshot_reply(
            &json!(4),
            &json!({"ok": false, "error": "hidden"}),
            None,
        ))
        .unwrap_or_default();
        assert_eq!(bad["result"]["isError"], json!(true));
        assert_eq!(base64_decode("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("aGk"), Some(b"hi".to_vec()));
    }
}
