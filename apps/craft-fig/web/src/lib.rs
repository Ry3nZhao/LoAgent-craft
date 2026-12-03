//! FigCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. Then:
//!
//! - the same `FigApp` as FigCraft's desktop and web apps runs on that canvas (eframe's web
//!   runner: WebGPU, WebGL2 when it is missing);
//! - files are read from and written to the workspace through loagentd. FigCraft cannot write
//!   a path in the browser, so the host keeps each document's workspace file itself and leaves
//!   FigCraft's path empty: its Save then hands the file over (`Services::download`), which the
//!   host writes back (`craft_web_host::saves::route`);
//! - the interface connects back to loagentd and serves FigCraft's MCP tools (the same
//!   `figcraft-mcp` server as the headless backend) against this open editor, so the agent and
//!   the user edit the same document. Calls run between frames through FigCraft's control
//!   handler; the files a call reads are read through loagentd first, and its answer waits until
//!   what it saved or exported is written. A `screenshot` of the window goes through FigCraft's
//!   control channel, which captures a drawn frame.
//!
//! On other targets only [`plan`] is compiled (the decisions, tested natively).

pub mod plan;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
