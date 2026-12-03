//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::json;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-word-backend")),
        "craft-word",
        root,
        root,
    )
}

#[test]
fn writes_a_docx_with_a_heading_in_the_workspace() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut app = start(root.path())?;
    let names: Vec<String> = app
        .tools()?
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    for want in [
        "new_document",
        "type_text",
        "execute",
        "save_document",
        "get_text",
    ] {
        assert!(names.iter().any(|n| n == want), "no {want} in {names:?}");
    }
    app.call_text("new_document", json!({}))?;
    app.call_text("type_text", json!({"text": "季度报告"}))?;
    app.call_text(
        "execute",
        json!({"command": "para.style", "params": {"style": "Heading 1"}}),
    )?;
    app.call_text("save_document", json!({"path": "report.docx"}))?;
    let bytes = std::fs::read(root.path().join("report.docx"))?;
    assert!(bytes.starts_with(b"PK"), "a docx is a zip");
    // Reopen what was written: the heading survived.
    app.call_text("open_document", json!({"path": "report.docx"}))?;
    let text = app.call_text("get_text", json!({}))?;
    assert!(text.contains("季度报告"), "{text}");
    let status = app.close()?;
    assert!(
        status.success(),
        "exits cleanly when the host closes: {status}"
    );
    Ok(())
}

#[test]
fn files_outside_the_workspace_are_refused() -> TestResult {
    let root = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    let mut app = start(root.path())?;
    app.call_text("new_document", json!({}))?;
    let target = outside.path().join("escape.docx");
    let result = app.call_text("save_document", json!({"path": target.to_string_lossy()}));
    assert!(result.is_err(), "saved outside the root: {result:?}");
    assert!(!target.exists());
    Ok(())
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-word");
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
