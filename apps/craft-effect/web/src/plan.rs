//! The interface's decisions, apart from the browser: which files an agent's call reads before
//! it runs (a project and the footage it names, footage to import), which paths it may not
//! write, and where a file the engine writes goes.

use std::collections::HashSet;

use craft_web_host::mcp::ToolCall;
use craft_web_host::{Options, extension, file_name, parent};
use serde_json::{Value, json};

/// EffectCraft's project file.
pub const PROJECT: &str = "ecproj";

/// The absolute path of a path stored in the project file `project` (relative: from its folder).
pub fn stored_path(stored: &str, project: &str) -> String {
    if craft_web_host::is_absolute(stored) {
        stored.to_owned()
    } else {
        format!(
            "{}/{}",
            parent(project).trim_end_matches('/'),
            stored.trim_start_matches("./")
        )
    }
}

/// The footage files a project file's text names: strings under a key `path` or ending in
/// `Path` that look like files, as stored and resolved, each once, the project left out (the
/// engine may look a relative one up as stored, so the interface puts it under both).
pub fn footage_paths(text: &str, project: &str) -> Result<Vec<(String, String)>, String> {
    let v: Value = serde_json::from_str(text)
        .map_err(|e| format!("{project}: not an EffectCraft project: {e}"))?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    walk(&v, &mut |key, s| {
        if (key == "path" || key.ends_with("Path")) && !extension(s).is_empty() {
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
                match x {
                    Value::String(s) => f(k, s),
                    _ => walk(x, f),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| walk(x, f)),
        _ => {}
    }
}

/// The engine commands a tool call runs, as (id, params), for the tools that name files.
pub fn commands_of(call: &ToolCall) -> Vec<(String, Value)> {
    let a = &call.arguments;
    let one = |v: &Value| -> Option<(String, Value)> {
        let id = v
            .get("id")
            .or_else(|| v.get("command"))?
            .as_str()?
            .to_owned();
        let p = v
            .get("params")
            .cloned()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        Some((id, p))
    };
    match call.name.as_str() {
        "open_project" => vec![("file.open".to_owned(), a.clone())],
        "save_project" => vec![("file.saveAs".to_owned(), a.clone())],
        "command_run" | "execute_command" => one(a).into_iter().collect(),
        "command_batch" | "batch" => a
            .get("steps")
            .or_else(|| a.get("calls"))
            .or_else(|| a.get("commands"))
            .and_then(Value::as_array)
            .map(|s| s.iter().filter_map(one).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Commands that read the files their `path` / `paths` name.
const READS: &[&str] = &[
    "file.open",
    "file.import",
    "file.importMultiple",
    "file.importProject",
    "file.importLottie",
    "file.importTimeline",
];

/// What a call reads before it runs: projects (with their footage) and other files.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Reads {
    pub projects: Vec<String>,
    pub files: Vec<String>,
}

fn paths(p: &Value, opts: &Options) -> Vec<String> {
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
    out.extend(
        p.get("path")
            .and_then(Value::as_str)
            .map(|s| opts.resolve(s)),
    );
    out
}

pub fn reads(call: &ToolCall, opts: &Options) -> Reads {
    let mut r = Reads::default();
    for (id, p) in commands_of(call) {
        if !READS.contains(&id.as_str()) {
            continue;
        }
        for path in paths(&p, opts) {
            if extension(&path) == PROJECT {
                r.projects.push(path);
            } else {
                r.files.push(path);
            }
        }
    }
    r
}

/// A path a call's commands name outside the workspace root, if any (the headless backend is
/// confined to the root; the editor would take such a path as its file before the write fails).
pub fn outside_root(call: &ToolCall, opts: &Options) -> Option<String> {
    let root = format!("{}/", opts.root.trim_end_matches('/'));
    let mut all: Vec<String> = commands_of(call)
        .iter()
        .flat_map(|(_, p)| paths(p, opts))
        .collect();
    all.extend(paths(&call.arguments, opts));
    all.into_iter().find(|p| !p.starts_with(&root))
}

/// Whether a call opens a project (the editor then finds its footage, [`crate`]'s `find_footage`).
pub fn opens_project(call: &ToolCall) -> bool {
    commands_of(call)
        .iter()
        .any(|(id, p)| (id == "file.open" || id == "file.importProject") && p.get("path").is_some())
}

/// Whether a call runs a script: the headless backend refuses scripts while its file access is
/// confined to the workspace (always, in LoAgent), and so does the editor, with the same words.
pub fn runs_script(call: &ToolCall) -> bool {
    call.name == "run_script"
        || commands_of(call)
            .iter()
            .any(|(id, _)| id.starts_with("script."))
}

/// The headless backend's answer to a script.
pub const NO_SCRIPTS: &str = "`script.run` is not available while file access is confined (--automation-read-root/--automation-write-root)";

/// Paths in a tool call's arguments made absolute (from the workspace root, where the headless
/// backend runs): `path`, `paths`, and the same in `params` and in each step.
pub fn absolute_args(mut a: Value, opts: &Options) -> Value {
    fn fix(v: &mut Value, opts: &Options) {
        if let Some(s) = v.get("path").and_then(Value::as_str) {
            v["path"] = json!(opts.resolve(s));
        }
        if let Some(arr) = v.get("paths").and_then(Value::as_array) {
            let abs: Vec<Value> = arr
                .iter()
                .map(|x| x.as_str().map_or(x.clone(), |s| json!(opts.resolve(s))))
                .collect();
            v["paths"] = json!(abs);
        }
        if let Some(p) = v.get_mut("params").filter(|p| p.is_object()) {
            fix(p, opts);
        }
    }
    fix(&mut a, opts);
    for key in ["steps", "calls", "commands"] {
        if let Some(steps) = a.get_mut(key).and_then(Value::as_array_mut) {
            for s in steps {
                fix(s, opts);
            }
        }
    }
    a
}

/// Where a file the engine wrote at `path` goes: an absolute workspace path stays; a path of the
/// browser's own table (`/name`, from the editor's save dialog stand-in) goes next to the
/// project, or in the root.
pub fn written_to(opts: &Options, path: &str, project: Option<&str>) -> String {
    let root = format!("{}/", opts.root.trim_end_matches('/'));
    if path.starts_with(&root) {
        path.to_owned()
    } else {
        opts.save_path(project, file_name(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> Options {
        Options::parse(&json!({"api": "http://127.0.0.1:1", "token": "t", "app": "craft-effect", "root": "/w"}))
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
    fn finds_footage_and_reads() {
        let text = json!({"items": [{"footage": {"path": "media/a.mov"}}, {"footage": {"path": "/w/b.png"}}, {"name": "Comp"}]}).to_string();
        assert_eq!(
            footage_paths(&text, "/w/p/x.ecproj").unwrap_or_default(),
            vec![
                ("media/a.mov".to_owned(), "/w/p/media/a.mov".to_owned()),
                ("/w/b.png".to_owned(), "/w/b.png".to_owned())
            ]
        );
        let o = opts();
        assert_eq!(
            reads(&call("open_project", json!({"path": "p/x.ecproj"})), &o).projects,
            vec!["/w/p/x.ecproj".to_owned()]
        );
        assert_eq!(
            reads(&call("open_project", json!({"demo": true})), &o),
            Reads::default()
        );
        assert_eq!(
            reads(
                &call(
                    "command_run",
                    json!({"id": "file.import", "params": {"paths": ["a.png"]}})
                ),
                &o
            )
            .files,
            vec!["/w/a.png".to_owned()]
        );
        assert_eq!(
            reads(&call("save_project", json!({"path": "new.ecproj"})), &o),
            Reads::default()
        );
        assert_eq!(
            reads(
                &call(
                    "command_batch",
                    json!({"steps": [{"id": "file.open", "params": {"path": "/w/y.ecproj"}}]})
                ),
                &o
            )
            .projects,
            vec!["/w/y.ecproj".to_owned()]
        );
    }

    #[test]
    fn keeps_to_the_workspace() {
        let o = opts();
        assert!(opens_project(&call(
            "open_project",
            json!({"path": "x.ecproj"})
        )));
        assert!(!opens_project(&call("open_project", json!({"new": true}))));
        assert!(runs_script(&call("run_script", json!({"code": "1"}))));
        assert!(runs_script(&call(
            "command_run",
            json!({"id": "script.run", "params": {}})
        )));
        assert!(!runs_script(&call(
            "command_run",
            json!({"id": "layer.newText"})
        )));
        assert_eq!(
            outside_root(&call("save_project", json!({"path": "/etc/x.ecproj"})), &o),
            Some("/etc/x.ecproj".into())
        );
        assert_eq!(
            outside_root(&call("render_frame", json!({"path": "/tmp/f.png"})), &o),
            Some("/tmp/f.png".into())
        );
        assert_eq!(
            outside_root(&call("save_project", json!({"path": "x.ecproj"})), &o),
            None
        );
        assert_eq!(
            absolute_args(
                json!({"id": "file.import", "params": {"paths": ["a.png"]}}),
                &o
            ),
            json!({"id": "file.import", "params": {"paths": ["/w/a.png"]}})
        );
        assert_eq!(written_to(&o, "/w/p/x.ecproj", None), "/w/p/x.ecproj");
        assert_eq!(
            written_to(&o, "/Untitled Project.ecproj", None),
            "/w/Untitled Project.ecproj"
        );
        assert_eq!(
            written_to(&o, "/out.mp4", Some("/w/p/x.ecproj")),
            "/w/p/out.mp4"
        );
    }
}
