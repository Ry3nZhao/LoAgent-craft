//! SoundCraft's interface in LoAgent's window (design v3 S2-8).
//!
//! The window imports `index.js` (in the package's `ui/`), which loads this wasm and calls
//! [`mount`] with a canvas and the options of [`craft_web_host::Options`]. Then:
//!
//! - the same `SoundApp` as SoundCraft's desktop and web apps runs on that canvas (eframe's web
//!   runner: WebGPU, WebGL2 when it is missing), playing through WebAudio as its web build does;
//! - sessions are read from and written to the workspace through loagentd. In the browser the
//!   engine opens and saves only bundles (`.scraftz`, one zip), so the host reads a session
//!   folder (`.scraft` and the audio it names) into one bundle, and writes the open session back
//!   in its file's form: a bundle, or the session file plus any new audio ([`plan`]);
//! - the interface connects back to loagentd and serves SoundCraft's MCP tools (the same
//!   `soundcraft-automation` server as the headless backend) against this open editor, so the
//!   agent and the user edit the same session. Calls run between frames through SoundCraft's own
//!   control channel; the ones that open, save or import files are done by the host through
//!   loagentd, and what the engine writes (bounces, exports) goes where the call said.
//!
//! On other targets only [`plan`] is compiled (the decisions, tested natively).

pub mod plan;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Mounted, mount};
