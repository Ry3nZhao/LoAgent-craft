//! GridCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. Then:
//!
//! - the same `SheetApp` as GridCraft's desktop and web apps runs on that canvas (eframe's web
//!   runner: WebGPU, WebGL2 when it is missing);
//! - workbooks are read from and written to the workspace through loagentd. GridCraft's engine
//!   cannot write a path in the browser, so the host keeps each workbook's workspace file itself
//!   and leaves the engine's path empty: the editor's Save, Save As and exports then hand their
//!   bytes to the host (`Services::download`), which writes them back
//!   (`craft_web_host::saves::route`);
//! - the interface connects back to loagentd and serves GridCraft's MCP tools (the same
//!   `gridcraft-mcp` server as the headless backend) against this open editor. Calls run between
//!   frames through GridCraft's own control handler; the ones that read or write files are done by
//!   the host (`craft_web_host::calls`): the files a call names are read through loagentd first
//!   ([`plan::reads`]), and its answer waits until what it saved or exported is written.
//!
//! Chinese shows without a font from the host: eframe draws the glyphs its fonts lack with the
//! browser's (`canvas_glyphs`), and GridCraft lays cells out with egui.
//!
//! On other targets only [`plan`] is compiled (the decisions, tested natively).

pub mod plan;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
