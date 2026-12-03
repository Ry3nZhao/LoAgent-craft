//! The EffectCraft app package's backend: one headless EffectCraft project (no window), served as MCP on the LoAgent app socket.
//! Files are confined to the workspace root.
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-effect: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    use effectcraft_automation::confine::Confinement;
    let (launch, input, output) = loagent_app_sdk::connect()?;
    let mut backend = effectcraft_automation::Backend::headless(effectcraft_host::session());
    let root = [launch.root.clone()];
    backend.confine(Confinement::new(&root, &root).map_err(|e| e.to_string())?);
    let mut server = effectcraft_automation::McpServer::new(backend);
    server.serve(input, output).map_err(|e| e.to_string())
}
