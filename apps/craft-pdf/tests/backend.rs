//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::json;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-pdf-backend")),
        "craft-pdf",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-pdf");
    let command = m.backend.map(|b| b.command).unwrap_or_default();
    assert!(command.ends_with(env!("CARGO_PKG_NAME")), "{command}");
    Ok(())
}

#[test]
fn makes_a_pdf_from_text_and_reads_it_back() -> TestResult {
    let root = tempfile::tempdir()?;
    std::fs::write(
        root.path().join("notes.txt"),
        "Quarterly report\nRevenue grew.\n",
    )?;
    let mut app = start(root.path())?;
    let names: Vec<String> = app
        .tools()?
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    assert!(names.len() < 30, "the compact tool list: {}", names.len());
    assert!(names.iter().any(|n| n == "tool_call"));
    app.call_text(
        "tool_call",
        json!({"name": "doc_create", "arguments": {"from": "text", "path": "notes.txt"}}),
    )?;
    app.call_text("doc_save", json!({"doc": 1, "path": "notes.pdf"}))?;
    assert!(std::fs::read(root.path().join("notes.pdf"))?.starts_with(b"%PDF"));
    app.call_text("doc_open", json!({"path": "notes.pdf"}))?;
    let text = app.call_text("text_extract", json!({"doc": 2}))?;
    assert!(text.contains("Revenue grew."), "{text}");
    assert!(app.close()?.success());
    Ok(())
}

#[test]
fn files_outside_the_workspace_are_refused() -> TestResult {
    let (root, outside) = (tempfile::tempdir()?, tempfile::tempdir()?);
    std::fs::write(root.path().join("a.txt"), "a")?;
    let mut app = start(root.path())?;
    app.call_text(
        "tool_call",
        json!({"name": "doc_create", "arguments": {"from": "text", "path": "a.txt"}}),
    )?;
    let target = outside.path().join("escape.pdf");
    assert!(
        app.call_text(
            "doc_save",
            json!({"doc": 1, "path": target.to_string_lossy()})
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
