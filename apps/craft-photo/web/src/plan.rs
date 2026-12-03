//! The interface's decisions, apart from the browser (tested natively).

use serde_json::json;

/// The family the host's CJK face registers as in PhotoCraft's served fonts.
pub const CJK_FAMILY: &str = "Noto Sans CJK SC";

/// PhotoCraft's preferences text for LoAgent's interface `language` (`zh-hans`): PhotoCraft's
/// web build reads no system language, and the window's storage is LoAgent's, so the host
/// provides the preferences instead of the browser's localStorage.
pub fn prefs(language: Option<&str>) -> Option<String> {
    language.map(|l| json!({"interface": {"language": l.to_ascii_lowercase()}}).to_string())
}

/// Whether `path` (absolute) lies in the workspace `root`.
pub fn inside(root: &str, path: &str) -> bool {
    let root = root.trim_end_matches('/');
    path.strip_prefix(root)
        .is_some_and(|rest| rest.starts_with('/') && !rest.split('/').any(|c| c == ".."))
}

/// Where a file PhotoCraft saves under `name` goes: an absolute path as it is, a bare name (its
/// save dialog's suggestion) next to the last image opened, else in the workspace root.
pub fn save_path(root: &str, name: &str, last_dir: Option<&str>) -> String {
    if craft_web_host::is_absolute(name) {
        return name.to_owned();
    }
    let dir = last_dir.unwrap_or(root);
    format!(
        "{}/{}",
        dir.trim_end_matches('/'),
        craft_web_host::file_name(name)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decides() {
        assert_eq!(
            prefs(Some("zh-Hans")).as_deref(),
            Some(r#"{"interface":{"language":"zh-hans"}}"#)
        );
        assert_eq!(prefs(None), None);
        assert!(inside("/w", "/w/a.psd"));
        assert!(!inside("/w", "/x/a.psd"));
        assert_eq!(save_path("/w", "a.psd", Some("/w/d")), "/w/d/a.psd");
        assert_eq!(save_path("/w", "/w/e/a.png", None), "/w/e/a.png");
        assert_eq!(save_path("/w", "a.psd", None), "/w/a.psd");
    }
}
