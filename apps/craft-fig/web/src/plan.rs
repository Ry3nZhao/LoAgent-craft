//! The interface's decisions, apart from the browser (tested natively): which files an agent's
//! call reads first, and how FigCraft's saves are named.

use craft_web_host::mcp::ToolCall;
use craft_web_host::{Options, extension, file_name};
use serde_json::Value;

/// Where a file FigCraft handed over goes, and whether it becomes the document's file.
#[derive(Debug, PartialEq, Eq)]
pub enum Save {
    /// The document's Save: its `.figcraft` bytes, back to its file.
    InPlace(String),
    /// A document without a file, saved: the new file becomes its file.
    Becomes(String),
    /// Anything else (exports): next to the document.
    Copy(String),
}

/// Where the file `name` FigCraft handed over goes. FigCraft names a document's Save after the
/// document (its name inside the file, not the file's), so any `.figcraft` file it hands over
/// for a document with a workspace `file` is that document's Save.
pub fn route(opts: &Options, name: &str, file: Option<&str>, last_dir: Option<&str>) -> Save {
    let name = file_name(name);
    let native = extension(name) == "figcraft";
    match file {
        Some(f) if native => Save::InPlace(f.to_owned()),
        Some(f) => Save::Copy(opts.save_path(Some(f), name)),
        None => {
            let dir = last_dir.unwrap_or(&opts.root);
            let path = format!("{}/{name}", dir.trim_end_matches('/'));
            if native {
                Save::Becomes(path)
            } else {
                Save::Copy(path)
            }
        }
    }
}

/// Engine commands that read the file their `path` names; in the browser they take its bytes as
/// `data` (base64) and `name` instead.
pub const READS_DATA: &[&str] = &[
    "file.open",
    "file.import",
    "file.placeImage",
    "file.recover",
];

/// Engine commands that write the file their `path` names; in the browser they return it as
/// `data`, which the host writes.
pub const WRITES_DATA: &[&str] = &["file.export", "file.exportFramesPdf"];

/// The workspace files a tool call reads (absolute), fetched through loagentd before it runs.
pub fn reads(call: &ToolCall, opts: &Options) -> Vec<String> {
    let a = &call.arguments;
    let path = match call.name.as_str() {
        "open_file" => a.get("path"),
        "run_command" => match a.get("command").and_then(Value::as_str) {
            Some(c) if READS_DATA.contains(&c) => a.get("params").and_then(|p| p.get("path")),
            _ => None,
        },
        _ => None,
    };
    let mut paths: Vec<String> = path
        .and_then(Value::as_str)
        .map(|p| vec![opts.resolve(p)])
        .unwrap_or_default();
    // `batch` steps that open or import files.
    if call.name == "batch"
        && let Some(steps) = a.get("steps").and_then(Value::as_array)
    {
        for s in steps {
            if let Some(c) = s.get("command").and_then(Value::as_str)
                && READS_DATA.contains(&c)
                && let Some(p) = s
                    .get("params")
                    .and_then(|p| p.get("path"))
                    .and_then(Value::as_str)
            {
                paths.push(opts.resolve(p));
            }
        }
    }
    paths
}

/// Whether a workspace file is a FigCraft document its saves can go back to.
pub fn is_document(path: &str) -> bool {
    craft_web_host::extension(path) == "figcraft"
}

/// The path a FigCraft save writes: `.figcraft` added to a path without an extension, as the
/// engine does.
pub fn save_path(path: &str) -> String {
    if craft_web_host::extension(path).is_empty() {
        format!("{path}.figcraft")
    } else {
        path.to_owned()
    }
}

/// FigCraft's interface languages from LoAgent's (`zh-hans` → `zh-Hans`).
pub fn language(code: &str) -> String {
    let mut parts = code.split(['-', '_']);
    let lang = parts.next().unwrap_or_default().to_ascii_lowercase();
    match parts.next() {
        Some(script) if script.len() == 4 => {
            let mut s = script.to_ascii_lowercase();
            s[..1].make_ascii_uppercase();
            format!("{lang}-{s}")
        }
        Some(region) => format!("{lang}-{}", region.to_ascii_uppercase()),
        None => lang,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opts() -> Options {
        Options::parse(&json!({"api": "http://x", "token": "t", "app": "craft-fig", "root": "/w"}))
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
    fn reads_the_files_calls_open() {
        let o = opts();
        assert_eq!(
            reads(&call("open_file", json!({"path": "a.figcraft"})), &o),
            ["/w/a.figcraft"]
        );
        assert_eq!(
            reads(
                &call(
                    "run_command",
                    json!({"command": "file.placeImage", "params": {"path": "/w/p.png"}})
                ),
                &o
            ),
            ["/w/p.png"]
        );
        assert_eq!(
            reads(
                &call(
                    "batch",
                    json!({"steps": [{"command": "file.import", "params": {"path": "i.svg"}}, {"command": "node.create"}]})
                ),
                &o
            ),
            ["/w/i.svg"]
        );
        assert!(reads(&call("export", json!({"path": "x.png"})), &o).is_empty());
    }

    #[test]
    fn routes_what_figcraft_hands_over() {
        let o = opts();
        let f = Some("/w/d/a.figcraft");
        assert_eq!(
            route(&o, "Ridgeline.figcraft", f, None),
            Save::InPlace("/w/d/a.figcraft".into())
        );
        assert_eq!(
            route(&o, "Frame 1.png", f, None),
            Save::Copy("/w/d/Frame 1.png".into())
        );
        assert_eq!(
            route(&o, "Untitled.figcraft", None, Some("/w/d")),
            Save::Becomes("/w/d/Untitled.figcraft".into())
        );
        assert_eq!(
            route(&o, "x.svg", None, None),
            Save::Copy("/w/x.svg".into())
        );
    }

    #[test]
    fn names_saves_and_languages() {
        assert!(is_document("/w/a.figcraft"));
        assert!(!is_document("/w/a.fig"));
        assert_eq!(save_path("/w/a"), "/w/a.figcraft");
        assert_eq!(save_path("/w/a.figcraft"), "/w/a.figcraft");
        assert_eq!(language("zh-hans"), "zh-Hans");
        assert_eq!(language("pt-br"), "pt-BR");
        assert_eq!(language("en"), "en");
    }
}
