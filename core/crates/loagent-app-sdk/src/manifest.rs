//! The manifest, `app.toml`.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use crate::action::ActionRule;
use crate::{HOST_API, MIN_HOST_API};

/// An app package's manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Unique id: lowercase letters, digits and `-`, starting with a letter (`craft-word`).
    pub id: String,
    /// The name shown to the user.
    pub name: String,
    /// The package version; also the name of its directory under `apps/<id>/`.
    pub version: String,
    /// The host interface version the package needs.
    pub host_api: u32,
    /// One line about what the app does.
    #[serde(default)]
    pub description: String,
    /// The app's backend process, if it has one.
    #[serde(default)]
    pub backend: Option<BackendSpec>,
    /// How the backend's tools are offered to the agent.
    #[serde(default)]
    pub tools: ToolsSpec,
    /// What the app asks to be allowed.
    #[serde(default)]
    pub permissions: Permissions,
    /// Where the app's code comes from, when it wraps someone else's project.
    #[serde(default)]
    pub upstream: Option<Upstream>,
    /// The app's interface, when it has one.
    #[serde(default)]
    pub ui: Option<UiSpec>,
    /// Containers the host may run for the app (host interface 2), each with a pinned image.
    #[serde(default)]
    pub containers: Vec<ContainerSpec>,
    /// Set when the package is a runtime package: large files several apps share (the CJK
    /// fonts of the Craft apps), installed once and served to their interfaces. A runtime
    /// package has no backend, interface or tools.
    #[serde(default)]
    pub runtime: Option<RuntimeSpec>,
    /// The runtime packages this app needs.
    #[serde(default)]
    pub requires: Requires,
    /// The sidebar entry of an app without an interface module of its own (host interface 2):
    /// the same as `[ui.nav]`, which an app with `[ui]` writes instead. Not both.
    #[serde(default)]
    pub nav: Option<NavSpec>,
    /// How much the app's own tools and effects matter (host interface 4, stage four S4-1):
    /// `[actions.<tool>]` for a tool (the backend's own name), `[actions."<prefix>.<name>"]` for
    /// an effect kind listed in `permissions.effects`. Undeclared ones get LoAgent's defaults.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub actions: BTreeMap<String, ActionRule>,
}

/// A container the app may ask the host to run (`[[containers]]`, host interface 2). The app
/// never gets the container runtime's socket; it names one of these and the host starts it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerSpec {
    /// The name the app uses for it (lowercase letters, digits and `-`).
    pub name: String,
    /// The image, pinned by digest: `<repository>[:<tag>]@sha256:<64 hex digits>`.
    pub image: String,
}

/// The app's entry in the sidebar (`[ui.nav]`, host interface 2): shown in the top group with
/// the inbox and events while the app is enabled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavSpec {
    /// The label.
    pub name: String,
    /// An icon name from LoAgent's icon set (lowercase letters, digits and `-`).
    pub icon: String,
    /// Where the badge count comes from: `inbox` (the app's open inbox items) or `app` (the
    /// backend sets it with `loagent/nav.badge`). No badge when unset.
    #[serde(default)]
    pub badge: Option<BadgeSource>,
}

/// Where a sidebar badge's count comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BadgeSource {
    /// The open inbox items the app created.
    Inbox,
    /// The number the backend last set.
    App,
}

/// What a runtime package provides: the files under `dir`, which loagentd serves at
/// `/runtimes/<id>/<path>` and gives the backends of the apps that require it
/// (`LOAGENT_RUNTIMES`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeSpec {
    /// The directory with the shared files, relative to the package.
    #[serde(default = "default_runtime_dir")]
    pub dir: String,
}

fn default_runtime_dir() -> String {
    "files".into()
}

/// What an app needs installed besides itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requires {
    /// Ids of runtime packages. Installing the app from the catalog installs them first; a
    /// runtime package cannot be removed while an installed app requires it.
    #[serde(default)]
    pub runtimes: Vec<String>,
}

