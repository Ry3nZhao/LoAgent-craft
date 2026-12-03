//! The PdfCraft app package's backend: PdfCraft's automation (no window), served as MCP on the
//! LoAgent app socket. Relative paths resolve in the workspace root, the only folder it may touch.

use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-pdf: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    use pdfcraft_automation::file_access::AutomationRoots;
    let (launch, _lines, stream) = loagent_app_sdk::connect()?;
    let roots = AutomationRoots::new(Some(&launch.root), Some(&launch.root))?;
    let automation = pdfcraft_automation::Automation::new()
        .with_root(&launch.root)
        .map_err(|e| format!("{}: {e}", launch.root.display()))?
        .with_automation_roots(roots);
    // The compact tool list: every tool stays reachable through `command_run`.
    let mut server = pdfcraft_automation::mcp::McpServer::new(automation).with_compact(true);
    // While the PDF is open in LoAgent's window, the editor saves before a tool reads it and
    // reopens what a tool wrote (the server keeps its own documents; upstream.md U-18).
    loagent_app_sdk::bridge::serve_bridged(
        &launch,
        stream,
        |_, _| loagent_app_sdk::bridge::Route::Server,
        move |s| {
            let input = match s.try_clone() {
                Ok(i) => std::io::BufReader::new(i),
                Err(e) => return eprintln!("craft-pdf: {e}"),
            };
            if let Err(e) = server.serve(input, s) {
                eprintln!("craft-pdf: {e}");
            }
        },
    )
    .map_err(|e| e.to_string())
}
