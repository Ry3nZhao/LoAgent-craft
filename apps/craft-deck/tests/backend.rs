//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::json;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-deck-backend")),
        "craft-deck",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-deck");
    let command = m.backend.map(|b| b.command).unwrap_or_default();
    assert!(command.ends_with(env!("CARGO_PKG_NAME")), "{command}");
    Ok(())
}

#[test]
fn writes_a_pptx_with_a_titled_slide_in_the_workspace() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut app = start(root.path())?;
    app.call_text("new_presentation", json!({}))?;
    app.call_text(
        "add_slide",
        json!({"layout": "title", "title": "季度报告", "body": "收入增长"}),
    )?;
    app.call_text("save_presentation", json!({"path": "deck.pptx"}))?;
    assert!(std::fs::read(root.path().join("deck.pptx"))?.starts_with(b"PK"));
    app.call_text("open_presentation", json!({"path": "deck.pptx"}))?;
    let slides = app.call_text("inspect_document", json!({}))?;
    assert!(slides.contains("季度报告"), "{slides}");
    assert!(app.close()?.success());
    Ok(())
}

#[test]
fn files_outside_the_workspace_are_refused() -> TestResult {
    let (root, outside) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut app = start(root.path())?;
    app.call_text("new_presentation", json!({}))?;
    let target = outside.path().join("escape.pptx");
    assert!(
        app.call_text(
            "save_presentation",
            json!({"path": target.to_string_lossy()})
        )
        .is_err()
    );
    assert!(!target.exists());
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
