//! The interface's decisions, apart from the browser (tested natively): which files an agent's
//! call reads first, where the files CADCraft hands over are written, and the screenshot reply.

use craft_web_host::mcp::ToolCall;
use craft_web_host::{Options, file_name, parent};
use serde_json::{Value, json};

/// Engine commands that read the file their `path` names; in the browser they take its bytes
/// as `data` (base64) instead.
pub const READS_DATA: &[&str] = &["open", "import", "script", "appload"];

/// Engine commands that write a file: CADCraft hands its bytes to the host (the deliver hook),
/// which writes them where the call said.
pub const WRITES: &[&str] = &[
    "qsave",
    "save",
    "saveas",
    "export",
    "plot",
    "exportpdf",
    "tableexport",
    "wblock",
];

/// The command and params of an `engine.execute` call.
pub fn command(params: &Value) -> Option<(&str, &Value)> {
    let c = params.get("command")?.as_str()?;
    Some((c, params.get("params").unwrap_or(&Value::Null)))
}

/// The workspace files a tool call reads (absolute), fetched through loagentd before it runs.
pub fn reads(call: &ToolCall, opts: &Options) -> Vec<String> {
    let a = &call.arguments;
    let path = match call.name.as_str() {
        "open" => a.get("path"),
        "execute" => match a.get("command").and_then(Value::as_str) {
            Some(c) if READS_DATA.contains(&c) => a.get("params").and_then(|p| p.get("path")),
            _ => None,
        },
        _ => None,
    };
    path.and_then(Value::as_str)
        .map(|p| vec![opts.resolve(p)])
        .unwrap_or_default()
}

/// Where the files a control call delivers go: the path it names (absolute), or for a save
/// without one the drawing's own file. `None` when it writes nothing, or leaves the place to
/// [`route`] (a save of a drawing with no file).
pub fn target(method: &str, params: &Value, file: Option<&str>, opts: &Options) -> Option<String> {
    let (writes, p) = match method {
        "app.save" => (true, params),
        "engine.execute" => match command(params) {
            Some((c, p)) => (WRITES.contains(&c), p),
            None => (false, params),
        },
        _ => (false, params),
    };
    if !writes {
        return None;
    }
    match p.get("path").and_then(Value::as_str) {
        Some(path) => Some(opts.resolve(path)),
        None => file.map(str::to_owned),
    }
}

/// Whether `path` (absolute) lies in the workspace `root`. A save there is refused before it
/// runs: CADCraft takes the new name as the drawing's file as soon as the bytes are handed over,
/// before loagentd could refuse to write them.
pub fn inside(root: &str, path: &str) -> bool {
    let root = root.trim_end_matches('/');
    path.strip_prefix(root)
        .is_some_and(|rest| rest.starts_with('/') && !rest.split('/').any(|c| c == ".."))
}

/// Where the `index`th file delivered during a call aimed at `target` goes: the first at the
/// target, the others (a plot of several layouts) next to it under their own names.
pub fn placed(target: &str, index: usize, name: &str) -> String {
    if index == 0 {
        target.to_owned()
    } else {
        let dir = parent(target);
        format!("{}/{}", dir.trim_end_matches('/'), file_name(name))
    }
}

/// Where a file CADCraft delivered outside an agent's call (the user's QSAVE, SAVEAS, EXPORT …)
/// goes: the drawing's own file when the name is its name, else next to it, or in the folder of
/// the last drawing opened, or in the workspace root.
pub fn route(opts: &Options, name: &str, file: Option<&str>, last_dir: Option<&str>) -> String {
    let name = file_name(name);
    if let Some(f) = file
        && craft_web_host::is_absolute(f)
    {
        if file_name(f) == name {
            return f.to_owned();
        }
        return opts.save_path(Some(f), name);
    }
    let dir = last_dir.unwrap_or(&opts.root);
    format!("{}/{name}", dir.trim_end_matches('/'))
}

