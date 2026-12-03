//! DeckCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. Then:
//!
//! - the same `SlideApp` as DeckCraft's desktop and web apps runs on that canvas (eframe's web
//!   runner: WebGPU, WebGL2 when it is missing);
//! - presentations are read from and written to the workspace through loagentd: the host is
//!   DeckCraft's file service (`craft::host::Files`), as the browser is in its web build. File ›
//!   Open and the insert pickers are the window's; Save writes the presentation's workspace
//!   file, Save As asks in the window's save picker, the exports go next to the presentation
//!   (`craft_web_host::saves::route` decides where);
//! - the interface connects back to loagentd and serves DeckCraft's MCP tools (the same
//!   `deckcraft-mcp` server as the headless backend) against this open editor, so the agent and
//!   the user edit the same presentation. Calls run between frames through DeckCraft's own
//!   control handler. The ones that read or write files are done by the host: the files a call
//!   names are read through loagentd first ([`plan::reads`]), and its answer waits until what it
//!   saved or exported is written.
//!
//! On other targets only [`plan`] is compiled (the decisions, tested natively).

pub mod plan;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
