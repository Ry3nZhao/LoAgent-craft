//! WordCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. Then:
//!
//! - the same `WordApp` as WordCraft's desktop and web apps runs on that canvas (eframe's web
//!   runner: WebGPU, WebGL2 when it is missing);
//! - documents are read from and saved to the workspace through loagentd: Save writes the
//!   opened file, Save As and the exports write next to it;
//! - the interface connects back to loagentd and serves WordCraft's MCP tools (the same
//!   `wordcraft-mcp` server as the headless backend) against this open editor, so the agent
//!   and the user edit the same document. Calls run between frames, through WordCraft's own
//!   control handler, as its desktop control channel does.
//!
//! On other targets the crate is empty: it only means something in the browser.

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
