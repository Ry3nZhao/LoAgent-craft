//! CADCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. Then:
//!
//! - the same `CadApp` as CADCraft's desktop and web apps runs on that canvas (eframe's web
//!   runner: WebGPU, WebGL2 when it is missing);
//! - drawings are read from and written to the workspace through loagentd. In the browser
//!   CADCraft opens bytes (`open {data}`) and hands every file it writes (SAVE, SAVEAS, EXPORT,
//!   PLOT) to one global deliver hook by name; the host keeps each drawing's workspace file as its
//!   path and writes what is delivered there ([`plan::route`]);
//! - the interface connects back to loagentd and serves CADCraft's MCP tools (the same
//!   `cadcraft-mcp` server as the headless backend) against this open editor, so the agent and
//!   the user edit the same drawing. Calls run between frames through CADCraft's own control
//!   handler; the files a call opens are read through loagentd first, and its answer waits
//!   until what it saved or exported is written. `screenshot` captures the next drawn frame.
//!
//! On other targets only [`plan`] is compiled (the decisions, tested natively).

pub mod plan;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
