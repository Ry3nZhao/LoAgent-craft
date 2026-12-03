//! The DesignCraft app package's backend: one headless DesignCraft document (no window), served as MCP on the LoAgent app socket.
//! Files are confined to the workspace root.
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-design: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    use designcraft_engine::file_access::{self, AutomationRoots};
    use std::path::Path;
    let (launch, input, output) = loagent_app_sdk::connect()?;
    let root: [&Path; 1] = [&launch.root];
    let roots = AutomationRoots::new(&root, &root)?;
    if let Some(roots) = &roots {
        file_access::confine_process(roots.clone());
    }
    let headless = designcraft_mcp::Headless::with_document().with_automation_roots(roots);
    let mut server = designcraft_mcp::Server::new(Box::new(headless));
    server.serve(input, output).map_err(|e| e.to_string())
}
