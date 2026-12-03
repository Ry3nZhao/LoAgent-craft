//! The interface's decisions, apart from the browser (tested natively): where files go.

use craft_web_host::Options;

/// Whether `path` (absolute) lies in the workspace `root`: the editor's file services refuse
/// other paths before VectorCraft takes them as a document's file.
pub fn inside(root: &str, path: &str) -> bool {
    let root = root.trim_end_matches('/');
    path.strip_prefix(root)
        .is_some_and(|rest| rest.starts_with('/') && !rest.split('/').any(|c| c == ".."))
}

/// Where a save dialog's file goes: the suggested name in `folder` (the dialog's), else the
/// folder of the last document, else the workspace root.
pub fn save_target(
    opts: &Options,
    name: &str,
    folder: Option<&str>,
    last_dir: Option<&str>,
) -> String {
    let dir = folder
        .filter(|f| inside(&opts.root, &format!("{}/x", f.trim_end_matches('/'))))
        .or(last_dir)
        .unwrap_or(&opts.root);
    format!(
        "{}/{}",
        dir.trim_end_matches('/'),
        craft_web_host::file_name(name)
    )
}

/// VectorCraft's interface languages from LoAgent's (`zh-hans`, as VectorCraft names them).
pub fn language(code: &str) -> String {
    code.to_ascii_lowercase().replace('_', "-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opts() -> Options {
        Options::parse(
            &json!({"api": "http://x", "token": "t", "app": "craft-vector", "root": "/w"}),
        )
        .unwrap_or_else(|e| unreachable!("{e}"))
    }

    #[test]
    fn keeps_files_in_the_workspace() {
        let o = opts();
        assert!(inside("/w", "/w/a.svg"));
        assert!(!inside("/w", "/tmp/a.svg"));
        assert!(!inside("/w", "/w/../a.svg"));
        assert_eq!(
            save_target(&o, "Untitled.svg", None, Some("/w/d")),
            "/w/d/Untitled.svg"
        );
        assert_eq!(
            save_target(&o, "a.pdf", Some("/elsewhere"), None),
            "/w/a.pdf"
        );
        assert_eq!(save_target(&o, "a.pdf", Some("/w/e"), None), "/w/e/a.pdf");
        assert_eq!(language("zh-Hans"), "zh-hans");
    }
}
