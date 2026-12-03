//! What every Craft app's interface in LoAgent's window shares (design v3 S2-8).
//!
//! LoAgent's window imports an app's module from loagentd (`/apps/<id>/ui/<entry>`) and calls
//! its `mount(canvas, options)`. The options ([`Options`]) say where loagentd is, the workspace
//! the interface works in, and the file to open. From there the interface:
//!
//! - reads and writes documents through loagentd ([`read_file`], [`write_file`]), which only
//!   allows the projects and the Daily directory;
//! - connects back ([`Link`]): loagentd sends the agent's MCP requests for this app and
//!   workspace over a WebSocket, the interface answers them against the open editor.
//!
//! Many Craft engines cannot read or write a path in the browser at all. For those, `calls` runs
//! the agent's requests with the files they name read first and what they write written after
//! (through loagentd), and [`saves`] decides where a file the editor hands over goes.
//!
//! The paths here are the host's, absolute and `/`-separated: `/Users/me/…` on macOS and Linux,
//! `C:/Users/me/…` on Windows (a Windows path arrives with `\` and is turned around by
//! [`slashed`]; loagentd reads either). [`is_absolute`] knows both.

pub mod b64;
#[cfg(target_arch = "wasm32")]
pub mod calls;
pub mod mcp;
#[cfg(target_arch = "wasm32")]
pub mod png;
pub mod saves;
#[cfg(target_arch = "wasm32")]
pub mod staged;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{
    Link, Picker, fetch_bytes, read_file, read_range, write_file, write_file_making_dirs,
};

use serde_json::Value;

/// The `Range` header for `len` bytes from `start` (`len` > 0).
pub fn range_header(start: u64, len: u64) -> String {
    format!(
        "bytes={start}-{}",
        start.saturating_add(len.saturating_sub(1))
    )
}

/// What the window passes to `mount`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// loagentd's origin, `http://127.0.0.1:<port>`.
    pub api: String,
    /// loagentd's API token.
    pub token: String,
    /// The app's id (`craft-word`).
    pub app: String,
    /// The workspace root: a project directory or the Daily directory.
    pub root: String,
    /// The file to open, if any (absolute, inside `root`).
    pub path: Option<String>,
    /// Fonts to install before the first frame (URLs; the CJK font the host provides).
    pub fonts: Vec<String>,
    /// The interface language LoAgent shows (`zh-hans`); the app's own choice when absent.
    pub language: Option<String>,
}

impl Options {
    /// Reads the options object (as JSON).
    pub fn parse(v: &Value) -> Result<Self, String> {
        let text = |k: &str| -> Result<String, String> {
            v.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("mount: options.{k} is missing"))
        };
        let root = slashed(&text("root")?);
        if !is_absolute(&root) {
            return Err("mount: options.root must be an absolute path".into());
        }
        let path = v
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
            .map(slashed);
        if let Some(p) = &path
            && !is_absolute(p)
        {
            return Err("mount: options.path must be an absolute path".into());
        }
        let fonts = v
            .get("fonts")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            api: text("api")?.trim_end_matches('/').to_owned(),
            token: text("token")?,
            app: text("app")?,
            root,
            path,
            fonts,
            language: v
                .get("language")
                .and_then(Value::as_str)
                .filter(|l| !l.is_empty())
                .map(str::to_owned),
        })
    }

    /// The WebSocket URL the interface connects back on.
    pub fn link_url(&self) -> String {
        let ws = if let Some(rest) = self.api.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = self.api.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            self.api.clone()
        };
        format!(
            "{ws}/api/apps/{}/ui/connect?root={}&token={}",
            encode(&self.app),
            encode(&self.root),
            encode(&self.token)
        )
    }

    /// The URL of a file's bytes in loagentd.
    pub fn file_url(&self, path: &str) -> String {
        format!("{}/api/files/raw?path={}", self.api, encode(path))
    }

    /// Where a file named `name` goes when the app saves it: next to `current` (the document's
    /// file) when there is one, else in the workspace root. A name with a directory in it is
    /// reduced to its file name.
    pub fn save_path(&self, current: Option<&str>, name: &str) -> String {
        let name = file_name(name);
        let dir = current.map_or(self.root.as_str(), parent);
        join(dir, name)
    }

    /// The absolute path for a path an agent gave: a relative one is taken from the workspace
    /// root, where the headless backend runs. loagentd still decides whether it may be read or
    /// written.
    pub fn resolve(&self, path: &str) -> String {
        let path = slashed(path);
        if is_absolute(&path) {
            path
        } else {
            join(&self.root, path.trim_start_matches("./"))
        }
    }
}

/// `path` with Windows' `\` separators as `/` (other paths unchanged).
pub fn slashed(path: &str) -> String {
    path.replace('\\', "/")
}

