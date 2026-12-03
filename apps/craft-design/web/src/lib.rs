//! DesignCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. Then:
//!
//! - the same `DesignApp` as DesignCraft's desktop and web apps runs on that canvas (eframe's web
//!   runner, WebGPU);
//! - publications are read from and written to the workspace through loagentd. DesignCraft's
//!   engine cannot read or write a path in the browser; its Save there hands the document over
//!   by name (`Services::download`) and its exports write through `Services::write` by name, so
//!   the host keeps each document's workspace file itself and writes what it is handed there
//!   ([`plan::route`]);
//! - the interface connects back to loagentd and serves DesignCraft's MCP tools (the same
//!   `designcraft-mcp` server as the headless backend) against this open editor, so the agent and
//!   the user edit the same publication. Calls run between frames through DesignCraft's control
//!   handler; the files a call reads are read through loagentd first, and its answer waits until
//!   what it saved or exported is written. `screenshot` goes through DesignCraft's control
//!   channel, which captures a drawn frame.
//!
//! On other targets only [`plan`] is compiled (the decisions, tested natively).

pub mod plan;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
