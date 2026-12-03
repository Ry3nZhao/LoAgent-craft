//! The interface's decisions, apart from the browser: which files an agent's call reads before
//! it runs (a project and the media it names, media to import), where a file the engine writes
//! goes, and the answers of the tools that the headless server (`filmcraft-automation`, which
//! cannot run in a browser) gives, so the agent sees the same tools on the open editor.

use std::collections::HashSet;

use craft_web_host::mcp::ToolCall;
use craft_web_host::{Options, file_name, parent};
use serde_json::{Value, json};

/// FilmCraft's project file.
pub const PROJECT: &str = "fcproj";

/// The absolute path of a path stored in the project file `project`: relative ones are taken from
/// its folder (`doc_path` in the engine).
pub fn stored_path(stored: &str, project: &str) -> String {
    if craft_web_host::is_absolute(stored) {
        stored.to_owned()
    } else {
        let dir = parent(project).trim_end_matches('/');
        format!("{dir}/{}", stored.trim_start_matches("./"))
    }
}

/// The media files a project file's text names: every string under a key `path` or ending in
/// `Path` that looks like a file (has an extension), as stored and resolved, each once, the
/// project itself left out. A path that is not a file the workspace has simply fails to read
/// and stays offline. (The engine looks a relative path up as it is stored, so the interface
/// puts the file under both.)
pub fn media_paths(text: &str, project: &str) -> Result<Vec<(String, String)>, String> {
    let v: Value = serde_json::from_str(text)
        .map_err(|e| format!("{project}: not a FilmCraft project: {e}"))?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    walk(&v, &mut |key, s| {
        let is_path_key = key == "path" || key.ends_with("Path");
        if is_path_key && !s.is_empty() && !craft_web_host::extension(s).is_empty() {
            let p = stored_path(s, project);
            if p != project && seen.insert(p.clone()) {
                out.push((s.to_owned(), p));
            }
        }
    });
    Ok(out)
}

fn walk(v: &Value, f: &mut impl FnMut(&str, &str)) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if let Value::String(s) = x {
                    f(k, s);
                } else {
                    walk(x, f);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| walk(x, f)),
        _ => {}
    }
}

/// An engine command an agent's call runs: (id, params).
pub type Command = (String, Value);

/// The commands a tool call runs, for the tools that read files.
pub fn commands_of(call: &ToolCall) -> Vec<Command> {
    let a = &call.arguments;
    let params = |v: &Value| {
        v.get("params")
            .cloned()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}))
    };
    match call.name.as_str() {
        "command_run" => a
            .get("id")
            .and_then(Value::as_str)
            .map(|id| vec![(id.to_owned(), params(a))])
            .unwrap_or_default(),
        "command_batch" => a
            .get("steps")
            .and_then(Value::as_array)
            .map(|steps| {
                steps
                    .iter()
                    .filter_map(|s| Some((s.get("id")?.as_str()?.to_owned(), params(s))))
                    .collect()
            })
            .unwrap_or_default(),
        "media_import" => vec![("file.import".to_owned(), media_import_params(a))],
        _ => Vec::new(),
    }
}

/// `file.import` params for a `media_import` call (as the headless server builds them).
pub fn media_import_params(a: &Value) -> Value {
    let mut params = json!({"paths": a.get("paths").cloned().unwrap_or_else(|| json!([]))});
    if let Some(bin) = a.get("bin") {
        params["bin"] = bin.clone();
    }
    if let Some(seq) = a.get("image_sequence") {
        params["imageSequence"] = seq.clone();
    }
    params
}

/// What a call reads before it runs.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Reads {
    /// Projects to read, with the media they name.
    pub projects: Vec<String>,
    /// Media and other files to read.
    pub files: Vec<String>,
}

/// The files a tool call reads (absolute; relative paths are taken from the workspace root).
pub fn reads(call: &ToolCall, opts: &Options) -> Reads {
    let mut r = Reads::default();
    for (id, p) in commands_of(call) {
        let path = p
            .get("path")
            .and_then(Value::as_str)
            .map(|s| opts.resolve(s));
        let paths: Vec<String> = p
            .get("paths")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| opts.resolve(s))
                    .collect()
            })
            .unwrap_or_default();
        match id.as_str() {
            "file.open" => r.projects.extend(path),
            "file.import" | "file.importAaf" => {
                r.files.extend(paths);
                r.files.extend(path);
            }
            _ => {}
        }
    }
    r
}

