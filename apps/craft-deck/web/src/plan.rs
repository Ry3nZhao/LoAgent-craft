//! What the host decides on its own, apart from the editor: which files an agent's call needs
//! read before it runs, and how DeckCraft names what it saves.

use craft_web_host::mcp::{self, ToolCall};
use craft_web_host::saves::Naming;
use craft_web_host::{Options, extension, file_name, parent};
use serde_json::Value;

/// Engine commands that read a file named by `path` and take the same file as `data` (base64)
/// plus `name`. In the browser the engine cannot read paths: the host reads the file through
/// loagentd and passes its bytes instead.
pub const READS_DATA: &[&str] = &[
    "insert.picture",
    "insert.audio",
    "insert.video",
    "picture.change",
    "transition.sound",
    "slide.reuseList",
    "slide.reuse",
    "smartArt.picture",
    "design.browseTheme",
    "review.compare",
];

/// Extensions of the presentations DeckCraft opens and saves back to (the engine keeps the file
/// of these; an outline it imports has no file to save to).
const PRESENTATIONS: &[&str] = &["pptx", "potx", "ppsx", "deckcraft", "slidecraft"];

/// Whether `path` names a presentation DeckCraft saves back to.
pub fn is_presentation(path: &str) -> bool {
    PRESENTATIONS.contains(&extension(path).as_str())
}

/// The file an engine command reads, if it reads one by path.
fn command_reads<'a>(command: &str, params: &'a Value) -> Option<&'a str> {
    if command != "file.open" && !READS_DATA.contains(&command) {
        return None;
    }
    if params.get("data").is_some() {
        return None;
    }
    params.get("path").and_then(Value::as_str)
}

/// The files `call` reads (absolute, each once), which the host reads through loagentd before
/// the call runs.
pub fn reads(call: &ToolCall, opts: &Options) -> Vec<String> {
    let a = &call.arguments;
    let empty = Value::Null;
    let mut paths: Vec<&str> = Vec::new();
    match call.name.as_str() {
        "open_presentation" => paths.extend(command_reads("file.open", a)),
        "insert_picture" => paths.extend(command_reads("insert.picture", a)),
        "run_command" => {
            if let Some(c) = a.get("command").and_then(Value::as_str) {
                paths.extend(command_reads(c, a.get("params").unwrap_or(&empty)));
            }
        }
        "batch" => {
            for c in a
                .get("commands")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                if let Some(id) = c.get("command").and_then(Value::as_str) {
                    paths.extend(command_reads(id, c.get("params").unwrap_or(&empty)));
                }
            }
        }
        "call_app" => {
            let p = a.get("params").unwrap_or(&empty);
            match a.get("method").and_then(Value::as_str) {
                Some("engine.execute" | "ui.menu.invoke" | "command") => {
                    if let Some(c) = p.get("command").or(p.get("id")).and_then(Value::as_str) {
                        paths.extend(command_reads(c, p.get("params").unwrap_or(&empty)));
                    }
                }
                Some("app.open") => paths.extend(command_reads("file.open", p)),
                _ => {}
            }
        }
        _ => {}
    }
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        let p = opts.resolve(p);
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// How DeckCraft names what it saves (`craft_web_host::saves::route`): in the browser its Save of
/// a presentation without a path is "download `<title>.deckcraft`", which is how Ctrl+S, the Save
/// button and the close dialog's Save reach the host, so that name means "save it" (a `.pptx`
/// stays a `.pptx`).
pub const NAMING: Naming = Naming {
    native: "deckcraft",
    documents: PRESENTATIONS,
};

/// What the window's file picker offers for each of DeckCraft's purposes (as its web build
/// filters the browser's picker).
pub fn picker_extensions(purpose: &str) -> &'static [&'static str] {
    match purpose {
        "picture" => &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"],
        "audio" => &[
            "wav", "mp3", "m4a", "aac", "flac", "ogg", "opus", "aif", "aiff",
        ],
        "video" => &["mp4", "m4v", "mov", "webm"],
        _ => &["deckcraft", "pptx", "potx", "ppsx", "txt", "md"],
    }
}

/// The reply to an agent's `screenshot` call from the app's answer to `ui.screenshot`, as
/// deckcraft-mcp words it: the PNG and its size.
pub fn screenshot_reply(id: &Value, answer: &Value) -> String {
    let r = &answer["result"];
    let ok = answer.get("ok").and_then(Value::as_bool) == Some(true);
    match r.get("base64").and_then(Value::as_str) {
        Some(png) if ok && !png.is_empty() => mcp::image_reply(
            id,
            png,
            &serde_json::json!({"width": r["width"], "height": r["height"]}),
        ),
        _ if ok => mcp::tool_reply(id, "the screenshot carried no picture", true),
        _ => mcp::tool_reply(
            id,
            answer
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("the screenshot failed"),
            true,
        ),
    }
}

