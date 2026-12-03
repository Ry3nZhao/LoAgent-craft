//! The LightCraft app package's backend: a headless LightCraft photo library (no window) kept in the app data directory, served as MCP on the LoAgent app socket.
//! LightCraft has no file roots of its own (upstream.md); the host sandbox keeps its writes in the workspace and the library.
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-light: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let (launch, _lines, stream) = loagent_app_sdk::connect()?;
    let mut headless = lightcraft_mcp::Headless::default();
    let library = launch.data_dir.join("library");
    headless
        .session
        .open_library(&library, false)
        .map_err(|e| format!("{}: {e}", library.display()))?;
    // While LightCraft is open in LoAgent's window, its library (the browser's) is the one the
    // user sees: commands and imports go there; the other tools use the backend's own library.
    loagent_app_sdk::bridge::serve_bridged(&launch, stream, route, move |s| {
        // The compact tool list: the commands stay reachable through the generic tools.
        let mut server = lightcraft_mcp::Server::new(Box::new(headless)).with_command_tools(false);
        let input = match s.try_clone() {
            Ok(i) => std::io::BufReader::new(i),
            Err(e) => return eprintln!("craft-light: {e}"),
        };
        if let Err(e) = server.serve(input, s) {
            eprintln!("craft-light: {e}");
        }
    })
    .map_err(|e| e.to_string())
}

/// Which calls the open editor takes (its `editor.*` methods, `web/index.js`).
fn route(tool: &str, args: &serde_json::Value) -> loagent_app_sdk::bridge::Route {
    use loagent_app_sdk::bridge::Route;
    use serde_json::json;
    let to = |method: &str, params: serde_json::Value| Route::Interface {
        method: method.into(),
        params,
    };
    match tool {
        "command_run" => to(
            "editor.command",
            json!({"id": args["id"], "params": args.get("params").cloned().unwrap_or(json!({}))}),
        ),
        "command_batch" => to("editor.batch", args.clone()),
        // Only plain adds: copying or moving into the library's folders is the backend's.
        "import" if args.get("mode").and_then(|m| m.as_str()).unwrap_or("add") == "add" => {
            to("editor.import", json!({"paths": args["paths"]}))
        }
        _ => Route::Server,
    }
}