/// Paths in an agent's command made absolute (the headless backend runs in the workspace root):
/// `path`, `paths`.
pub fn absolute_params(mut p: Value, opts: &Options) -> Value {
    if let Some(s) = p.get("path").and_then(Value::as_str) {
        p["path"] = json!(opts.resolve(s));
    }
    if let Some(a) = p.get("paths").and_then(Value::as_array) {
        let abs: Vec<Value> = a
            .iter()
            .map(|x| x.as_str().map_or(x.clone(), |s| json!(opts.resolve(s))))
            .collect();
        p["paths"] = json!(abs);
    }
    p
}

/// A path in a command's `path` / `paths` outside the workspace root, if any: the headless backend
/// works in the root, and the editor would otherwise take such a path as its file before loagentd
/// refuses the write.
pub fn outside_root<'a>(p: &'a Value, opts: &Options) -> Option<&'a str> {
    let root = format!("{}/", opts.root.trim_end_matches('/'));
    let inside = |s: &str| !craft_web_host::is_absolute(s) || s.starts_with(&root);
    let one = p.get("path").and_then(Value::as_str).into_iter();
    let many = p
        .get("paths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    one.chain(many).find(|s| !inside(s))
}

/// Where a file the engine wrote at `path` goes in the workspace: an absolute path stays (loagentd
/// refuses one outside the workspace); a path in the browser's own file table (`/dropped/…`) goes
/// next to the project, or in the root.
pub fn written_to(opts: &Options, path: &str, project: Option<&str>) -> String {
    const VIRTUAL: &[&str] = &[
        "/dropped/",
        "/projects/",
        "/exports/",
        "/files/",
        "/recovered/",
        "/opfs/",
    ];
    if craft_web_host::is_absolute(path) && !VIRTUAL.iter().any(|v| path.starts_with(v)) {
        path.to_owned()
    } else {
        opts.save_path(project, file_name(path))
    }
}

/// `command_list`'s answer from `command.list`: filtered by id or label and by enabled state.
pub fn filter_commands(list: &Value, filter: Option<&str>, enabled_only: bool) -> Value {
    let f = filter.unwrap_or_default().to_ascii_lowercase();
    Value::Array(
        list.as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| {
                let id = c["id"].as_str().unwrap_or("").to_ascii_lowercase();
                let label = c["label"].as_str().unwrap_or("").to_ascii_lowercase();
                (f.is_empty() || id.contains(&f) || label.contains(&f))
                    && (!enabled_only || c["enabled"].as_bool() == Some(true))
            })
            .collect(),
    )
}

/// The scale that fits the longest side of a `w`×`h` frame into `max_side` (never up; 0 = none).
pub fn render_scale(max_side: u32, w: u32, h: u32) -> f32 {
    if max_side == 0 {
        return 1.0;
    }
    (max_side as f32 / w.max(h).max(1) as f32).min(1.0)
}

/// A tool's JSON answer, as the headless server writes it (pretty JSON text).
pub fn ok_json(id: &Value, v: &Value) -> String {
    craft_web_host::mcp::tool_reply(
        id,
        &serde_json::to_string_pretty(v).unwrap_or_default(),
        false,
    )
}

/// A tool's PNG answer with a note, as the headless server writes it.
pub fn png_reply(id: &Value, png_base64: &str, note: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {"content": [
            {"type": "image", "data": png_base64, "mimeType": "image/png"},
            {"type": "text", "text": note},
        ], "isError": false},
    })
    .to_string()
}

/// Whether a `file.exportMedia` the agent ran waits for the file (`wait: true`): the headless
/// server then answers when it is written.
pub fn waits(id: &str, params: &Value) -> bool {
    id == "file.exportMedia" && params.get("wait").and_then(Value::as_bool) == Some(true)
}