/// An interface that runs in LoAgent's window (design v3 S2-8): an ES module loagentd serves
/// under `/apps/<id>/ui/`, which the window imports and mounts on a `<canvas>`. While it is
/// open, the agent's calls for its workspace go to it instead of the backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiSpec {
    /// The directory with the interface's files, relative to the package.
    #[serde(default = "default_ui_dir")]
    pub dir: String,
    /// The module to import, relative to `dir`. It exports
    /// `mount(canvas, { api, token, app, root, path })`.
    pub entry: String,
    /// The file extensions it opens (lowercase, without the leading dot). An extension may
    /// have several parts (`motion.yaml`); the longest one a file name ends with wins.
    #[serde(default)]
    pub opens: Vec<String>,
    /// Backend tools only the open interface can answer, such as a screenshot of what the user
    /// sees. The agent is offered them like the others; while no interface is open for its
    /// workspace, a call gets an error saying so instead of reaching the backend.
    #[serde(default)]
    pub tools: Vec<String>,
    /// The sidebar entry (host interface 2).
    #[serde(default)]
    pub nav: Option<NavSpec>,
    /// A place beside LoAgent's own pages where the interface also mounts, with `view` set to
    /// it (host interface 2). `conversation`: beside the Daily conversation, with its session
    /// id (the avatar app).
    #[serde(default)]
    pub panel: Option<String>,
}

/// The places an interface can ask for with `[ui] panel`.
pub const UI_PANELS: &[&str] = &["conversation"];

fn default_ui_dir() -> String {
    "ui".into()
}

/// The backend executable and how the host runs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendSpec {
    /// The executable, relative to the package directory (`bin/craft-word-backend`).
    pub command: String,
    /// Extra arguments.
    #[serde(default)]
    pub args: Vec<String>,
    /// Close the backend after this many seconds without a call; `0` keeps it running.
    #[serde(default = "default_idle_exit")]
    pub idle_exit_secs: u64,
    /// Time allowed to start and finish the handshake.
    #[serde(default = "default_startup_timeout")]
    pub startup_timeout_secs: u64,
    /// Time allowed for one tool call; `0` means no limit.
    #[serde(default = "default_call_timeout")]
    pub call_timeout_secs: u64,
    /// Always online (host interface 2): one backend for the whole app, started with loagentd,
    /// never closed for idleness, left running when loagentd stops (unless the user chose
    /// otherwise) and connected to again when it comes back. Its workspace is its data
    /// directory.
    #[serde(default)]
    pub resident: bool,
    /// The backend uses the platform's GUI and media frameworks without a window (WebKit,
    /// AVFoundation: the video app renders components in hidden WebViews). The sandbox then
    /// lets it reach the system's services and the GPU; its files and network stay confined.
    #[serde(default)]
    pub gui: bool,
}

fn default_idle_exit() -> u64 {
    600
}
fn default_startup_timeout() -> u64 {
    30
}
fn default_call_timeout() -> u64 {
    300
}

/// Which of the backend's tools the agent sees, and under what names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolsSpec {
    /// The agent sees each tool as `<prefix>__<tool>`; the id with `-` turned into `_` when
    /// unset.
    #[serde(default)]
    pub prefix: Option<String>,
    /// When set, only tools matching one of these patterns (`*` wildcards) are offered.
    #[serde(default)]
    pub allow: Option<Vec<String>>,
    /// Tools matching any of these patterns are hidden (after `allow`).
    #[serde(default)]
    pub deny: Vec<String>,
    /// A short guide for the model, put in front of every tool's description.
    #[serde(default)]
    pub hint: Option<String>,
}

