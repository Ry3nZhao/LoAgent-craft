//! What an app package's backend needs from LoAgent (design v3, V4.6).
//!
//! An app package is a directory with a manifest, `app.toml` ([`Manifest`]), and optionally a
//! backend executable. loagentd starts the backend on demand, one process per workspace root
//! (the project directory, or the Daily directory), and talks to it over a Unix socket (on Windows a
//! loopback connection the socket path names: [`transport`]).
//!
//! **The launch contract** ([`Launch`]): the backend is started with its working directory set
//! to the workspace root and these environment variables:
//!
//! | Variable | Meaning |
//! |---|---|
//! | `LOAGENT_APP_ID` | the app's id |
//! | `LOAGENT_HOST_API` | the host interface version ([`HOST_API`]) |
//! | `LOAGENT_APP_SOCKET` | where to listen; the backend binds it and accepts one connection |
//! | `LOAGENT_APP_ROOT` | the workspace root: the only directory the backend may read and write |
//! | `LOAGENT_APP_DATA` | the app's own data directory (kept across versions) |
//! | `LOAGENT_APP_RESIDENT` | `1` for a resident backend (host interface 2) |
//!
//! **The app protocol, version 1**: once connected, the host speaks MCP (revision 2025-06-18,
//! newline-delimited JSON-RPC 2.0) as the client: `initialize`, `tools/list`, `tools/call`,
//! `ping`. The host's `initialize` carries `capabilities.experimental.loagent.hostApi`. When
//! the host closes the connection the backend exits: loagentd closes idle backends and
//! restarts them when a tool is called again.
//!
//! **Version 2** adds `loagent/*` requests in both directions on the same connection
//! ([`protocol`]): the app sends triggers, opens events, adds inbox items, queues effects and
//! carries out the ones it registered, creates controlled projects, reads credentials, asks the
//! host to run its containers, calls the service proxy and memory, and calls methods of its
//! interface open in the window. [`host::serve`] runs such a backend; a resident one
//! (`[backend] resident = true`) keeps running when loagentd goes and takes the connection
//! again when it comes back. The host passes the version the manifest asks for in
//! `LOAGENT_HOST_API`, so a version-1 backend keeps working.
//!
//! **Version 3** adds the agents' state: with `permissions.agents = "public"` a backend may
//! ask `loagent/agents.list` and hears `loagent/agents.changed`. It only ever gets the public
//! version ([`protocol::PublicAgent`]): states and fixed words, titles only after LoAgent has
//! redacted them.
//!
//! **Version 4** adds the connections' state: with `permissions.connections = true` a backend
//! reports its accounts at outside services and how each connection is doing
//! (`loagent/connections.report`, never a credential); and `loagent/triggers.submit` may ask to
//! only record a trigger (`recordOnly`), without intake.
//!
//! Version 4 also lets the manifest say how much the app's tools and effects matter
//! (`[actions]`, [`action::ActionRule`]): the five action levels of stage four (S4-1), so an
//! app that sends mail or changes a calendar brings the levels of its actions with it.

pub mod action;
pub mod bridge;
pub mod host;
mod launch;
mod manifest;
pub mod protocol;
pub mod testing;
pub mod transport;

pub use host::{Handler, Host, HostError, RpcError, serve};

/// Writes a line to stderr (loagentd's log) without ever panicking. Backends should log with
/// this rather than `eprintln!`, which panics (killing the thread that logged) when stderr is
/// gone. A resident backend's stderr is `<home>/run/<app>.log`, which outlives loagentd; an
/// older host gave it a pipe that broke when loagentd went.
pub fn log_line(line: std::fmt::Arguments<'_>) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}
pub use action::{ActionLevel, ActionRule};
pub use launch::{ACCEPT_TIMEOUT, Launch, connect, serve_lines};
pub use manifest::{
    AgendaAccess, AgentsAccess, BackendSpec, BadgeSource, ContainerSpec, FileAccess, Manifest,
    ManifestError, NavSpec, Permissions, Requires, RuntimeSpec, ToolsSpec, UiSpec, Upstream,
};
pub use transport::Stream;

/// The newest host interface version this SDK speaks.
pub const HOST_API: u32 = 4;

/// The oldest host interface version a manifest may ask for.
pub const MIN_HOST_API: u32 = 1;

/// The environment variables of the launch contract.
pub mod env {
    /// The app's id.
    pub const APP_ID: &str = "LOAGENT_APP_ID";
    /// The host interface version.
    pub const HOST_API: &str = "LOAGENT_HOST_API";
    /// The socket path to listen on ([`crate::transport`]).
    pub const SOCKET: &str = "LOAGENT_APP_SOCKET";
    /// The workspace root.
    pub const ROOT: &str = "LOAGENT_APP_ROOT";
    /// The app's data directory.
    pub const DATA: &str = "LOAGENT_APP_DATA";
    /// `1` for a resident backend.
    pub const RESIDENT: &str = "LOAGENT_APP_RESIDENT";

    /// The runtime packages the app requires (`[requires] runtimes`), one `<id>=<dir>` per
    /// line: the directory with each one's files. Read with [`runtime_dir`].
    pub const RUNTIMES: &str = "LOAGENT_RUNTIMES";

    /// The directory with the files of runtime package `id`, as the host passed it.
    pub fn runtime_dir(id: &str) -> Option<std::path::PathBuf> {
        let all = std::env::var(RUNTIMES).ok()?;
        parse_runtimes(&all)
            .find(|(k, _)| *k == id)
            .map(|(_, v)| v.into())
    }

    /// The pairs in a [`RUNTIMES`] value.
    pub fn parse_runtimes(value: &str) -> impl Iterator<Item = (&str, &str)> {
        value
            .lines()
            .filter_map(|l| l.split_once('='))
            .filter(|(k, v)| !k.is_empty() && !v.is_empty())
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn parses_runtimes() {
            let v = "craft-runtime=/h/apps/craft-runtime/1/files\nbad\nx=\n";
            let pairs: Vec<_> = super::parse_runtimes(v).collect();
            assert_eq!(pairs, [("craft-runtime", "/h/apps/craft-runtime/1/files")]);
        }
    }
}