/// The finished job's answer from `jobs.list` (`None` while it runs).
pub fn finished_job(jobs: &Value, job: u64) -> Option<Result<Value, String>> {
    let j = jobs
        .as_array()?
        .iter()
        .find(|j| j["id"].as_u64() == Some(job));
    let Some(j) = j else {
        return Some(Err(format!("job {job} is gone")));
    };
    if j["finished"].as_bool() != Some(true) {
        return None;
    }
    let result = j["result"].clone();
    Some(match result.get("error").and_then(Value::as_str) {
        Some(e) => Err(format!("export failed: {e}")),
        None => Ok(result),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> Options {
        Options::parse(
            &json!({"api": "http://127.0.0.1:1", "token": "t", "app": "craft-film", "root": "/w"}),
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
    fn finds_the_media_a_project_names() {
        let text = json!({
            "items": [
                {"kind": "clip", "media": {"path": "/w/a.mp4", "proxyPath": "proxies/a.mov"}},
                {"kind": "clip", "media": {"path": "/w/a.mp4"}},
                {"kind": "bin", "name": "Bin", "path": ""},
                {"kind": "seq", "path": "not-a-file"},
            ],
            "path": "/w/p/show.fcproj"
        })
        .to_string();
        assert_eq!(
            media_paths(&text, "/w/p/show.fcproj").unwrap_or_default(),
            vec![
                ("/w/a.mp4".to_owned(), "/w/a.mp4".to_owned()),
                ("proxies/a.mov".to_owned(), "/w/p/proxies/a.mov".to_owned())
            ]
        );
        assert!(media_paths("not json", "/w/x.fcproj").is_err());
    }

    #[test]
    fn decides_what_calls_read() {
        let o = opts();
        let r = reads(
            &call(
                "command_run",
                json!({"id": "file.open", "params": {"path": "p/show.fcproj"}}),
            ),
            &o,
        );
        assert_eq!(r.projects, vec!["/w/p/show.fcproj".to_owned()]);
        let r = reads(
            &call("media_import", json!({"paths": ["a.mp4", "/x/b.wav"]})),
            &o,
        );
        assert_eq!(r.files, vec!["/w/a.mp4".to_owned(), "/x/b.wav".to_owned()]);
        let r = reads(
            &call(
                "command_batch",
                json!({"steps": [{"id": "file.import", "params": {"paths": ["c.png"]}}, {"id": "timeline.razor"}]}),
            ),
            &o,
        );
        assert_eq!(r.files, vec!["/w/c.png".to_owned()]);
        assert_eq!(reads(&call("doc_inspect", json!({})), &o), Reads::default());
        assert_eq!(
            outside_root(&json!({"path": "/etc/x.fcproj"}), &o),
            Some("/etc/x.fcproj")
        );
        assert_eq!(
            outside_root(&json!({"paths": ["a.mp4", "/w/b.mp4", "/x/c.mp4"]}), &o),
            Some("/x/c.mp4")
        );
        assert_eq!(outside_root(&json!({"path": "rel.fcproj"}), &o), None);
        assert_eq!(
            absolute_params(json!({"path": "out.mp4", "paths": ["a.mov"], "x": 1}), &o),
            json!({"path": "/w/out.mp4", "paths": ["/w/a.mov"], "x": 1})
        );
    }

    #[test]
    fn places_written_files() {
        let o = opts();
        assert_eq!(written_to(&o, "/w/out.mp4", None), "/w/out.mp4");
        assert_eq!(written_to(&o, "/etc/x", None), "/etc/x");
        assert_eq!(
            written_to(&o, "/dropped/show.fcproj", Some("/w/p/a.fcproj")),
            "/w/p/show.fcproj"
        );
        assert_eq!(written_to(&o, "out.srt", None), "/w/out.srt");
    }

    #[test]
    fn answers_like_the_headless_server() {
        let list = json!([{"id": "file.open", "label": "Open…", "enabled": true}, {"id": "timeline.razor", "label": "Razor", "enabled": false}]);
        assert_eq!(
            filter_commands(&list, Some("RAZ"), false)
                .as_array()
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(
            filter_commands(&list, None, true).as_array().map(Vec::len),
            Some(1)
        );
        assert!((render_scale(960, 1920, 1080) - 0.5).abs() < 1e-6);
        assert!((render_scale(4000, 1920, 1080) - 1.0).abs() < 1e-6);
        assert!(
            waits("file.exportMedia", &json!({"wait": true}))
                && !waits("file.exportMedia", &json!({}))
        );
        let jobs = json!([{"id": 3, "finished": false}, {"id": 4, "finished": true, "result": {"path": "/w/o.mp4"}}]);
        assert_eq!(finished_job(&jobs, 3), None);
        assert_eq!(
            finished_job(&jobs, 4),
            Some(Ok(json!({"path": "/w/o.mp4"})))
        );
        assert!(matches!(finished_job(&jobs, 9), Some(Err(_))));
        let v: Value = serde_json::from_str(&png_reply(&json!(2), "iVBOR", "rendered frame"))
            .unwrap_or_default();
        assert_eq!(v["result"]["content"][1]["text"], json!("rendered frame"));
    }
}
