//! The SoundCraft app package's backend: one headless SoundCraft session (no window, no audio device), served as MCP on the LoAgent app socket.
//! Files are confined to the workspace root.
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-sound: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    use soundcraft_engine::file_access::{self, AutomationRoots};
    use std::path::Path;
    let (launch, input, output) = loagent_app_sdk::connect()?;
    let root: [&Path; 1] = [&launch.root];
    let roots = AutomationRoots::new(&root, &root).map_err(|e| e.to_string())?;
    if let Some(roots) = &roots {
        file_access::confine_process(roots.clone());
    }
    let headless = soundcraft_automation::Headless::new(soundcraft_engine::Engine::default())
        .with_automation_roots(roots);
    let mut server = soundcraft_automation::mcp::Server::new(headless);
    server.serve(input, output).map_err(|e| e.to_string())
}