/// Whether `path` is absolute: `/…`, or a Windows drive path `C:/…` (also `C:\…`).
pub fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with('/')
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

/// The extension of a file name, lowercased (`""` when it has none).
pub fn extension(name: &str) -> String {
    let name = file_name(name);
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// A file name without its extension.
pub fn stem(name: &str) -> &str {
    let name = file_name(name);
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

/// The last component of a `/`-separated path.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The directory part of an absolute path (`/` or `C:/` for a file at the top).
pub fn parent(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(2) if is_absolute(path) && path.as_bytes()[1] == b':' => &path[..3],
        Some(i) => &path[..i],
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Percent-encodes a query value.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_headers() {
        assert_eq!(range_header(0, 1), "bytes=0-0");
        assert_eq!(range_header(100, 50), "bytes=100-149");
    }
    use serde_json::json;

    fn opts() -> Options {
        Options::parse(&json!({
            "api": "http://127.0.0.1:7810/", "token": "t k", "app": "craft-word",
            "root": "/Users/me/Daily dir", "path": "/Users/me/Daily dir/a.docx",
            "fonts": ["http://127.0.0.1:7810/apps/craft-word/ui/fonts/cjk.otf"]
        }))
        .unwrap_or_else(|e| unreachable!("{e}"))
    }

    #[test]
    fn parses_the_options() {
        let o = opts();
        assert_eq!(o.api, "http://127.0.0.1:7810");
        assert_eq!(o.path.as_deref(), Some("/Users/me/Daily dir/a.docx"));
        assert_eq!(o.fonts.len(), 1);
        assert_eq!(o.language, None);
        for bad in [
            json!({"api": "x", "token": "t", "app": "a"}),
            json!({"api": "x", "token": "t", "app": "a", "root": "relative"}),
            json!({"api": "x", "token": "t", "app": "a", "root": "/r", "path": "a.docx"}),
        ] {
            assert!(Options::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn builds_the_urls() {
        let o = opts();
        assert_eq!(
            o.link_url(),
            "ws://127.0.0.1:7810/api/apps/craft-word/ui/connect?root=/Users/me/Daily%20dir&token=t%20k"
        );
        assert_eq!(
            o.file_url("/Users/me/Daily dir/a.docx"),
            "http://127.0.0.1:7810/api/files/raw?path=/Users/me/Daily%20dir/a.docx"
        );
    }

    #[test]
    fn saves_next_to_the_document_or_in_the_root() {
        let o = opts();
        assert_eq!(
            o.save_path(Some("/Users/me/Daily dir/a.docx"), "a.pdf"),
            "/Users/me/Daily dir/a.pdf"
        );
        assert_eq!(
            o.save_path(None, "Document.docx"),
            "/Users/me/Daily dir/Document.docx"
        );
        assert_eq!(
            o.save_path(None, "../../etc/x.docx"),
            "/Users/me/Daily dir/x.docx"
        );
        assert_eq!(parent("/a.docx"), "/");
    }

    #[test]
    fn resolves_relative_paths_in_the_root() {
        let o = opts();
        assert_eq!(o.resolve("/elsewhere/b.pptx"), "/elsewhere/b.pptx");
        assert_eq!(o.resolve("b.pptx"), "/Users/me/Daily dir/b.pptx");
        assert_eq!(o.resolve("./sub/b.pptx"), "/Users/me/Daily dir/sub/b.pptx");
    }

    #[test]
    fn takes_windows_paths() {
        let o = Options::parse(&json!({
            "api": "http://127.0.0.1:7810", "token": "t", "app": "craft-word",
            "root": r"C:\Users\me\.loagent\daily", "path": r"C:\Users\me\.loagent\daily\a.docx"
        }))
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(o.root, "C:/Users/me/.loagent/daily");
        assert_eq!(o.path.as_deref(), Some("C:/Users/me/.loagent/daily/a.docx"));
        assert_eq!(o.resolve("b.pptx"), "C:/Users/me/.loagent/daily/b.pptx");
        assert_eq!(o.resolve(r"D:\x\b.pptx"), "D:/x/b.pptx");
        assert_eq!(
            o.save_path(o.path.as_deref(), "a.pdf"),
            "C:/Users/me/.loagent/daily/a.pdf"
        );
        assert_eq!(parent("C:/a.docx"), "C:/");
        assert!(
            is_absolute("c:/x") && is_absolute("/x") && !is_absolute("x/y") && !is_absolute("C:x")
        );
    }

    #[test]
    fn splits_names() {
        assert_eq!(extension("/a/Deck.PPTX"), "pptx");
        assert_eq!(extension("/a/.hidden"), "");
        assert_eq!(extension("noext"), "");
        assert_eq!(stem("/a/Deck.final.pptx"), "Deck.final");
        assert_eq!(stem("/a/.hidden"), ".hidden");
    }
}