/// The file the `n`-th (1-based) slide of a several-slide image export goes to, named as the
/// engine names them: `Deck.png` → `Deck1.png`, `Deck2.png`…
pub fn numbered(path: &str, n: usize, format: &str) -> String {
    let name = file_name(path);
    let (base, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i + 1..]),
        _ if name.is_empty() => ("Slide", format),
        _ => (name, format),
    };
    let dir = parent(path);
    let sep = if dir.ends_with('/') { "" } else { "/" };
    format!("{dir}{sep}{base}{n}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opts() -> Options {
        Options::parse(&json!({
            "api": "http://127.0.0.1:1", "token": "t", "app": "craft-deck", "root": "/w"
        }))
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
    fn finds_the_files_a_call_reads() {
        let o = opts();
        assert_eq!(
            reads(&call("open_presentation", json!({"path": "a.pptx"})), &o),
            ["/w/a.pptx"]
        );
        assert_eq!(
            reads(
                &call("insert_picture", json!({"path": "/w/p.png", "x": 1})),
                &o
            ),
            ["/w/p.png"]
        );
        assert!(reads(&call("insert_picture", json!({"data": "AAAA"})), &o).is_empty());
        assert_eq!(
            reads(
                &call(
                    "run_command",
                    json!({"command": "slide.reuse", "params": {"path": "b.pptx"}})
                ),
                &o
            ),
            ["/w/b.pptx"]
        );
        // A command with a `path` that is not a file it reads.
        assert!(
            reads(
                &call(
                    "run_command",
                    json!({"command": "insert.link", "params": {"action": "program", "path": "/bin/x"}})
                ),
                &o
            )
            .is_empty()
        );
        assert_eq!(
            reads(
                &call(
                    "batch",
                    json!({"commands": [
                        {"command": "insert.picture", "params": {"path": "p.png"}},
                        {"command": "slide.new"},
                        {"command": "insert.picture", "params": {"path": "/w/p.png"}},
                        {"command": "review.compare", "params": {"path": "r.pptx"}}
                    ]})
                ),
                &o
            ),
            ["/w/p.png", "/w/r.pptx"]
        );
        assert_eq!(
            reads(
                &call(
                    "call_app",
                    json!({"method": "app.open", "params": {"path": "c.deckcraft"}})
                ),
                &o
            ),
            ["/w/c.deckcraft"]
        );
        assert!(reads(&call("save_presentation", json!({"path": "a.pptx"})), &o).is_empty());
    }

    #[test]
    fn words_screenshots_like_deckcraft_mcp() {
        let ok: Value = serde_json::from_str(&screenshot_reply(
            &json!(4),
            &json!({"ok": true, "result": {"base64": "iVBOR", "width": 800, "height": 600}}),
        ))
        .unwrap_or_default();
        assert_eq!(ok["id"], json!(4));
        assert_eq!(ok["result"]["isError"], json!(false));
        assert_eq!(ok["result"]["content"][0]["data"], json!("iVBOR"));
        for (answer, text) in [
            (
                json!({"ok": false, "error": "the screenshot timed out"}),
                "the screenshot timed out",
            ),
            (
                json!({"ok": true, "result": {"width": 1}}),
                "the screenshot carried no picture",
            ),
        ] {
            let v: Value =
                serde_json::from_str(&screenshot_reply(&json!(5), &answer)).unwrap_or_default();
            assert_eq!(v["result"]["isError"], json!(true), "{answer}");
            assert_eq!(v["result"]["content"][0]["text"], json!(text));
        }
    }

    #[test]
    fn numbers_image_exports_like_the_engine() {
        assert_eq!(numbered("/w/Deck.png", 2, "png"), "/w/Deck2.png");
        assert_eq!(numbered("/w/Deck", 1, "jpeg"), "/w/Deck1.jpeg");
        assert_eq!(numbered("/Deck.JPG", 3, "jpeg"), "/Deck3.JPG");
    }

    #[test]
    fn knows_presentations() {
        assert!(is_presentation("/w/a.PPTX"));
        assert!(is_presentation("a.deckcraft"));
        assert!(!is_presentation("a.md"));
        assert!(!is_presentation("a.pdf"));
    }
}
