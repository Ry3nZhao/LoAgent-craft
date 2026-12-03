//! The CADCraft app package's backend: one headless CADCraft drawing (no window), served as MCP on the LoAgent app socket.
//! CADCraft has no file roots of its own (upstream.md); the host sandbox keeps its writes in the workspace.
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("craft-cad: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The file formats (DXF, DWG, plotting), as `cadcraft-cli` installs them: the engine leaves
/// them to its host.
fn install_io() {
    use cadcraft_engine::cmd::file::{
        EntityCodec, IoHooks, set_entity_codec, set_io, set_write_as,
    };
    set_io(IoHooks {
        read: |b, name| cadcraft_io::read(b, name).map_err(|e| e.to_string()),
        write: |d, name| cadcraft_io::write(d, name).map_err(|e| e.to_string()),
        plot: Some(|d, space, opts| {
            cadcraft_io::plotter::plot(d, space, opts).map_err(|e| e.to_string())
        }),
    });
    set_write_as(|d, name, o| {
        cadcraft_io::write_with(
            d,
            name,
            &cadcraft_io::SaveOptions {
                version: o.version,
                binary: o.binary,
            },
        )
        .map_err(|e| e.to_string())
    });
    set_entity_codec(EntityCodec {
        groups: cadcraft_io::entity_groups,
        entity: cadcraft_io::entity_from_groups,
    });
}

/// The headless session, listing the tools a window answers too: `screenshot` is LoAgent's
/// `[ui] tools` (the open editor answers it; loagentd answers it with an error otherwise), and
/// the window's other tools are denied in app.toml. Calls go to the headless session unchanged.
struct Listed(cadcraft_mcp::Headless);

impl cadcraft_mcp::Backend for Listed {
    fn call(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.0.call(method, params)
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        self.0.describe()
    }
}

fn run() -> Result<(), String> {
    install_io();
    let (_launch, input, output) = loagent_app_sdk::connect()?;
    let mut server = cadcraft_mcp::Server::new(Box::new(Listed(cadcraft_mcp::Headless::default())));
    server.serve(input, output).map_err(|e| e.to_string())
}
