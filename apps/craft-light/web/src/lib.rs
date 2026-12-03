//! LightCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! LightCraft's web app keeps its library (catalog, originals, previews) in the browser's
//! storage, while the headless backend keeps one on disk (`data_dir/library`): they are two
//! libraries, and the web app's storage, services and workers are private to `lightcraft-web`,
//! so a host can neither point it at the disk library nor give the agent's tools the open
//! editor's session (embed-media.md). As with PdfCraft, the interface is LightCraft's web app as
//! it is, on LoAgent's canvas, and does not connect back: the agent's calls keep going to the
//! headless backend.
//!
//! This crate only links `lightcraft-web` into the module: its wasm entry points (`start`,
//! `command`, `worker_main`) become this module's. `index.js` does what LightCraft's
//! `index.html` does, from the package's own URL.

#[cfg(target_arch = "wasm32")]
pub use lightcraft_web::wire;
