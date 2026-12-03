//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-film-backend")),
        "craft-film",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-film");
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
fn saves_a_project_and_exports_a_frame_in_the_workspace() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut app = start(root.path())?;
    app.call_text("command_run", json!({"id": "file.openDemoProject"}))?;
    app.call_text(
        "command_run",
        json!({"id": "file.saveAs", "params": {"path": "demo.fcproj"}}),
    )?;
    assert!(root.path().join("demo.fcproj").is_file());
    let sequence = parse(&app.call_text("sequence_inspect", json!({}))?)?;
    let video = sequence["video"].as_array().map_or(0, Vec::len);
    assert!(
        video > 0,
        "the demo sequence has video tracks: {}",
        sequence["name"]
    );
    app.call_text(
        "command_run",
        json!({"id": "file.exportFrame", "params": {"path": "still.png", "target": "program"}}),
    )?;
    assert!(std::fs::read(root.path().join("still.png"))?.starts_with(b"\x89PNG"));
    assert!(app.close()?.success());
    Ok(())
}
