//! PdfCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. Then the same
//! `PdfCraftApp` as PdfCraft's desktop and web apps runs on that canvas (eframe's web runner,
//! WebGL2 through glow, as PdfCraft's web build), and PDFs are read from and saved to the
//! workspace through loagentd: a file opens as a tab with its workspace path as its file, Save
//! and Save As write through the app host's file service (in place of the browser's downloads),
//! unsaved work is reported (`host_dirty`).
//!
//! **The agent's calls do not reach this editor.** PdfCraft's MCP server is `pdfcraft-automation`,
//! a tool set around its own engine session, separate from the editor's (it cannot be given the
//! editor's session, and it reads and writes files by path). So the interface does not connect
//! back to loagentd: while it is open, the agent keeps using the headless backend, and what the
//! agent saves shows here once the file is opened again.
//!
//! On other targets the crate is empty: it only means something in the browser.

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
