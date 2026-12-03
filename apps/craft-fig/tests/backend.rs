//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-fig-backend")),
        "craft-fig",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-fig");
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
fn designs_a_frame_saves_and_exports_in_the_workspace() -> TestResult {
    let (root, outside) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut app = start(root.path())?;
    app.call_text(
        "create_node",
        json!({"type": "frame", "name": "登录页", "width": 375, "height": 812}),
    )?;
    app.call_text(
        "create_node",
        json!({"type": "text", "name": "标题", "props": {"characters": "欢迎"}}),
    )?;
    app.call_text("save_file", json!({"path": "login.figcraft"}))?;
    app.call_text("open_file", json!({"path": "login.figcraft"}))?;
    let doc = app.call_text("inspect_document", json!({}))?;
    assert!(doc.contains("登录页"), "{doc}");
    app.call_text("export", json!({"path": "login.png"}))?;
    assert!(std::fs::read(root.path().join("login.png"))?.starts_with(b"\x89PNG"));
    let target = outside.path().join("escape.figcraft");
    assert!(
        app.call_text("save_file", json!({"path": target.to_string_lossy()}))
            .is_err()
    );
    assert!(!target.exists());
    assert!(app.close()?.success());
    Ok(())
}
