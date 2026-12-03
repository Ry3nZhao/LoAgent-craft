//! The PhotoCraft app package's backend: one headless PhotoCraft engine (no window), served as
//! MCP on the LoAgent app socket. Files are confined to the workspace root.

use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-photo: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Serves `server` (an rmcp handler) on the app socket until the host closes it.
fn serve<S: rmcp::ServerHandler>(stream: loagent_app_sdk::Stream, server: S) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async move {
        stream.set_nonblocking(true).map_err(|e| e.to_string())?;
        // The app socket: a Unix socket, or on Windows a loopback connection.
        #[cfg(unix)]
        let stream = tokio::net::UnixStream::from_std(stream).map_err(|e| e.to_string())?;
        #[cfg(not(unix))]
        let stream = tokio::net::TcpStream::from_std(stream).map_err(|e| e.to_string())?;
        let service = rmcp::ServiceExt::serve(server, stream)
            .await
            .map_err(|e| e.to_string())?;
        service
            .waiting()
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
}

fn run() -> Result<(), String> {
    let (launch, _lines, stream) = loagent_app_sdk::connect()?;
    let workspace =
        photocraft_automation::AuthorizedWorkspace::new(Some(&launch.root), Some(&launch.root))
            .map_err(|e| e.to_string())?;
    let server = photocraft_automation::PhotocraftMcp::headless_with_workspace(workspace);
    // While the image is open in LoAgent's window, the editor saves before a tool reads it and
    // reopens what a tool wrote (the MCP server cannot run in the browser; upstream.md U-23).
    loagent_app_sdk::bridge::serve_bridged(
        &launch,
        stream,
        |_, _| loagent_app_sdk::bridge::Route::Server,
        move |s| {
            if let Err(e) = serve(s, server) {
                eprintln!("craft-photo: {e}");
            }
        },
    )
    .map_err(|e| e.to_string())
}
