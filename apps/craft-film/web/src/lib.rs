//! FilmCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. Then:
//!
//! - the same `FilmcraftApp` as FilmCraft's desktop and web apps runs on that canvas, with its
//!   web build's host pieces (`filmcraft-web` as a library: the in-memory file table the engine
//!   reads, WebCodecs decoding, the AudioWorklet output), but none of its page-wide setup (no
//!   drop handlers on the window, no `window.filmcraft`, no demo project, no recovery in the
//!   page's OPFS, no URL switches);
//! - projects and media are read through loagentd into the file table under their workspace
//!   paths, so a project saved here names the same files the headless backend reads; what the
//!   engine writes (saves, exports, captions) goes to the workspace instead of the downloads;
//! - the interface connects back to loagentd and answers FilmCraft's MCP tools against this open
//!   editor. The headless server (`filmcraft-automation`) cannot run in a browser (tokio, rmcp),
//!   so its tools are answered here the way it answers them ([`plan`]): commands through the
//!   app's control handler, between frames.
//!
//! On other targets only [`plan`] is compiled (the decisions, tested natively).

pub mod plan;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
