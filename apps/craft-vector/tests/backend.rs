//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-vector-backend")),
        "craft-vector",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-vector");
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
fn draws_and_exports_svg_in_the_workspace() -> TestResult {
    let (root, outside) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut app = start(root.path())?;
    app.call_text("draw_shape", json!({"shape": "rectangle", "x": 10, "y": 10, "width": 100, "height": 50, "fill": "#ff0000"}))?;
    app.call_text("add_text", json!({"text": "LoAgent", "x": 20, "y": 40}))?;
    app.call_text("export", json!({"path": "logo.svg"}))?;
    let svg = std::fs::read_to_string(root.path().join("logo.svg"))?;
    assert!(svg.contains("<svg") && svg.contains("#ff0000"), "{svg}");
    app.call_text("save_file", json!({"path": "logo.vectorcraft"}))?;
    app.call_text("open_file", json!({"path": "logo.vectorcraft"}))?;
    let doc = app.call_text("doc_inspect", json!({}))?;
    assert!(doc.contains("LoAgent"), "{doc}");
    let target = outside.path().join("escape.svg");
    assert!(
        app.call_text("export", json!({"path": target.to_string_lossy()}))
            .is_err()
    );
    assert!(!target.exists());
    assert!(app.close()?.success());
    Ok(())
}
