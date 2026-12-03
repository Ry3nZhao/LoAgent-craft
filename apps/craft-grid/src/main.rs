//! The GridCraft app package's backend: one headless GridCraft session (no window), served as
//! MCP on the LoAgent app socket. GridCraft has no file roots of its own (upstream.md); the host's
//! sandbox keeps its writes in the workspace.

use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-grid: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let (_launch, input, output) = loagent_app_sdk::connect()?;
    let mut server = gridcraft_mcp::Server::new(Box::new(gridcraft_mcp::Headless::new()));
    server.serve(input, output).map_err(|e| e.to_string())
}
