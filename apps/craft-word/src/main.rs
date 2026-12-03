//! The WordCraft app package's backend: one headless WordCraft editing session (no window),
//! served as MCP on the LoAgent app socket. Files are confined to the workspace root.

use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-word: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let (launch, input, output) = loagent_app_sdk::connect()?;
    let roots = wordcraft_engine::file_access::AutomationRoots::new(
        Some(&launch.root),
        Some(&launch.root),
    )?;
    let headless = wordcraft_mcp::Headless::default().with_automation_roots(roots);
    let mut server = wordcraft_mcp::Server::new(Box::new(headless));
    server.serve(input, output).map_err(|e| e.to_string())
}
