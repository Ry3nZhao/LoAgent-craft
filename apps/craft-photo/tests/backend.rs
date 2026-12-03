//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-photo-backend")),
        "craft-photo",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-photo");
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
fn makes_an_image_saves_png_and_psd_and_reopens_it() -> TestResult {
    let (root, outside) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut app = start(root.path())?;
    app.call_text(
        "doc_new",
        json!({"width": 200, "height": 100, "background": "#3366ff"}),
    )?;
    app.call_text("doc_save", json!({"path": "art.png"}))?;
    assert!(std::fs::read(root.path().join("art.png"))?.starts_with(b"\x89PNG"));
    app.call_text("doc_save", json!({"path": "art.psd"}))?;
    assert!(std::fs::read(root.path().join("art.psd"))?.starts_with(b"8BPS"));
    let opened = parse(&app.call_text("doc_open", json!({"path": "art.psd"}))?)?;
    assert_eq!(
        (opened["width"].as_u64(), opened["height"].as_u64()),
        (Some(200), Some(100)),
        "{opened}"
    );
    let target = outside.path().join("escape.png");
    assert!(
        app.call_text("doc_save", json!({"path": target.to_string_lossy()}))
            .is_err()
    );
    assert!(!target.exists());
    assert!(app.close()?.success());
    Ok(())
}
