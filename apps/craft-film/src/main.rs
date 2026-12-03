//! The FilmCraft app package's backend: one headless FilmCraft session (no window), served as
//! MCP on the LoAgent app socket. FilmCraft has no file roots of its own (upstream.md); the host
//! sandbox keeps its writes in the workspace. Export presets live in the app data directory.

use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-film: {e}");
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
    let mut session = filmcraft_engine::Session::default();
    session.export_presets.set_dir(&launch.data_dir);
    serve(
        stream,
        filmcraft_automation::FilmcraftMcp::headless(session),
    )
}
