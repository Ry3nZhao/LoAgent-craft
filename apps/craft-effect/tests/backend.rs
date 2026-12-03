//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-effect-backend")),
        "craft-effect",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-effect");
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
fn saves_reopens_and_renders_a_project_in_the_workspace() -> TestResult {
    let (root, outside) = (tempfile::tempdir()?, tempfile::tempdir()?);
    // EffectCraft takes only absolute paths while confined (upstream.md).
    let dir = std::fs::canonicalize(root.path())?;
    let mut app = start(&dir)?;
    app.call_text("open_project", json!({"demo": true}))?;
    let project = dir.join("demo.ecproj");
    app.call_text("save_project", json!({"path": project.to_string_lossy()}))?;
    app.call_text("open_project", json!({"path": project.to_string_lossy()}))?;
    let overview = parse(&app.call_text("get_project", json!({}))?)?;
    assert!(
        overview["items"].as_array().is_some_and(|i| !i.is_empty()),
        "{overview}"
    );
    let frame = dir.join("frame.png");
    app.call_text(
        "render_frame",
        json!({"path": frame.to_string_lossy(), "inline": false}),
    )?;
    assert!(std::fs::read(&frame)?.starts_with(b"\x89PNG"));
    let target = outside.path().join("escape.ecproj");
    assert!(
        app.call_text("save_project", json!({"path": target.to_string_lossy()}))
            .is_err()
    );
    assert!(!target.exists());
    assert!(app.close()?.success());
    Ok(())
}
