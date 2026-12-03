//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::json;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-grid-backend")),
        "craft-grid",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-grid");
    let command = m.backend.map(|b| b.command).unwrap_or_default();
    assert!(command.ends_with(env!("CARGO_PKG_NAME")), "{command}");
    Ok(())
}

#[test]
fn writes_an_xlsx_with_a_formula_in_the_workspace() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut app = start(root.path())?;
    app.call_text("new_workbook", json!({}))?;
    app.call_text(
        "write_range",
        json!({"range": "A1", "values": [["项目", "金额"], ["收入", 120], ["成本", 45]]}),
    )?;
    app.call_text("set_cell", json!({"cell": "B4", "input": "=B2-B3"}))?;
    let cell = app.call_text("get_cell", json!({"cell": "B4"}))?;
    assert!(cell.contains("75"), "{cell}");
    app.call_text("save_workbook", json!({"path": "budget.xlsx"}))?;
    assert!(std::fs::read(root.path().join("budget.xlsx"))?.starts_with(b"PK"));
    app.call_text("open_workbook", json!({"path": "budget.xlsx"}))?;
    let back = app.call_text("get_cell", json!({"cell": "A2"}))?;
    assert!(back.contains("收入"), "{back}");
    assert!(app.close()?.success());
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