/// What the app asks to be allowed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    /// Which files the backend may touch.
    #[serde(default)]
    pub files: FileAccess,
    /// Whether the backend may use the network.
    #[serde(default)]
    pub network: bool,
    /// The kinds of effects the app carries out for LoAgent (host interface 2), each
    /// `<tool prefix>.<name>` (`bot.send`). This is also the declaration that the app acts
    /// outside on the user's behalf (sends messages): such actions go through the effects
    /// queue, with review when the app's own policy asks for it.
    #[serde(default)]
    pub effects: Vec<String>,
    /// Credential categories the app may read and store in LoAgent's keychain
    /// (`qq-token`), lowercase letters, digits and `-`.
    #[serde(default)]
    pub credentials: Vec<String>,
    /// Service categories of the service proxy the app may call (`llm`, `vision`, `speech`…).
    #[serde(default)]
    pub services: Vec<String>,
    /// The memory banks the app may use: names starting with this prefix (`bot/`).
    #[serde(default)]
    pub memory: Option<String>,
    /// Whether the app may send triggers into intake, open events and add inbox items.
    #[serde(default)]
    pub intake: bool,
    /// Whether the app may create controlled projects (and set their policy).
    #[serde(default)]
    pub projects: bool,
    /// Kinds of artifacts the app may write in the artifact repository (`prompt`,
    /// `playbook`), each named `<tool prefix>-…`.
    #[serde(default)]
    pub artifacts: Vec<String>,
    /// Whether the app may read the agents' state (host interface 3): only the public version,
    /// whose text LoAgent has already redacted (`agents = "public"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<AgentsAccess>,
    /// Whether the app may report its accounts and their connections to LoAgent (host
    /// interface 4, `loagent/connections.report`): states only, never credentials or settings.
    /// The settings' 「连接」 section lists what every app reported.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub connections: bool,
    /// Whether the app may keep outside calendars in LoAgent's calendar (host interface 4,
    /// `loagent/agenda.*`, `agenda = "external"`): only calendars it made for its own accounts,
    /// never the local ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agenda: Option<AgendaAccess>,
    /// Whether the app may see and read people in LoAgent's contacts (host interface 4,
    /// `loagent/contacts.*`, S4-8): only what it saw itself, in each of its scopes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub contacts: bool,
}

/// How much of LoAgent's calendar an app may touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgendaAccess {
    /// The outside calendars of its own accounts.
    External,
}

/// How much of the agents' state an app may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentsAccess {
    /// The public version: states, fixed words, and titles only after redaction.
    Public,
}

impl Permissions {
    /// Whether any permission of host interface 2 is asked for.
    fn uses_v2(&self) -> bool {
        !self.effects.is_empty()
            || !self.credentials.is_empty()
            || !self.services.is_empty()
            || self.memory.is_some()
            || self.intake
            || self.projects
            || !self.artifacts.is_empty()
    }
}

/// Which files a backend may touch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileAccess {
    /// Only its own data directory.
    None,
    /// The workspace root (project or Daily directory), read and write.
    #[default]
    Workspace,
}

/// The project an app wraps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upstream {
    /// Repository URL.
    pub repo: String,
    /// The pinned commit.
    pub rev: String,
    /// Its license.
    #[serde(default)]
    pub license: String,
}

/// Why a manifest was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError(pub String);

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "app.toml: {}", self.0)
    }
}

impl std::error::Error for ManifestError {}

