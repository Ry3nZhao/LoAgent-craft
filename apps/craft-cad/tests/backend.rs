//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-cad-backend")),
        "craft-cad",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-cad");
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
fn draws_lines_and_round_trips_a_dxf() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut app = start(root.path())?;
    app.call_text("new_drawing", json!({"metric": true}))?;
    app.call_text("command_line", json!({"text": "LINE 0,0 100,0 100,50 "}))?;
    app.call_text("command_line", json!({"text": ""}))?;
    app.call_text("save", json!({"path": "plan.dxf"}))?;
    let dxf = std::fs::read_to_string(root.path().join("plan.dxf"))?;
    assert!(dxf.contains("LINE"), "a DXF with lines");
    app.call_text("open", json!({"path": "plan.dxf"}))?;
    let lines = parse(&app.call_text("query_entities", json!({"type": "Line"}))?)?;
    assert_eq!(lines["count"], json!(2), "{lines}");
    assert!(app.close()?.success());
    Ok(())
}
