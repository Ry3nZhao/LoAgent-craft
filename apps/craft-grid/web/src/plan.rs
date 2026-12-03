//! What the host decides on its own, apart from the editor: which files an agent's call needs
//! read before it runs, and how GridCraft names what it saves.

use craft_web_host::mcp::ToolCall;
use craft_web_host::saves::Naming;
use craft_web_host::{Options, extension};
use serde_json::Value;

/// The workbook formats GridCraft saves back to with nothing lost: a workbook opened from one
/// keeps it as its file (an import, a CSV or a decrypted copy has none, as in the engine).
const WORKBOOKS: &[&str] = &["xlsx", "xlsm", "xltx", "xltm"];

/// Whether `path` names a workbook GridCraft saves back to.
pub fn is_workbook(path: &str) -> bool {
    WORKBOOKS.contains(&extension(path).as_str())
}

/// How GridCraft names what it saves (`craft_web_host::saves::route`): in the browser its Save of
/// a workbook without a path is "download `<name>.xlsx`" (`file.saveBytes`), which is how Ctrl+S,
/// the Save button and Save As reach the host.
pub const NAMING: Naming = Naming {
    native: "xlsx",
    documents: WORKBOOKS,
};

/// How an engine command takes the bytes of the file it would read from `path`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bytes {
    /// `base64` (`file.open` with `name`, `insert.picture`).
    Base64,
    /// `text`, the file as UTF-8 (`data.fromTextCsv`, `data.getData`).
    Text,
}

/// The engine commands that read a file named by `path`, and how they take it instead.
pub fn reads_as(command: &str) -> Option<Bytes> {
    match command {
        "file.open" | "insert.picture" => Some(Bytes::Base64),
        "data.fromTextCsv" | "data.getData" => Some(Bytes::Text),
        _ => None,
    }
}

/// The file an engine command reads, if it reads one by path.
fn command_reads<'a>(command: &str, params: &'a Value) -> Option<&'a str> {
    reads_as(command)?;
    if params.get("base64").is_some() || params.get("text").is_some() {
        return None;
    }
    params.get("path").and_then(Value::as_str)
}

/// The files `call` reads (absolute, each once), which the host reads through loagentd before
/// the call runs.
pub fn reads(call: &ToolCall, opts: &Options) -> Vec<String> {
    let a = &call.arguments;
    let empty = Value::Null;
    let path = match call.name.as_str() {
        "open_workbook" => command_reads("file.open", a),
        "execute_command" => a
            .get("command")
            .and_then(Value::as_str)
            .and_then(|c| command_reads(c, a.get("params").unwrap_or(&empty))),
        _ => None,
    };
    path.map(|p| vec![opts.resolve(p)]).unwrap_or_default()
}

/// The file an export to `ext` writes: `path`, with the extension added when it lacks it, as the
/// engine does.
pub fn with_extension(path: &str, ext: &str) -> String {
    if path.ends_with(&format!(".{ext}")) {
        path.to_owned()
    } else {
        format!("{path}.{ext}")
    }
}

/// What the window's file picker offers for each of GridCraft's purposes (as its web build
/// filters the browser's picker).
pub fn picker_extensions(purpose: &str) -> &'static [&'static str] {
    match purpose {
        "picture" => &["png", "jpg", "jpeg"],
        _ => &[
            "xlsx", "xlsm", "xltx", "xltm", "xls", "xlsb", "ods", "csv", "tsv", "txt", "slk",
            "json",
        ],
    }
}

/// The picture in GridCraft's answer to `ui.screenshot` without a path: the PNG (base64) and
/// its size, or what went wrong.
pub fn screenshot_picture(answer: &Value) -> Result<(String, Value), String> {
    if answer.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(answer
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("the screenshot failed")
            .to_owned());
    }
    let r = &answer["result"];
    match r.get("base64").and_then(Value::as_str) {
        Some(png) if !png.is_empty() => Ok((
            png.to_owned(),
            serde_json::json!({"width": r["width"], "height": r["height"]}),
        )),
        _ => Err("the screenshot carried no picture".into()),
    }
}

/// The sheet an export names (`sheet`: its index or its name, any case) among `names`.
pub fn sheet_index(sheet: &Value, names: &[&str]) -> Result<usize, String> {
    if let Some(i) = sheet.as_u64() {
        let i = i as usize;
        return if i < names.len() {
            Ok(i)
        } else {
            Err(format!("no sheet {i}"))
        };
    }
    let name = sheet.as_str().ok_or("`sheet` is a sheet's index or name")?;
    names
        .iter()
        .position(|n| n.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("no sheet named {name:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opts() -> Options {
        Options::parse(&json!({
            "api": "http://127.0.0.1:1", "token": "t", "app": "craft-grid", "root": "/w"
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
            reads(&call("open_workbook", json!({"path": "a.xlsx"})), &o),
            ["/w/a.xlsx"]
        );
        assert_eq!(
            reads(
                &call(
                    "execute_command",
                    json!({"command": "insert.picture", "params": {"path": "/w/p.png"}})
                ),
                &o
            ),
            ["/w/p.png"]
        );
        assert_eq!(
            reads(
                &call(
                    "execute_command",
                    json!({"command": "data.fromTextCsv", "params": {"path": "d.csv"}})
                ),
                &o
            ),
            ["/w/d.csv"]
        );
        for none in [
            call(
                "execute_command",
                json!({"command": "insert.picture", "params": {"base64": "AA"}}),
            ),
            call(
                "execute_command",
                json!({"command": "file.save", "params": {"path": "x.xlsx"}}),
            ),
            call("save_workbook", json!({"path": "x.xlsx"})),
            call("set_cell", json!({"cell": "A1", "input": "1"})),
        ] {
            assert!(reads(&none, &o).is_empty(), "{none:?}");
        }
    }

    #[test]
    fn names_exports_and_sheets() {
        assert_eq!(with_extension("/w/a.csv", "csv"), "/w/a.csv");
        assert_eq!(with_extension("/w/a", "html"), "/w/a.html");
        let names = ["Sales", "Summary"];
        assert_eq!(sheet_index(&json!(1), &names), Ok(1));
        assert_eq!(sheet_index(&json!("summary"), &names), Ok(1));
        assert!(sheet_index(&json!(2), &names).is_err());
        assert!(sheet_index(&json!("Other"), &names).is_err());
    }

    #[test]
    fn reads_screenshot_answers() {
        assert_eq!(
            screenshot_picture(
                &json!({"ok": true, "result": {"base64": "iVBOR", "width": 3, "height": 2}})
            ),
            Ok(("iVBOR".into(), json!({"width": 3, "height": 2})))
        );
        assert_eq!(
            screenshot_picture(&json!({"ok": false, "error": "capture timed out"})),
            Err("capture timed out".into())
        );
        assert!(screenshot_picture(&json!({"ok": true, "result": {"width": 3}})).is_err());
    }

    #[test]
    fn knows_workbooks() {
        assert!(is_workbook("/w/a.XLSM"));
        assert!(!is_workbook("/w/a.csv"));
        assert!(!is_workbook("/w/a.xls"));
    }
}