impl Manifest {
    /// Parses and validates `app.toml`.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let m: Manifest = toml::from_str(text).map_err(|e| ManifestError(e.to_string()))?;
        m.validate()?;
        Ok(m)
    }

    /// Reads `<dir>/app.toml`.
    pub fn read(dir: &Path) -> Result<Self, ManifestError> {
        let path = dir.join("app.toml");
        let text = std::fs::read_to_string(&path)
            .map_err(|e| ManifestError(format!("{}: {e}", path.display())))?;
        Self::parse(&text)
    }

    /// The prefix of the agent-visible tool names.
    pub fn tool_prefix(&self) -> String {
        self.tools
            .prefix
            .clone()
            .unwrap_or_else(|| self.id.replace('-', "_"))
    }

    /// Checks the rules a parsed manifest must also follow.
    pub fn validate(&self) -> Result<(), ManifestError> {
        let err = |m: String| Err(ManifestError(m));
        if !valid_id(&self.id) {
            return err(format!(
                "id `{}`: use lowercase letters, digits and `-`, starting with a letter, at most 40",
                self.id
            ));
        }
        if self.name.trim().is_empty() {
            return err("name is empty".into());
        }
        if self.version.is_empty()
            || !self
                .version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'))
        {
            return err(format!(
                "version `{}`: use letters, digits, `.`, `-`, `+` and `_`",
                self.version
            ));
        }
        if self.host_api < MIN_HOST_API || self.host_api > HOST_API {
            return err(format!(
                "host_api {} is not supported; this LoAgent speaks {MIN_HOST_API} to {HOST_API}",
                self.host_api
            ));
        }
        let prefix = self.tool_prefix();
        if prefix.is_empty()
            || prefix.len() > 20
            || !prefix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return err(format!(
                "tools.prefix `{prefix}`: use at most 20 lowercase letters, digits and `_`"
            ));
        }
        if let Some(b) = &self.backend
            && !inside(&b.command)
        {
            return err(format!(
                "backend.command `{}` must be a path inside the package",
                b.command
            ));
        }
        if let Some(ui) = &self.ui {
            if !inside(&ui.dir) || !inside(&ui.entry) {
                return err(format!(
                    "ui.dir `{}` and ui.entry `{}` must be paths inside the package",
                    ui.dir, ui.entry
                ));
            }
            if let Some(bad) = ui.opens.iter().find(|e| {
                e.split('.').any(|part| {
                    part.is_empty()
                        || !part
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                })
            }) {
                return err(format!(
                    "ui.opens `{bad}`: give extensions in lowercase letters and digits, without the leading dot"
                ));
            }
            if let Some(bad) = ui.tools.iter().find(|t| t.is_empty() || t.contains('*')) {
                return err(format!(
                    "ui.tools `{bad}`: give the backend's tool names, without wildcards"
                ));
            }
            if let Some(panel) = &ui.panel {
                if !UI_PANELS.contains(&panel.as_str()) {
                    return err(format!(
                        "ui.panel `{panel}`: one of {}",
                        UI_PANELS.join(", ")
                    ));
                }
                if self.host_api < 2 {
                    return err("ui.panel needs host_api = 2".into());
                }
            }
        }
        if self.nav.is_some() && self.ui.as_ref().is_some_and(|u| u.nav.is_some()) {
            return err("write the sidebar entry once: [nav] or [ui.nav]".into());
        }
        if let Some(nav) = self.nav_spec() {
            if nav.name.trim().is_empty() || nav.name.chars().count() > 20 {
                return err("nav.name: give a label of 1 to 20 characters".into());
            }
            if !slug(&nav.icon, 40) {
                return err(format!(
                    "nav.icon `{}`: use lowercase letters, digits and `-`",
                    nav.icon
                ));
            }
        }
        self.validate_v2(&prefix)
    }

    /// The fields of host interface 2.
    fn validate_v2(&self, prefix: &str) -> Result<(), ManifestError> {
        let err = |m: String| Err(ManifestError(m));
        let resident = self.backend.as_ref().is_some_and(|b| b.resident);
        let nav = self.nav_spec().is_some();
        if self.host_api < 2
            && (resident || nav || self.permissions.uses_v2() || !self.containers.is_empty())
        {
            return err(
                "backend.resident, nav, [[containers]] and the permissions effects, \
                 credentials, services, memory, intake, projects and artifacts need host_api = 2"
                    .into(),
            );
        }
        if let Some(bad) = self
            .permissions
            .artifacts
            .iter()
            .find(|k| !matches!(k.as_str(), "prompt" | "playbook"))
        {
            return err(format!(
                "permissions.artifacts `{bad}`: apps may write `prompt` and `playbook`"
            ));
        }
        let p = &self.permissions;
        if p.agents.is_some() && self.host_api < 3 {
            return err("permissions.agents needs host_api = 3".into());
        }
        if p.connections && self.host_api < 4 {
            return err("permissions.connections needs host_api = 4".into());
        }
        if p.agenda.is_some() && self.host_api < 4 {
            return err("permissions.agenda needs host_api = 4".into());
        }
        if p.contacts && self.host_api < 4 {
            return err("permissions.contacts needs host_api = 4".into());
        }
        if !self.actions.is_empty() && self.host_api < 4 {
            return err("[actions] needs host_api = 4".into());
        }
        for name in self.actions.keys() {
            if name.contains('.') {
                if !p.effects.contains(name) {
                    return err(format!(
                        "actions.\"{name}\": an effect kind must be listed in permissions.effects"
                    ));
                }
            } else if name.is_empty() || name.contains('*') {
                return err(format!(
                    "actions `{name}`: give the backend's tool name (no wildcards) or an effect kind"
                ));
            }
        }
        for kind in &p.effects {
            let name = kind.strip_prefix(prefix).and_then(|r| r.strip_prefix('.'));
            if !name.is_some_and(|n| {
                !n.is_empty()
                    && n.len() <= 40
                    && n.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.'
                    })
            }) {
                return err(format!(
                    "permissions.effects `{kind}`: name effect kinds `{prefix}.<name>` (lowercase letters, digits, `_` and `.`)"
                ));
            }
        }
        for (what, list) in [("credentials", &p.credentials), ("services", &p.services)] {
            if let Some(bad) = list.iter().find(|c| !slug(c, 40)) {
                return err(format!(
                    "permissions.{what} `{bad}`: use lowercase letters, digits and `-`"
                ));
            }
        }
        if let Some(memory) = &p.memory {
            let reserved = ["global/", "project/", "event/"];
            if !memory.ends_with('/')
                || memory.len() < 2
                || reserved.iter().any(|r| memory.starts_with(r))
                || !memory.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'/')
                })
            {
                return err(format!(
                    "permissions.memory `{memory}`: give a bank prefix ending in `/` (lowercase \
                     letters, digits, `-`, `_`), not under global/, project/ or event/"
                ));
            }
        }
        let mut names = std::collections::BTreeSet::new();
        for c in &self.containers {
            if !slug(&c.name, 40) || !names.insert(c.name.as_str()) {
                return err(format!(
                    "containers `{}`: give each container a different name of lowercase letters, digits and `-`",
                    c.name
                ));
            }
            if !pinned_image(&c.image) {
                return err(format!(
                    "containers.{}: image `{}` must be pinned by digest (`…@sha256:<64 hex digits>`)",
                    c.name, c.image
                ));
            }
        }
        if let Some(rt) = &self.runtime {
            if self.backend.is_some() || self.ui.is_some() {
                return err("a runtime package ([runtime]) has no backend and no interface".into());
            }
            if !inside(&rt.dir) {
                return err(format!(
                    "runtime.dir `{}` must be a path inside the package",
                    rt.dir
                ));
            }
            if !self.requires.runtimes.is_empty() {
                return err("a runtime package cannot require other runtime packages".into());
            }
        }
        if let Some(bad) = self
            .requires
            .runtimes
            .iter()
            .find(|r| !valid_id(r) || **r == self.id)
        {
            return err(format!(
                "requires.runtimes `{bad}`: give runtime package ids"
            ));
        }
        Ok(())
    }

    /// The sidebar entry: `[nav]`, or `[ui.nav]`.
    pub fn nav_spec(&self) -> Option<&NavSpec> {
        self.nav
            .as_ref()
            .or_else(|| self.ui.as_ref().and_then(|u| u.nav.as_ref()))
    }

    /// Whether this is a runtime package.
    pub fn is_runtime(&self) -> bool {
        self.runtime.is_some()
    }
}

