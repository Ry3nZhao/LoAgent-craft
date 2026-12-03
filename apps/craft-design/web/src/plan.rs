//! The interface's decisions, apart from the browser (tested natively): which files an agent's
//! call reads first, and where the files DesignCraft hands over go.

use craft_web_host::mcp::ToolCall;
use craft_web_host::{Options, extension, file_name, parent};
use serde_json::Value;

/// Engine commands that read the file their `path` names; in the browser they take its bytes as
/// `base64` (and `name`) instead.
pub const READS_DATA: &[&str] = &["file.open", "file.place", "place.load"];

/// Engine commands that write the file their `path` names; without one they return it, as
/// `base64` or `text`, which the host writes.
pub const WRITES_DATA: &[&str] = &[
    "file.exportPdf",
    "file.exportEpub",
    "file.exportFixedEpub",
    "file.printBooklet",
    "file.exportPptx",
    "file.exportIdml",
    "file.exportHtml",
    "file.exportText",
];

/// The workspace files a tool call reads (absolute), fetched through loagentd before it runs.
pub fn reads(call: &ToolCall, opts: &Options) -> Vec<String> {
    let a = &call.arguments;
    let mut out = Vec::new();
    let mut add = |p: Option<&Value>| {
        if let Some(p) = p.and_then(Value::as_str) {
            out.push(opts.resolve(p));
        }
    };
    match call.name.as_str() {
        "open_document" | "place_image" => add(a.get("path")),
        "execute" | "batch" => {
            let steps: Vec<&Value> = match a.get("steps").and_then(Value::as_array) {
                Some(steps) => steps.iter().collect(),
                None => vec![a],
            };
            for s in steps {
                let command = s.get("command").and_then(Value::as_str).unwrap_or_default();
                if READS_DATA.contains(&command) {
                    add(s.get("params").and_then(|p| p.get("path")));
                }
            }
        }
        _ => {}
    }
    out
}

/// Whether `path` (absolute) lies in the workspace `root`.
pub fn inside(root: &str, path: &str) -> bool {
    let root = root.trim_end_matches('/');
    path.strip_prefix(root)
        .is_some_and(|rest| rest.starts_with('/') && !rest.split('/').any(|c| c == ".."))
}

/// Where a file DesignCraft hands over goes, and whether it becomes the document's file.
#[derive(Debug, PartialEq, Eq)]
pub enum Save {
    /// The document's Save: its `.designcraft` bytes, back to its file.
    InPlace(String),
    /// A document without a file, saved: the new file becomes its file.
    Becomes(String),
    /// Anything else (exports): next to the document.
    Copy(String),
}

/// Where the file `name` goes. DesignCraft's Save in the browser hands over
/// `<the document's title>.designcraft`, and its title need not be the file's name: any
/// `.designcraft` file it hands over for a document with a workspace `file` is that document's
/// Save. Its exports hand over a bare name too.
pub fn route(opts: &Options, name: &str, file: Option<&str>, last_dir: Option<&str>) -> Save {
    if craft_web_host::is_absolute(name) {
        return Save::Copy(name.to_owned());
    }
    let name = file_name(name);
    let native = extension(name) == "designcraft";
    match file {
        Some(f) if native && is_document(f) => Save::InPlace(f.to_owned()),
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

/// Whether a workspace file is a document DesignCraft's Save can go back to.
pub fn is_document(path: &str) -> bool {
    extension(path) == "designcraft"
}

/// The folder of a path.
pub fn dir(path: &str) -> String {
    parent(path).to_owned()
}

/// DesignCraft's interface languages from LoAgent's (`zh-hans` → `zh`).
pub fn language(code: &str) -> String {
    let code = code.to_ascii_lowercase().replace('_', "-");
    match code.split('-').next() {
        Some("zh") => "zh".into(),
        _ if code == "pt-br" => code,
        Some(lang) => lang.into(),
        None => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opts() -> Options {
        Options::parse(
            &json!({"api": "http://x", "token": "t", "app": "craft-design", "root": "/w"}),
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
    fn reads_the_files_calls_open() {
        let o = opts();
        assert_eq!(
            reads(&call("open_document", json!({"path": "a.idml"})), &o),
            ["/w/a.idml"]
        );
        assert_eq!(
            reads(&call("place_image", json!({"path": "/w/p.png"})), &o),
            ["/w/p.png"]
        );
        assert_eq!(
            reads(
                &call(
                    "batch",
                    json!({"steps": [{"command": "file.place", "params": {"path": "q.jpg"}}]})
                ),
                &o
            ),
            ["/w/q.jpg"]
        );
        assert!(
            reads(
                &call(
                    "execute",
                    json!({"command": "file.exportPdf", "params": {"path": "a.pdf"}})
                ),
                &o
            )
            .is_empty()
        );
    }

    #[test]
    fn routes_what_designcraft_hands_over() {
        let o = opts();
        let f = Some("/w/d/a.designcraft");
        assert_eq!(
            route(&o, "Spring.designcraft", f, None),
            Save::InPlace("/w/d/a.designcraft".into())
        );
        assert_eq!(
            route(&o, "Spring.pdf", f, None),
            Save::Copy("/w/d/Spring.pdf".into())
        );
        assert_eq!(
            route(&o, "Spring.designcraft", Some("/w/d/a.idml"), None),
            Save::Copy("/w/d/Spring.designcraft".into())
        );
        assert_eq!(
            route(&o, "Untitled.designcraft", None, Some("/w/d")),
            Save::Becomes("/w/d/Untitled.designcraft".into())
        );
        assert_eq!(
            route(&o, "/w/x.png", f, None),
            Save::Copy("/w/x.png".into())
        );
        assert!(inside("/w", "/w/a"));
        assert!(!inside("/w", "/tmp/a"));
        assert_eq!(language("zh-hans"), "zh");
        assert_eq!(language("pt-BR"), "pt-br");
    }
}
