//! The FigCraft app package's backend: one headless FigCraft file (no window), served as MCP on the LoAgent app socket.
//! Files are confined to the workspace root.
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-fig: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let (launch, input, output) = loagent_app_sdk::connect()?;
    let root = [launch.root.to_string_lossy().into_owned()];
    let roots = figcraft_engine::file_access::Roots::new(&root, &root)?;
    let mut server =
        figcraft_mcp::Server::new(Box::new(figcraft_mcp::Headless::new())).with_roots(Some(roots));
    server.serve(input, output).map_err(|e| e.to_string())
}
