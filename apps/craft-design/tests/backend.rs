//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-design-backend")),
        "craft-design",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-design");
    let command = m.backend.map(|b| b.command).unwrap_or_default();
    assert!(command.ends_with(env!("CARGO_PKG_NAME")), "{command}");
    Ok(())
}

/// Every tool the manifest denies exists (so the list stays honest when upstream renames).
#[test]
fn denied_tools_exist() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    let root = tempfile::tempdir()?;
    let mut app = start(root.path())?;
    let names: Vec<String> = app
        .tools()?
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    for denied in &m.tools.deny {
        assert!(
            names.contains(denied),
            "{denied} is not a tool any more: {names:?}"
        );
    }
    Ok(())
}

#[allow(dead_code)]
fn parse(text: &str) -> Result<Value, serde_json::Error> {
    serde_json::from_str(text)
}

#[test]
fn lays_out_a_text_frame_and_exports_a_page() -> TestResult {
    let (root, outside) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut app = start(root.path())?;
    app.call_text("new_document", json!({}))?;
    let frame = parse(&app.call_text(
        "execute",
        json!({"command": "frame.create", "params": {"rect": [72, 72, 400, 200], "content": "text", "text": "春季刊"}}),
    )?)?;
    let story = frame["story"].as_u64().ok_or("no story id")?;
    let text = app.call_text("get_story", json!({"story": story}))?;
    assert!(text.contains("春季刊"), "{text}");
    app.call_text("save_document", json!({"path": "issue.designcraft"}))?;
    app.call_text("open_document", json!({"path": "issue.designcraft"}))?;
    app.call_text("export_png", json!({"path": "page1.png"}))?;
    assert!(std::fs::read(root.path().join("page1.png"))?.starts_with(b"\x89PNG"));
    let target = outside.path().join("escape.designcraft");
    assert!(
        app.call_text("save_document", json!({"path": target.to_string_lossy()}))
            .is_err()
    );
    assert!(!target.exists());
    assert!(app.close()?.success());
    Ok(())
}
