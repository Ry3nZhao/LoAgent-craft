//! The DeckCraft app package's backend: one headless DeckCraft session (no window), served as
//! MCP on the LoAgent app socket. Files are confined to the workspace root.

use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-deck: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    use deckcraft_engine::file_access::{self, AutomationRoots};
    let (launch, input, output) = loagent_app_sdk::connect()?;
    let root = [launch.root.clone()];
    let roots = AutomationRoots::new(&root, &root)?;
    if let Some(roots) = &roots {
        // Every thread of the process, not only the server's.
        file_access::confine_process(roots.clone());
    }
    let headless = deckcraft_mcp::Headless::new().with_automation_roots(roots);
    let mut server = deckcraft_mcp::Server::new(Box::new(headless));
    server.serve(input, output).map_err(|e| e.to_string())
}
