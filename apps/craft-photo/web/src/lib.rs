//! PhotoCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. The same
//! `PhotocraftApp` as PhotoCraft's desktop and web apps runs on that canvas (eframe's web runner:
//! WebGPU, WebGL2 when it is missing); images are read from and written to the workspace through
//! loagentd (PhotoCraft's file services: its picker answers with the file's contents, its writes
//! go to workspace paths).
//!
//! The interface does not connect back to loagentd: PhotoCraft's MCP server
//! (`photocraft-automation`) runs on tokio and its own engine session, and builds for the
//! browser neither way, so the agent keeps using the headless backend (as with PdfCraft,
//! embed-office.md). On other targets only [`plan`] is compiled.

pub mod plan;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
