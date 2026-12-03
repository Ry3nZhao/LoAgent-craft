//! EffectCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which compiles this wasm (the workers
//! use it too), points EffectCraft's workers and audio worklet at the package, and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. Then:
//!
//! - the same `EffectcraftApp` as EffectCraft's desktop and web apps runs on that canvas, with
//!   its web build's host pieces (`effectcraft-web` as a library: the file table, the frame and
//!   job workers, the audio output), but none of its page-wide setup (URL switches, the config
//!   file, the session kept in browser storage, the demo);
//! - projects and footage are read through loagentd into the file table under their workspace
//!   paths; what the engine writes (saves, Render Queue outputs) goes to the workspace instead
//!   of the downloads;
//! - the interface connects back to loagentd and serves EffectCraft's own MCP server
//!   (`effectcraft-automation`, as the headless backend) on the editor's session: for each call
//!   the session is lent to the server's headless backend, so the agent's tools are the
//!   headless ones and act on the project the user sees.
//!
//! On other targets only [`plan`] is compiled (the decisions, tested natively).

pub mod plan;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
