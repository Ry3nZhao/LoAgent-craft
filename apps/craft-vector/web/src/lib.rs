//! VectorCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. The same
//! `VectorcraftApp` as VectorCraft's desktop and web apps runs on that canvas (eframe's web
//! runner: WebGPU, WebGL2 when it is missing). Its file services (`Services::write`, which its
//! Save, Save As and exports go through) write the workspace's paths through loagentd, and files
//! open through the window's picker with their paths, so a document keeps its file as on the
//! desktop.
//!
//! The interface does not connect back to loagentd: `vectorcraft-mcp` does not build for the
//! browser at the pinned commit (its headless backend writes files with a function the browser
//! build leaves out), so the agent keeps using the headless backend, as with PdfCraft
//! (embed-office.md). On other targets only [`plan`] is compiled.

pub mod plan;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
