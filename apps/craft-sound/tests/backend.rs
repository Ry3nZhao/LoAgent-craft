//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-sound-backend")),
        "craft-sound",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-sound");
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
fn saves_reopens_and_bounces_a_session_in_the_workspace() -> TestResult {
    let (root, outside) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut app = start(root.path())?;
    app.call_text("new_session", json!({"template": "demo"}))?;
    app.call_text("save_session", json!({"path": "song.scraft"}))?;
    app.call_text("open_session", json!({"path": "song.scraft"}))?;
    app.call_text("bounce_mix", json!({"path": "mix.wav"}))?;
    let wav = std::fs::read(root.path().join("mix.wav"))?;
    assert!(
        wav.starts_with(b"RIFF") && wav.len() > 44,
        "a WAV with samples"
    );
    let target = outside.path().join("escape.scraft");
    assert!(
        app.call_text("save_session", json!({"path": target.to_string_lossy()}))
            .is_err()
    );
    assert!(!target.exists());
    assert!(app.close()?.success());
    Ok(())
}
