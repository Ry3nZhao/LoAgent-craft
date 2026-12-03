//! The backend as loagentd runs it: a socket, a workspace root, MCP.

use std::path::Path;

use loagent_app_sdk::testing::TestBackend;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn start(root: &Path) -> std::io::Result<TestBackend> {
    TestBackend::spawn(
        Path::new(env!("CARGO_BIN_EXE_craft-light-backend")),
        "craft-light",
        root,
        root,
    )
}

#[test]
fn the_manifest_is_valid_and_names_this_backend() -> TestResult {
    let m = loagent_app_sdk::Manifest::parse(include_str!("../app.toml"))?;
    assert_eq!(m.id, "craft-light");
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

/// A 64×48 gradient PNG.
fn write_photo(path: &Path) -> TestResult {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, 64, 48);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    let pixels: Vec<u8> = (0..48u32)
        .flat_map(|y| (0..64u32).flat_map(move |x| [(x * 4) as u8, (y * 5) as u8, 128]))
        .collect();
    writer.write_image_data(&pixels)?;
    Ok(())
}

#[test]
fn imports_develops_and_exports_a_photo() -> TestResult {
    let root = tempfile::tempdir()?;
    write_photo(&root.path().join("shot.png"))?;
    let mut app = start(root.path())?;
    app.call_text("import", json!({"paths": ["shot.png"]}))?;
    let photos = parse(&app.call_text("query_photos", json!({}))?)?;
    let id = photos["photos"][0]["id"]
        .as_i64()
        .ok_or(format!("no photo: {photos}"))?;
    app.call_text(
        "set_develop",
        json!({"id": id, "values": {"light.exposure": 0.5}}),
    )?;
    app.call_text("export", json!({"ids": [id], "path": "shot-edit.jpg"}))?;
    assert!(std::fs::read(root.path().join("shot-edit.jpg"))?.starts_with(&[0xFF, 0xD8]));
    assert!(
        root.path().join("library").is_dir(),
        "the library lives in the data directory"
    );
    assert!(app.close()?.success());
    Ok(())
}