/// A drawing's file as CADCraft keeps it, made absolute: SAVEAS with a bare name leaves
/// `name.dxf`, which [`route`] put in `last_dir` (or the root).
pub fn absolute(opts: &Options, path: &str, last_dir: Option<&str>) -> String {
    if craft_web_host::is_absolute(path) {
        path.to_owned()
    } else {
        route(opts, path, None, last_dir)
    }
}

/// CADCraft's interface languages from LoAgent's (`zh-hans` → `zh`).
pub fn language(code: &str) -> String {
    let code = code.to_ascii_lowercase();
    match code.split(['-', '_']).next() {
        Some("zh") => "zh".into(),
        Some(lang) => lang.into(),
        None => code,
    }
}

/// The `screenshot` tool's answer: the PNG and its size, as cadcraft-mcp's `ui.screenshot`
/// describes it (`path` when it was also written to a file).
pub fn screenshot_info(width: usize, height: usize, path: Option<&str>) -> Value {
    let mut info = json!({"width": width, "height": height});
    if let Some(p) = path {
        info["path"] = json!(p);
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> Options {
        Options::parse(&json!({"api": "http://x", "token": "t", "app": "craft-cad", "root": "/w"}))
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
            reads(&call("open", json!({"path": "a.dxf"})), &o),
            ["/w/a.dxf"]
        );
        assert_eq!(
            reads(
                &call(
                    "execute",
                    json!({"command": "import", "params": {"path": "/w/b.svg"}})
                ),
                &o
            ),
            ["/w/b.svg"]
        );
        assert!(
            reads(
                &call(
                    "execute",
                    json!({"command": "export", "params": {"path": "x.pdf"}})
                ),
                &o
            )
            .is_empty()
        );
        assert!(reads(&call("save", json!({"path": "a.dxf"})), &o).is_empty());
    }

    #[test]
    fn writes_where_the_call_says() {
        let o = opts();
        let file = Some("/w/plans/a.dxf");
        assert_eq!(target("app.save", &json!({}), file, &o).as_deref(), file);
        assert_eq!(
            target("app.save", &json!({"path": "b.dwg"}), file, &o).as_deref(),
            Some("/w/b.dwg")
        );
        assert_eq!(target("app.save", &json!({}), None, &o), None);
        assert_eq!(
            target(
                "engine.execute",
                &json!({"command": "export", "params": {"path": "/w/a.pdf"}}),
                file,
                &o
            )
            .as_deref(),
            Some("/w/a.pdf")
        );
        assert_eq!(
            target(
                "engine.execute",
                &json!({"command": "line", "params": {}}),
                file,
                &o
            ),
            None
        );
        assert_eq!(target("drawing.inspect", &json!({}), file, &o), None);
        assert!(inside("/w", "/w/a/b.dxf"));
        assert!(!inside("/w", "/wx/b.dxf"));
        assert!(!inside("/w/", "/w/../etc/b.dxf"));
        assert!(!inside("/w", "/tmp/b.dxf"));
        assert_eq!(placed("/w/a.pdf", 0, "a.pdf"), "/w/a.pdf");
        assert_eq!(placed("/w/a.pdf", 1, "a-Layout2.pdf"), "/w/a-Layout2.pdf");
    }

    #[test]
    fn routes_the_users_saves() {
        let o = opts();
        let file = Some("/w/plans/a.dxf");
        assert_eq!(route(&o, "a.dxf", file, None), "/w/plans/a.dxf");
        assert_eq!(route(&o, "a.pdf", file, None), "/w/plans/a.pdf");
        assert_eq!(
            route(&o, "Drawing1.dxf", None, Some("/w/plans")),
            "/w/plans/Drawing1.dxf"
        );
        assert_eq!(
            route(&o, "Drawing1.dxf", Some("Drawing1.dxf"), None),
            "/w/Drawing1.dxf"
        );
        assert_eq!(absolute(&o, "b.dxf", Some("/w/plans")), "/w/plans/b.dxf");
        assert_eq!(absolute(&o, "/w/c.dxf", None), "/w/c.dxf");
    }

    #[test]
    fn maps_languages() {
        assert_eq!(language("zh-hans"), "zh");
        assert_eq!(language("en"), "en");
        assert_eq!(language("pt-BR"), "pt");
    }
}
