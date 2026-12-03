//! The VectorCraft app package's backend: one headless VectorCraft document (no window), served as MCP on the LoAgent app socket.
//! Files are confined to the workspace root.
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-vector: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    use std::path::Path;
    use vectorcraft_engine::file_access::{self, AutomationRoots};
    let (launch, _lines, stream) = loagent_app_sdk::connect()?;
    let root: [&Path; 1] = [&launch.root];
    let roots = AutomationRoots::new(&root, &root)?;
    if let Some(roots) = &roots {
        file_access::confine_process(roots.clone());
    }
    vectorcraft_mcp::logging::install();
    // While the file is open in LoAgent's window, the editor saves before a tool reads it and
    // reopens what a tool wrote (the MCP server cannot run in the browser; upstream.md U-22).
    loagent_app_sdk::bridge::serve_bridged(
        &launch,
        stream,
        |_, _| loagent_app_sdk::bridge::Route::Server,
        move |s| {
            // Made on the server's own thread (it is not `Send`).
            let headless = vectorcraft_mcp::Headless::with_document().with_automation_roots(roots);
            let mut server = vectorcraft_mcp::Server::new(Box::new(headless));
            let input = match s.try_clone() {
                Ok(i) => std::io::BufReader::new(i),
                Err(e) => return eprintln!("craft-vector: {e}"),
            };
            if let Err(e) = server.serve(input, s) {
                eprintln!("craft-vector: {e}");
            }
        },
    )
    .map_err(|e| e.to_string())
}