/// Lowercase letters, digits and `-`, starting with a letter, at most `max` bytes.
fn slug(s: &str, max: usize) -> bool {
    let mut bytes = s.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && s.len() <= max
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `<repository>[:<tag>]@sha256:<64 lowercase hex digits>`.
fn pinned_image(image: &str) -> bool {
    let Some((repo, digest)) = image.split_once("@sha256:") else {
        return false;
    };
    !repo.is_empty()
        && !repo.contains(char::is_whitespace)
        && digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A non-empty relative path that stays inside the package.
fn inside(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn valid_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && id.len() <= 40
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
id = "craft-word"
name = "WordCraft"
version = "0.1.0"
host_api = 1
[backend]
command = "bin/craft-word-backend"
[tools]
prefix = "word"
deny = ["ui_*"]
"#;

    #[test]
    fn parses_with_defaults() -> Result<(), ManifestError> {
        let m = Manifest::parse(MINIMAL)?;
        assert_eq!(m.tool_prefix(), "word");
        let b = m.backend.ok_or(ManifestError("no backend".into()))?;
        assert_eq!(b.idle_exit_secs, 600);
        assert_eq!(m.permissions.files, FileAccess::Workspace);
        assert!(!m.permissions.network);
        Ok(())
    }

    #[test]
    fn parses_an_interface() -> Result<(), ManifestError> {
        let m = Manifest::parse(&format!(
            "{MINIMAL}[ui]\nentry = \"index.js\"\nopens = [\"docx\", \"odt\"]\ntools = [\"screenshot\"]\n"
        ))?;
        let ui = m.ui.ok_or(ManifestError("no ui".into()))?;
        assert_eq!(
            (ui.dir.as_str(), ui.entry.as_str(), ui.opens.len()),
            ("ui", "index.js", 2)
        );
        assert_eq!(ui.tools, ["screenshot"]);
        assert!(Manifest::parse(MINIMAL)?.ui.is_none());
        Ok(())
    }

    #[test]
    fn parses_runtimes() -> Result<(), ManifestError> {
        let rt = Manifest::parse(
            "id = \"craft-runtime\"\nname = \"R\"\nversion = \"1\"\nhost_api = 1\n[runtime]\n",
        )?;
        assert!(rt.is_runtime());
        assert_eq!(rt.runtime.map(|r| r.dir).as_deref(), Some("files"));
        let app = Manifest::parse(&format!(
            "{MINIMAL}[requires]\nruntimes = [\"craft-runtime\"]\n[ui]\nentry = \"i.js\"\nopens = [\"motion.yaml\"]\n"
        ))?;
        assert_eq!(app.requires.runtimes, ["craft-runtime"]);
        assert!(!app.is_runtime());
        for bad in [
            format!("{MINIMAL}[runtime]\n"),
            "id = \"r\"\nname = \"R\"\nversion = \"1\"\nhost_api = 1\n[runtime]\ndir = \"../x\"\n"
                .to_owned(),
            format!("{MINIMAL}[requires]\nruntimes = [\"Bad\"]\n"),
            format!("{MINIMAL}[ui]\nentry = \"i.js\"\nopens = [\".yaml\"]\n"),
        ] {
            assert!(Manifest::parse(&bad).is_err(), "{bad}");
        }
        Ok(())
    }

    #[test]
    fn default_prefix_comes_from_the_id() -> Result<(), ManifestError> {
        let m =
            Manifest::parse("id = \"craft-grid\"\nname = \"G\"\nversion = \"1\"\nhost_api = 1\n")?;
        assert_eq!(m.tool_prefix(), "craft_grid");
        Ok(())
    }

    const V2: &str = r#"
id = "bots"
name = "Bot"
version = "0.1.0"
host_api = 2
[backend]
command = "bin/bots"
resident = true
[tools]
prefix = "bot"
[permissions]
files = "none"
effects = ["bot.send"]
credentials = ["qq-token"]
services = ["llm"]
memory = "bot/"
intake = true
projects = true
[ui]
entry = "index.js"
[ui.nav]
name = "Bot"
icon = "bot"
badge = "inbox"
[[containers]]
name = "napcat"
image = "mlikiowa/napcat-docker:v4@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
"#;

    #[test]
    fn parses_host_interface_2() -> Result<(), ManifestError> {
        let m = Manifest::parse(V2)?;
        assert!(m.backend.as_ref().is_some_and(|b| b.resident));
        assert_eq!(m.permissions.effects, ["bot.send"]);
        assert_eq!(m.permissions.memory.as_deref(), Some("bot/"));
        let nav =
            m.ui.and_then(|u| u.nav)
                .ok_or(ManifestError("no nav".into()))?;
        assert_eq!(nav.badge, Some(BadgeSource::Inbox));
        assert_eq!(m.containers[0].name, "napcat");
        Ok(())
    }

    #[test]
    fn outside_calendars_need_host_interface_4() -> Result<(), ManifestError> {
        let v4 = V2.replace("host_api = 2", "host_api = 4");
        let with = v4.replace(
            "projects = true\n",
            "projects = true\nagenda = \"external\"\n",
        );
        assert_eq!(
            Manifest::parse(&with)?.permissions.agenda,
            Some(AgendaAccess::External)
        );
        assert!(Manifest::parse(&v4)?.permissions.agenda.is_none());
        assert!(Manifest::parse(&with.replace("host_api = 4", "host_api = 3")).is_err());
        assert!(Manifest::parse(&with.replace("\"external\"", "\"all\"")).is_err());
        Ok(())
    }

    #[test]
    fn connections_need_host_interface_4() -> Result<(), ManifestError> {
        let v4 = V2.replace("host_api = 2", "host_api = 4");
        let with = v4.replace("projects = true\n", "projects = true\nconnections = true\n");
        assert!(Manifest::parse(&with)?.permissions.connections);
        assert!(!Manifest::parse(&v4)?.permissions.connections);
        assert!(Manifest::parse(&with.replace("host_api = 4", "host_api = 3")).is_err());
        Ok(())
    }

    #[test]
    fn contacts_need_host_interface_4() -> Result<(), ManifestError> {
        let v4 = V2.replace("host_api = 2", "host_api = 4");
        let with = v4.replace("projects = true\n", "projects = true\ncontacts = true\n");
        assert!(Manifest::parse(&with)?.permissions.contacts);
        assert!(!Manifest::parse(&v4)?.permissions.contacts);
        assert!(Manifest::parse(&with.replace("host_api = 4", "host_api = 3")).is_err());
        Ok(())
    }

    #[test]
    fn agents_need_host_interface_3() -> Result<(), ManifestError> {
        let v3 = V2.replace("host_api = 2", "host_api = 3") + "";
        let with = v3.replace(
            "projects = true
",
            "projects = true
agents = \"public\"
",
        );
        let m = Manifest::parse(&with)?;
        assert_eq!(m.permissions.agents, Some(AgentsAccess::Public));
        assert_eq!(Manifest::parse(&v3)?.permissions.agents, None);
        // Version 2 cannot ask for it, and there is no other level.
        assert!(Manifest::parse(&with.replace("host_api = 3", "host_api = 2")).is_err());
        assert!(Manifest::parse(&with.replace("\"public\"", "\"full\"")).is_err());
        Ok(())
    }

    #[test]
    fn nav_without_an_interface() -> Result<(), ManifestError> {
        let without_ui = V2.replace("[ui]\nentry = \"index.js\"\n[ui.nav]", "[nav]");
        let m = Manifest::parse(&without_ui)?;
        assert!(m.ui.is_none());
        assert_eq!(m.nav_spec().map(|n| n.icon.as_str()), Some("bot"));
        // A panel beside the conversation; only known places.
        let panel = V2.replace(
            "[ui]\nentry = \"index.js\"\n",
            "[ui]\nentry = \"index.js\"\npanel = \"conversation\"\n",
        );
        assert_eq!(
            Manifest::parse(&panel)?.ui.and_then(|u| u.panel).as_deref(),
            Some("conversation")
        );
        assert!(Manifest::parse(&panel.replace("\"conversation\"", "\"sidebar\"")).is_err());
        // Not both.
        let both = format!("{V2}[nav]\nname = \"B\"\nicon = \"bot\"\n");
        assert!(Manifest::parse(&both).is_err());
        // Only for host interface 2.
        assert!(Manifest::parse(&without_ui.replace("host_api = 2", "host_api = 1")).is_err());
        // Artifact kinds.
        let art = V2.replace(
            "projects = true",
            "projects = true\nartifacts = [\"prompt\"]",
        );
        assert_eq!(Manifest::parse(&art)?.permissions.artifacts, ["prompt"]);
        assert!(
            Manifest::parse(&V2.replace(
                "projects = true",
                "projects = true\nartifacts = [\"skill\"]"
            ))
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn refuses_bad_v2_fields() {
        let digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let bad = [
            V2.replace("host_api = 2", "host_api = 1"),
            V2.replace("\"bot.send\"", "\"send\""),
            V2.replace("\"bot.send\"", "\"mail.send\""),
            V2.replace("\"qq-token\"", "\"QQ\""),
            V2.replace("\"bot/\"", "\"bot\""),
            V2.replace("\"bot/\"", "\"project/\""),
            V2.replace("icon = \"bot\"", "icon = \"Bot Icon\""),
            V2.replace("badge = \"inbox\"", "badge = \"mail\""),
            V2.replace(&format!("@sha256:{digest}"), ":latest"),
            V2.replace(digest, "1234"),
            format!("{V2}[[containers]]\nname = \"napcat\"\nimage = \"x@sha256:{digest}\"\n"),
        ];
        for text in bad {
            assert!(Manifest::parse(&text).is_err(), "accepted: {text}");
        }
    }

    #[test]
    fn refuses_bad_manifests() {
        let bad = [
            MINIMAL.replace("craft-word", "Craft_Word"),
            MINIMAL.replace("host_api = 1", "host_api = 5"),
            MINIMAL.replace("host_api = 1", "host_api = 0"),
            MINIMAL.replace("bin/craft-word-backend", "../outside"),
            MINIMAL.replace("bin/craft-word-backend", "/usr/bin/true"),
            format!("{MINIMAL}[ui]\nentry = \"../x.js\"\n"),
            format!("{MINIMAL}[ui]\ndir = \"/abs\"\nentry = \"x.js\"\n"),
            format!("{MINIMAL}[ui]\nentry = \"x.js\"\nopens = [\".docx\"]\n"),
            format!("{MINIMAL}[ui]\nentry = \"x.js\"\nopens = [\"DOCX\"]\n"),
            format!("{MINIMAL}[ui]\nentry = \"x.js\"\ntools = [\"ui_*\"]\n"),
            MINIMAL.replace("0.1.0", "1/2"),
            MINIMAL.replace("prefix = \"word\"", "prefix = \"Word\""),
            format!("{MINIMAL}\nsurprise = 1\n"),
        ];
        for text in bad {
            assert!(Manifest::parse(&text).is_err(), "accepted: {text}");
        }
    }

    /// How a mailbox and calendar app would declare the levels the user set (Q4-13).
    const MAIL_AND_CALENDAR: &str = r#"
id = "mail"
name = "Mail"
version = "0.1.0"
host_api = 4
[backend]
command = "bin/mail"
[tools]
prefix = "mail"
[permissions]
effects = ["mail.send", "mail.reply", "mail.delete"]
[actions.mark_read]
level = 1
[actions.archive]
level = 1
[actions.move]
level = 1
[actions."mail.send"]
level = 3
[actions."mail.reply"]
level = 3
[actions."mail.delete"]
level = 4
[actions.event_put]
level = 1
raise = { attendees = 3 }
[actions.event_decline]
level = 2
[actions.event_remove_own_copy]
level = 2
"#;

    #[test]
    fn apps_declare_the_levels_of_their_actions() -> Result<(), ManifestError> {
        use crate::action::ActionLevel;
        let m = Manifest::parse(MAIL_AND_CALENDAR)?;
        assert_eq!(m.actions["mail.send"].level, ActionLevel::EachTime);
        assert_eq!(m.actions["mail.delete"].level, ActionLevel::Irreversible);
        let put = &m.actions["event_put"];
        assert_eq!(
            put.level_for(&serde_json::json!({"attendees": ["a@example.com"]})),
            ActionLevel::EachTime
        );
        assert_eq!(put.level_for(&serde_json::json!({})), ActionLevel::Own);
        for (bad, why) in [
            (
                MAIL_AND_CALENDAR.replace("host_api = 4", "host_api = 3"),
                "host_api",
            ),
            (
                MAIL_AND_CALENDAR.replace("\"mail.send\", ", ""),
                "an effect kind must be listed",
            ),
            (
                MAIL_AND_CALENDAR.replace(
                    "[actions.move]
level = 1",
                    "[actions.move]
level = 5",
                ),
                "0 to 4",
            ),
            (
                MAIL_AND_CALENDAR.replace("[actions.move]", "[actions.\"mo*\"]"),
                "wildcards",
            ),
        ] {
            let e = Manifest::parse(&bad).err().map(|e| e.0).unwrap_or_default();
            assert!(e.contains(why), "{why}: {e}");
        }
        Ok(())
    }
}
