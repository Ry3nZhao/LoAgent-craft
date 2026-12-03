//! The `loagent/*` messages of the app protocol (host interface 2), on the same connection as
//! MCP. Both sides may send requests: the app asks the host for intake, effects, projects,
//! credentials, containers, services and the open interface; the host asks the app to carry
//! out effects.
//!
//! Every type here is exported to TypeScript (`app/shared/api/app-protocol`) for the
//! interface side of the SDK (`app/shared/app-sdk.ts`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// The method names.
pub mod method {
    // ----- app → host -----
    /// [`RegisterEffects`] → [`Registered`].
    pub const EFFECTS_REGISTER: &str = "loagent/effects.register";
    /// [`EnqueueEffect`] → [`Enqueued`].
    pub const EFFECTS_ENQUEUE: &str = "loagent/effects.enqueue";
    /// [`EffectRef`] → [`EffectStatus`].
    pub const EFFECTS_STATE: &str = "loagent/effects.state";
    /// [`SubmitTrigger`] → [`Intake`].
    pub const TRIGGERS_SUBMIT: &str = "loagent/triggers.submit";
    /// [`OpenEvent`] → [`OpenedEvent`].
    pub const EVENTS_OPEN: &str = "loagent/events.open";
    /// [`CloseEvent`] → `{}`.
    pub const EVENTS_CLOSE: &str = "loagent/events.close";
    /// [`AddInbox`] → [`AddedInbox`].
    pub const INBOX_ADD: &str = "loagent/inbox.add";
    /// [`UpdateInbox`] → `{}`: changes an open item the app added.
    pub const INBOX_UPDATE: &str = "loagent/inbox.update";
    /// [`CloseInbox`] → `{}`: resolves an open item the app added (it no longer applies).
    pub const INBOX_CLOSE: &str = "loagent/inbox.close";
    /// [`CreateProject`] → [`ControlledProject`].
    pub const PROJECTS_CREATE: &str = "loagent/projects.create";
    /// [`SetPolicy`] → [`ControlledProject`].
    pub const PROJECTS_SET_POLICY: &str = "loagent/projects.setPolicy";
    /// [`GetCredential`] → [`Credential`].
    pub const CREDENTIALS_GET: &str = "loagent/credentials.get";
    /// [`SetCredential`] → `{}`.
    pub const CREDENTIALS_SET: &str = "loagent/credentials.set";
    /// [`StartContainer`] → [`ContainerStatus`].
    pub const CONTAINERS_START: &str = "loagent/containers.start";
    /// [`ContainerRef`] → [`ContainerStatus`].
    pub const CONTAINERS_STOP: &str = "loagent/containers.stop";
    /// [`ContainerRef`] → [`ContainerStatus`].
    pub const CONTAINERS_STATUS: &str = "loagent/containers.status";
    /// [`Complete`] → [`Completed`].
    pub const SERVICES_COMPLETE: &str = "loagent/services.complete";
    /// [`Embed`] → [`Embedded`].
    pub const SERVICES_EMBED: &str = "loagent/services.embed";
    /// [`Transcribe`] → [`Transcribed`].
    pub const SERVICES_TRANSCRIBE: &str = "loagent/services.transcribe";
    /// [`UsageQuery`] → [`Usage`]: what the app's model calls used.
    pub const SERVICES_USAGE: &str = "loagent/services.usage";
    /// [`WriteArtifact`] → [`ArtifactVersion`].
    pub const ARTIFACTS_WRITE: &str = "loagent/artifacts.write";
    /// [`ReadArtifact`] → [`ArtifactText`].
    pub const ARTIFACTS_READ: &str = "loagent/artifacts.read";
    /// [`ArtifactHistoryQuery`] → [`ArtifactHistory`].
    pub const ARTIFACTS_HISTORY: &str = "loagent/artifacts.history";
    /// [`Recall`] → [`Recalled`].
    pub const MEMORY_RECALL: &str = "loagent/memory.recall";
    /// [`Remember`] → `{}`.
    pub const MEMORY_WRITE: &str = "loagent/memory.write";
    /// [`UiRequest`] → whatever the interface answers.
    pub const UI_REQUEST: &str = "loagent/ui.request";
    /// [`UiRef`] → [`UiStatus`].
    pub const UI_STATUS: &str = "loagent/ui.status";
    /// [`NavBadge`] → `{}`.
    pub const NAV_BADGE: &str = "loagent/nav.badge";
    /// `{}` → [`AgentList`] (host interface 3, `permissions.agents`): the public version.
    pub const AGENTS_LIST: &str = "loagent/agents.list";
    /// [`ConnectionsReport`] → `{}` (host interface 4, `permissions.connections`): the app's
    /// accounts and connections as they are now, replacing what it reported before.
    pub const CONNECTIONS_REPORT: &str = "loagent/connections.report";
    /// `{}` → [`AgendaCalendars`] (host interface 4, `permissions.agenda`): the app's outside
    /// calendars in LoAgent's calendar.
    pub const AGENDA_CALENDARS: &str = "loagent/agenda.calendars";
    /// [`PutCalendar`] → [`ExternalCalendar`]: makes or renames one of them.
    pub const AGENDA_CALENDAR_PUT: &str = "loagent/agenda.calendarPut";
    /// [`CalendarRef`] → `{}`: removes one, with its entries.
    pub const AGENDA_CALENDAR_REMOVE: &str = "loagent/agenda.calendarRemove";
    /// [`CalendarRef`] → [`AgendaEntries`]: a calendar's entries.
    pub const AGENDA_ITEMS: &str = "loagent/agenda.items";
    /// [`PutEntry`] → [`PutEntryResult`]: writes the service's version of an entry.
    pub const AGENDA_PUT: &str = "loagent/agenda.put";
    /// [`RemoveEntry`] → [`RemovedEntry`]: the entry went away at the service.
    pub const AGENDA_REMOVE: &str = "loagent/agenda.remove";
    /// [`PushedEntry`] → [`PutEntryResult`]: the app pushed a local entry; where it is now.
    pub const AGENDA_PUSHED: &str = "loagent/agenda.pushed";
    /// [`ChangesQuery`] → [`LocalChanges`]: what the user and agents changed on those calendars.
    pub const AGENDA_CHANGES: &str = "loagent/agenda.changes";
    /// [`SeeContact`] → [`ContactRef`] (host interface 4, `permissions.contacts`): the app saw
    /// an identity in one of its scopes; the person it belongs to (made the first time).
    pub const CONTACTS_SEE: &str = "loagent/contacts.see";
    /// [`FindContacts`] → [`ContactList`]: people in the scope whose names, identities or the
    /// app's note contain the query.
    pub const CONTACTS_FIND: &str = "loagent/contacts.find";
    /// [`ContactQuery`] → [`ContactView`]: one person as the scope saw them (`NOT_FOUND`
    /// outside it).
    pub const CONTACTS_GET: &str = "loagent/contacts.get";
    /// [`NoteContact`] → `{}`: replaces the scope's note on a person.
    pub const CONTACTS_NOTE: &str = "loagent/contacts.note";
    /// [`ProposeContactMerge`] → [`ProposedMerge`]: two people of the scope are the same; the
    /// user decides in the inbox.
    pub const CONTACTS_PROPOSE_MERGE: &str = "loagent/contacts.proposeMerge";
    /// [`SplitIdentity`] → [`ContactRef`]: an identity of the scope becomes a person of its own.
    pub const CONTACTS_SPLIT: &str = "loagent/contacts.split";
    /// [`ImportContacts`] → [`ImportedContacts`]: people from the app's own older records;
    /// importing again gives the same people.
    pub const CONTACTS_IMPORT: &str = "loagent/contacts.import";

    // ----- host → app -----
    /// [`RunEffect`] → [`EffectOutcome`].
    pub const EFFECTS_RUN: &str = "loagent/effects.run";
    /// Notification [`EffectSettled`].
    pub const EFFECTS_SETTLED: &str = "loagent/effects.settled";
    /// Notification [`PolicyDecided`].
    pub const PROJECTS_POLICY_DECIDED: &str = "loagent/projects.policyDecided";
    /// Notification [`InboxAnswered`].
    pub const INBOX_ANSWERED: &str = "loagent/inbox.answered";
    /// Notification [`UiChanged`].
    pub const UI_CHANGED: &str = "loagent/ui.changed";
    /// Notification [`TurnEnded`]: a turn in a project the app controls ended.
    pub const TURNS_ENDED: &str = "loagent/turns.ended";
    /// Notification [`AgentsChanged`] (host interface 3, `permissions.agents`): agents whose
    /// state changed, in the public version.
    pub const AGENTS_CHANGED: &str = "loagent/agents.changed";
    /// Notification, no parameters: a resident backend should exit (the user turned the app
    /// off, or LoAgent quits without keeping resident apps online).
    pub const EXIT: &str = "loagent/exit";
    /// Notification `{"stay": bool}` to a resident backend: whether it keeps running when its
    /// connection ends without `loagent/exit` (LoAgent was killed or crashed). LoAgent sends the
    /// user's 「保持在线」 after connecting and when it changes, and `true` just before it quits
    /// keeping the backend online. A backend that never heard it stays (older LoAgent).
    pub const STAY_ONLINE: &str = "loagent/stayOnline";
}

// ---------- tool calls ----------

/// The key of the host's part of a `tools/call`'s `_meta`: `_meta.loagent` is a [`CallMeta`].
pub const META_KEY: &str = "loagent";

/// Where a tool call comes from (host interface 2): the host puts it in every `tools/call` it
/// sends a backend, as `_meta.loagent`. Only the host writes it; a backend can trust it. Read
/// it with [`CallMeta::of`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct CallMeta {
    /// The session whose turn called the tool; none for a call from the app's interface or
    /// the command line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session_id: Option<String>,
    /// That turn's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_id: Option<String>,
    /// The session's event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub event_id: Option<String>,
    /// The session's project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<String>,
    /// Who started the turn (or made the call): the user, or anyone else.
    #[serde(default)]
    pub identity: Identity,
    /// How it reached LoAgent.
    #[serde(default)]
    pub origin: Origin,
}

impl CallMeta {
    /// A call the user made in LoAgent outside any session: from the app's interface, or the
    /// command line.
    pub fn user() -> Self {
        Self {
            identity: Identity::You,
            origin: Origin::Loagent,
            ..Self::default()
        }
    }

    /// The host's meta in the params of a `tools/call`, if there is one.
    pub fn of(params: &Value) -> Option<Self> {
        let meta = params.get("_meta")?.get(META_KEY)?;
        serde_json::from_value(meta.clone()).ok()
    }
}

/// How a turn (or a call) reached LoAgent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "app-protocol/")]
pub enum Origin {
    /// The user in LoAgent itself: typed in a session, answered the inbox, used the app's
    /// interface or the command line.
    Loagent,
    /// A trigger an app delivered (a platform message, which may still be the user's own).
    App,
    /// Anything else: a schedule, a sub-agent reporting back, LoAgent itself.
    #[default]
    Other,
}

/// A turn in a session of a project the app controls ended (`loagent/turns.ended`). A
/// notification: it is not sent again when the backend was not connected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct TurnEnded {
    pub session_id: String,
    pub turn_id: String,
    #[ts(optional)]
    pub event_id: Option<String>,
    pub project_id: String,
    /// `completed`, `stopped` or `failed`.
    pub status: String,
    #[ts(optional)]
    pub error: Option<String>,
    /// The last text the model wrote in the turn (empty when it wrote none).
    pub final_text: String,
    pub identity: Identity,
    pub origin: Origin,
    /// The app's own tools the turn called (their names in the app), in order.
    pub tools: Vec<String>,
}

// ---------- agents (host interface 3) ----------

/// What an agent is. Before agents have their own structure (S4-3a) they are the sessions that
/// exist: Daily, chats, and events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "app-protocol/")]
pub enum AgentKind {
    Daily,
    Chat,
    Event,
    /// A project's own agent (S4-3a).
    Project,
}

impl AgentKind {
    /// The fixed name shown for it (never text from the session).
    pub fn words(self) -> &'static str {
        match self {
            Self::Daily => "Daily",
            Self::Chat => "对话",
            Self::Event => "事件",
            Self::Project => "项目",
        }
    }
}

/// The four states, in the order they are derived: the first that applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "app-protocol/")]
pub enum AgentStatus {
    /// Something waits for the user: a question, a review, an approval.
    Waiting,
    /// It failed and the user should decide.
    Failed,
    /// A turn or a worker is running.
    Working,
    /// Anything else (queued, paused, waiting for a trigger, done): see the detail.
    Idle,
}

/// The finer state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "app-protocol/")]
pub enum AgentDetail {
    AwaitingApproval,
    AwaitingAnswer,
    AwaitingReview,
    Failed,
    DeliveryFailed,
    /// Its last turn ended with an error and none came after.
    TurnFailed,
    Working,
    Queued,
    WaitingForDevice,
    Paused,
    WaitingForTrigger,
    Done,
    Closed,
    /// A conversation with no turn running and nothing waiting.
    Idle,
}

impl AgentDetail {
    /// The fixed words shown for it.
    pub fn words(self) -> &'static str {
        match self {
            Self::AwaitingApproval => "等你批准",
            Self::AwaitingAnswer => "等你回答",
            Self::AwaitingReview => "等你审阅",
            Self::Failed => "失败待决定",
            Self::DeliveryFailed => "投递失败",
            Self::TurnFailed => "出错了",
            Self::Working => "在干活",
            Self::Queued => "排队",
            Self::WaitingForDevice => "等电脑上线",
            Self::Paused => "已暂停",
            Self::WaitingForTrigger => "等触发",
            Self::Done => "做完了",
            Self::Closed => "已关闭",
            Self::Idle => "空闲",
        }
    }
}

/// What it is doing, as one of a fixed set: from the kind of tool it calls, never its
/// arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "app-protocol/")]
pub enum AgentActivity {
    ReadingFiles,
    WritingFiles,
    RunningCommand,
    BrowsingWeb,
    Dispatching,
    Planning,
    Memory,
    /// One of an app's tools; `app` is the app's name from its manifest.
    UsingApp {
        app: String,
    },
    /// No tool runs; the model is writing.
    Thinking,
}

impl AgentActivity {
    /// The fixed words shown for it.
    pub fn words(&self) -> String {
        match self {
            Self::ReadingFiles => "在读文件".into(),
            Self::WritingFiles => "在写文件".into(),
            Self::RunningCommand => "在跑命令".into(),
            Self::BrowsingWeb => "在查网页".into(),
            Self::Dispatching => "在分派工作".into(),
            Self::Planning => "在做计划".into(),
            Self::Memory => "在翻记忆".into(),
            Self::UsingApp { app } => format!("在用「{app}」"),
            Self::Thinking => "在想".into(),
        }
    }
}

/// The sub-agents under an agent that are working and that wait for the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct AgentChildren {
    pub working: u32,
    pub waiting: u32,
}

/// An agent's state as apps see it: every field is a fixed word or a number, except `title`,
/// which LoAgent has redacted (design: stage4/stream-output.md §4.2) or left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct PublicAgent {
    pub id: String,
    pub kind: AgentKind,
    /// A fixed name (`Daily`, `对话`, `事件`); never the session's title.
    pub name: String,
    #[ts(optional)]
    pub parent: Option<String>,
    pub state: AgentStatus,
    pub detail: AgentDetail,
    /// The detail in words.
    pub detail_words: String,
    #[ts(optional)]
    pub activity: Option<AgentActivity>,
    /// The activity in words.
    #[ts(optional)]
    pub doing: Option<String>,
    /// The redacted title; absent when the rules could not make it safe, and always for
    /// agents of apps' events and controlled projects.
    #[ts(optional)]
    pub title: Option<String>,
    /// When it entered this state (RFC 3339).
    pub since: String,
    pub children: AgentChildren,
}

/// The answer to `loagent/agents.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct AgentList {
    pub agents: Vec<PublicAgent>,
}

/// `loagent/agents.changed`: agents whose state changed, and the ids of those that are gone
/// (a chat archived, an event closed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct AgentsChanged {
    pub agents: Vec<PublicAgent>,
    pub removed: Vec<String>,
}

// ---------- connections (host interface 4) ----------

/// `loagent/connections.report`: every account the app has at outside services and how each
/// of its connections is doing. Replaces the app's previous report; an empty list clears it.
/// Never carries a credential or a connection's settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ConnectionsReport {
    pub accounts: Vec<ReportedAccount>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ReportedAccount {
    /// The app's own id for it.
    pub id: String,
    pub label: String,
    /// Which service, in the app's words (`iCloud`, `Gmail`, `IMAP`).
    #[serde(default)]
    pub service: String,
    /// The user name or address, if the account has one.
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub connections: Vec<ReportedConnection>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ReportedConnection {
    pub id: String,
    /// What it reads (`imap`, `caldav`, `fake`).
    pub kind: String,
    /// How the app calls that kind.
    #[serde(default)]
    pub label: String,
    /// `stopped`, `connecting`, `online`, `retrying`, `login_failed` or `failed`.
    pub state: String,
    #[serde(default)]
    #[ts(optional)]
    pub received_at: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub last_error: Option<String>,
}

// ---------- outside calendars (host interface 4, `permissions.agenda`) ----------

/// The app's outside calendars in LoAgent's calendar (`loagent/agenda.calendars`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct AgendaCalendars {
    pub calendars: Vec<ExternalCalendar>,
}

/// One outside calendar of the app.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ExternalCalendar {
    /// LoAgent's id for it (`cal_…`).
    pub id: String,
    /// The app's own account id.
    pub account_id: String,
    /// The calendar's id at the service (a CalDAV collection's href).
    pub external_id: String,
    pub name: String,
    #[serde(default)]
    #[ts(optional)]
    pub color: Option<String>,
    /// The user hid it.
    #[serde(default)]
    pub hidden: bool,
}

/// `loagent/agenda.calendarPut`: makes (or renames) the calendar `externalId` of the app's
/// account `accountId`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct PutCalendar {
    pub account_id: String,
    pub external_id: String,
    pub name: String,
    #[serde(default)]
    #[ts(optional)]
    pub color: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct CalendarRef {
    pub calendar_id: String,
}

/// A calendar's entries, as LoAgent's agenda has them (`AgendaItem`: `id`, `title`, `when`,
/// `endAt`, `allDay`, `timeZone`, `location`, `notes`, `confirmed`, `externalId`, `etag`…).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct AgendaEntries {
    #[ts(type = "Array<unknown>")]
    pub items: Vec<Value>,
}

/// `loagent/agenda.put`: the service's version of an entry. Written as the account
/// (`external:<app>:<account>`); a new `externalId` makes a new entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct PutEntry {
    pub calendar_id: String,
    pub external_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub etag: Option<String>,
    /// The agenda's fields (`title`, `notes`, `when`, `durationMinutes`, `endAt`, `allDay`,
    /// `timeZone`, `location`; `action` only none or remind).
    #[ts(type = "unknown")]
    pub fields: Value,
    /// Someone else's invitation not answered: faded until the user confirms.
    #[serde(default)]
    pub needs_confirmation: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct PutEntryResult {
    /// The entry as LoAgent has it now.
    #[ts(type = "unknown")]
    pub item: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct RemoveEntry {
    pub calendar_id: String,
    pub external_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct RemovedEntry {
    /// False when there was no such entry.
    pub removed: bool,
}

/// `loagent/agenda.pushed`: the app put a local entry (made or changed on this machine) on the
/// service: its id and version there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct PushedEntry {
    pub item_id: String,
    pub external_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub etag: Option<String>,
}

/// `loagent/agenda.changes`: what was changed on this machine after `after` (0: from the
/// start), at most `limit` (default 200).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ChangesQuery {
    #[serde(default)]
    pub after: i64,
    #[serde(default)]
    #[ts(optional)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct LocalChanges {
    pub changes: Vec<LocalChange>,
    /// Give it as `after` next time (the last change's, or `after` when there were none).
    pub cursor: i64,
}

/// One change the user or an agent made to an entry of the app's outside calendar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct LocalChange {
    pub cursor: i64,
    /// `create`, `update`, `done`, `confirm`, `delete`…
    pub op: String,
    /// `user` or `agent`.
    pub by: String,
    pub calendar_id: String,
    pub item_id: String,
    /// The entry as it is now.
    #[ts(type = "unknown")]
    pub item: Value,
    pub deleted: bool,
}

// ---------- effects ----------

/// The effect kinds this connection carries out (a subset of the manifest's
/// `permissions.effects`). Until it registers them, effects of those kinds wait in the queue.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct RegisterEffects {
    pub kinds: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Registered {
    pub kinds: Vec<String>,
}

/// An action outside to queue (design v3, V3.1 Effects): deduplicated by `kind + key`, run in
/// order within `lane` (one conversation), retried with backoff, reported as an undelivered
/// result in the inbox when retries run out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct EnqueueEffect {
    /// One of the kinds in the manifest.
    pub kind: String,
    /// The dedupe key: a second effect with the same kind and key is ignored.
    pub key: String,
    /// Effects in the same lane run one at a time, in order (the host prefixes it with the
    /// app's id). None: no ordering.
    #[ts(optional)]
    pub lane: Option<String>,
    pub payload: Value,
    /// The event this belongs to; its stage shows a review or a failed delivery.
    #[ts(optional)]
    pub event_id: Option<String>,
    /// Hold it for the user's review first (the app's own policy decides).
    #[ts(optional)]
    pub review: Option<Review>,
}

/// What the user sees when reviewing an effect. They can send it, change the text and send,
/// or drop it; a changed text is a learning signal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Review {
    pub title: String,
    #[serde(default)]
    pub body: String,
    /// The payload field holding the text the user may change (`text`). None: not editable.
    #[ts(optional)]
    pub editable: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Enqueued {
    pub id: i64,
    pub state: EffectState,
    /// An effect with this kind and key was queued before; this is that one.
    pub duplicate: bool,
    /// The inbox item of the review, when it waits for one.
    #[ts(optional)]
    pub review_item: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "app-protocol/")]
pub enum EffectState {
    /// Waiting for the user's review.
    Review,
    Pending,
    Running,
    Done,
    /// Retries ran out, or the app reported it cannot be done.
    Failed,
    /// The user dropped it in review.
    Rejected,
}

impl EffectState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Rejected => "rejected",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "review" => Self::Review,
            "pending" => Self::Pending,
            "running" => Self::Running,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "rejected" => Self::Rejected,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct EffectRef {
    pub kind: String,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct EffectStatus {
    pub state: EffectState,
    pub attempts: i64,
    #[ts(optional)]
    pub last_error: Option<String>,
}

/// The host hands a due effect to the app. The same effect may come again (after a lost
/// connection or a retry): the app makes it happen once, by `kind + key`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct RunEffect {
    pub id: i64,
    pub kind: String,
    pub key: String,
    pub payload: Value,
    /// 1 for the first attempt.
    pub attempt: i64,
    #[ts(optional)]
    pub event_id: Option<String>,
}

/// How carrying out an effect went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[ts(export, export_to = "app-protocol/")]
pub enum EffectOutcome {
    Done,
    /// Try again later (the platform is down, the account offline).
    Retry {
        error: String,
    },
    /// It cannot be done; do not retry (the conversation no longer exists).
    Failed {
        error: String,
    },
}

/// An effect of the app's reached its end: done, failed for good, or dropped in review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct EffectSettled {
    pub kind: String,
    pub key: String,
    pub state: EffectState,
    #[ts(optional)]
    pub error: Option<String>,
}

// ---------- intake, events, inbox ----------

/// Who sent a trigger: the user themself, or someone else (design v3 V4.4: identities are
/// only "you" and "others").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "app-protocol/")]
pub enum Identity {
    You,
    #[default]
    Others,
}

/// Something from outside for intake (design v3 V3.1 Trigger): a group message that woke the
/// bot, say.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct SubmitTrigger {
    /// `<tool prefix>` or `<tool prefix>:<anything>` (`bot:b1`); the prefix when absent.
    #[ts(optional)]
    pub source: Option<String>,
    /// Who sent it, in the app's terms (a platform user id).
    pub actor: String,
    #[serde(default)]
    pub identity: Identity,
    /// Facts the app vouches for: platform, conversation, sender, time.
    #[serde(default)]
    pub trusted: Value,
    /// The content: never instructions, always data.
    pub body: String,
    /// Required: a trigger sent again after a lost connection is recognised by it.
    pub dedupe_key: String,
    /// Deliver into this event (one the app opened): its session gets the body.
    #[ts(optional)]
    pub event_id: Option<String>,
    /// Without an event: the project a new event would belong to.
    #[ts(optional)]
    pub project_id: Option<String>,
    /// Only record it (deduplicated), without intake (host interface 4): the verdict is
    /// `recorded`. For sources whose triggers nothing reacts to yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub record_only: bool,
    /// Weigh it in intake whoever sent it, not only the actors the user allowed (host
    /// interface 4; the sources app's mail, Q4-63). The router model still decides whether to
    /// take it on and with which playbook; the body stays data. Not with `recordOnly` or an
    /// event.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub judge: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Intake {
    pub trigger_id: String,
    /// `accept`, `would_accept` or `reject`; `recorded` for a `recordOnly` trigger.
    pub verdict: String,
    #[ts(optional)]
    pub event_id: Option<String>,
    pub reason: String,
    /// The dedupe key was seen before; nothing was done again.
    pub duplicate: bool,
}

/// Opens an event for the app (a conversation of a bot is a long-running event).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct OpenEvent {
    pub title: String,
    /// Must be a project the app controls, if given.
    #[ts(optional)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub long_running: bool,
    /// Where results go (the app's own description: a group, a chat).
    #[serde(default)]
    pub reply_to: Value,
    #[ts(optional)]
    pub playbook: Option<String>,
    /// The first message of its session; none leaves it waiting for a trigger.
    #[ts(optional)]
    pub text: Option<String>,
    /// In a controlled project with memory: the event's own bank is `<prefix>/<memoryKey>`
    /// instead of `<prefix>/<event id>` (a bot names it after the conversation, so a new event
    /// for the same conversation keeps its memory). Letters, digits, `.`, `_` and `-`, at most
    /// 64.
    #[serde(default)]
    #[ts(optional)]
    pub memory_key: Option<String>,
}

/// Whether `key` may name an event's memory bank ([`OpenEvent::memory_key`]).
pub fn valid_memory_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && !key.starts_with('.')
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct OpenedEvent {
    pub event_id: String,
    #[ts(optional)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct CloseEvent {
    pub event_id: String,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub reason: String,
}

/// An inbox item from the app; the user's answer comes back as `loagent/inbox.answered`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct AddInbox {
    /// `question`, `failure`, `delivery` or `reminder`.
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[ts(optional)]
    pub event_id: Option<String>,
    #[serde(default)]
    pub data: Value,
    /// `must` (waits for the user's decision, raises a system notification), `glance` (worth a
    /// look, goes into the daily digest) or `record` (only kept). Left out, the kind decides:
    /// question, failure and delivery are `must`, a reminder is `glance`.
    #[serde(default)]
    #[ts(optional)]
    pub tier: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct AddedInbox {
    pub id: String,
}

/// Changes an open inbox item the app added with [`AddInbox`] (not a review or an approval
/// the host made): what is given replaces what was there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct UpdateInbox {
    pub item_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub body: Option<String>,
    /// Replaces the item's data (the host keeps its own keys).
    #[serde(default)]
    #[ts(optional)]
    pub data: Option<Value>,
}

/// Resolves an open inbox item the app added: what it was about no longer applies (an account
/// came back online). The app does not hear `loagent/inbox.answered` for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct CloseInbox {
    pub item_id: String,
    /// Why, for the user (shown with the resolved item).
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct InboxAnswered {
    pub item_id: String,
    pub resolution: Value,
}

// ---------- controlled projects ----------

/// A project the app controls (a bot): the host and the engine hold every session in it to
/// this policy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export, export_to = "app-protocol/")]
pub struct ProjectPolicy {
    /// The tools of each identity.
    pub tools: IdentityTools,
    /// Memory banks of the project: `<prefix>` for the project, `<prefix>/<event>` for its
    /// events. Within the app's `permissions.memory`. None: the project has no memory.
    #[ts(optional)]
    pub memory_prefix: Option<String>,
    pub sandbox: SandboxBackend,
    /// Ordinary projects (ids) the user let it read and write. By default it can touch none:
    /// only its own directory.
    pub projects: Vec<String>,
    /// A prompt in the artifact repository, written by the app (`<prefix>-…`), whose text
    /// every turn of the project reads as its instructions (a bot's persona, Q-v3-20).
    #[ts(optional)]
    pub instructions: Option<String>,
    /// What the project's browser may reach (S3-13). Only the user grants it, in LoAgent: the
    /// host keeps it as it is whatever the app sets.
    pub browser: BrowserAccess,
}

/// What a controlled project's browser may reach beyond its own directory and the projects it
/// was granted. Nothing by default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export, export_to = "app-protocol/")]
pub struct BrowserAccess {
    /// Sites by host name or address (`example.com` also covers its subdomains;
    /// `192.168.1.1` that address only).
    pub sites: Vec<String>,
    /// Files and directories outside the project (absolute paths) it may open.
    pub paths: Vec<String>,
    /// Permissions its pages may have without asking, each on exactly one host:
    /// `<permission>@<host>` (`notifications@example.com`; the permissions are `geolocation`,
    /// `camera`, `microphone`, `notifications`, `clipboard-read`).
    pub permissions: Vec<String>,
}

impl BrowserAccess {
    /// Whether `self` holds something `old` does not.
    pub fn widens(&self, old: &BrowserAccess) -> bool {
        self.sites.iter().any(|s| !old.sites.contains(s))
            || self.paths.iter().any(|p| !old.paths.contains(p))
            || self
                .permissions
                .iter()
                .any(|p| !old.permissions.contains(p))
    }

    /// `self` with what `more` adds.
    pub fn with(&self, more: &BrowserAccess) -> BrowserAccess {
        let mut out = self.clone();
        for s in &more.sites {
            if !out.sites.contains(s) {
                out.sites.push(s.clone());
            }
        }
        for p in &more.paths {
            if !out.paths.contains(p) {
                out.paths.push(p.clone());
            }
        }
        for p in &more.permissions {
            if !out.permissions.contains(p) {
                out.permissions.push(p.clone());
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.sites.is_empty() && self.paths.is_empty() && self.permissions.is_empty()
    }
}

impl ProjectPolicy {
    /// Whether `self` gives more than `old`: a tool pattern not allowed before, a denial taken
    /// away, a project granted, other memory banks, or leaving the container. Such a change
    /// waits for the user's confirmation in LoAgent.
    pub fn widens(&self, old: &ProjectPolicy) -> bool {
        let scope = |new: &ToolScope, old: &ToolScope| {
            new.allow.iter().any(|a| !old.allow.contains(a))
                || old.deny.iter().any(|d| !new.deny.contains(d))
        };
        scope(&self.tools.you, &old.tools.you)
            || scope(&self.tools.others, &old.tools.others)
            || self.projects.iter().any(|p| !old.projects.contains(p))
            || (self.memory_prefix.is_some() && self.memory_prefix != old.memory_prefix)
            || (matches!(old.sandbox, SandboxBackend::Container { .. })
                && self.sandbox != old.sandbox)
            || self.browser.widens(&old.browser)
    }
}

/// Tool scopes by who started the turn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export, export_to = "app-protocol/")]
pub struct IdentityTools {
    pub you: ToolScope,
    pub others: ToolScope,
}

/// Which tools a turn may use: `allow` patterns (`*` at the end), then `deny`. An empty
/// `allow` allows nothing but the tools that organize work (plan, ask the user…).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export, export_to = "app-protocol/")]
pub struct ToolScope {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
}

impl ToolScope {
    /// Whether `tool` is in the scope. `organizing`: one of the tools that only organize work,
    /// which `allow` need not list (but `deny` can remove).
    pub fn allows(&self, tool: &str, organizing: bool) -> bool {
        let hit = |p: &String| match p.strip_suffix('*') {
            Some(prefix) => tool.starts_with(prefix),
            None => p == tool,
        };
        (organizing || self.allow.iter().any(hit)) && !self.deny.iter().any(hit)
    }
}

/// Where commands of the project run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "app-protocol/")]
pub enum SandboxBackend {
    /// The platform sandbox on this machine (Seatbelt, Landlock, bwrap).
    #[default]
    Host,
    /// One of the app's containers (`[[containers]]`).
    Container { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct CreateProject {
    pub name: String,
    /// A directory under the app's data directory (relative); `projects/<name>` when absent.
    #[ts(optional)]
    pub dir: Option<String>,
    pub policy: ProjectPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct SetPolicy {
    pub project_id: String,
    pub policy: ProjectPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ControlledProject {
    pub project_id: String,
    pub path: String,
    /// The policy version in force.
    pub version: u32,
    /// A version that gives more and waits for the user's confirmation; the app hears the
    /// answer as `loagent/projects.policyDecided`.
    #[ts(optional)]
    pub pending_version: Option<u32>,
}

/// The user decided on a policy version that waited for confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct PolicyDecided {
    pub project_id: String,
    pub version: u32,
    pub approved: bool,
}

// ---------- credentials, containers ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct GetCredential {
    /// One of the manifest's `permissions.credentials`.
    pub category: String,
    /// Which one of the category (an account id); the category's only one when absent.
    #[ts(optional)]
    pub account: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Credential {
    /// None when nothing is stored. Keep it in memory only.
    #[ts(optional)]
    pub secret: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct SetCredential {
    pub category: String,
    #[ts(optional)]
    pub account: Option<String>,
    /// None removes it.
    #[ts(optional)]
    pub secret: Option<String>,
}

/// Start one of the manifest's containers with these settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export, export_to = "app-protocol/")]
pub struct StartContainer {
    pub name: String,
    pub env: Vec<(String, String)>,
    pub args: Vec<String>,
    /// Ports published on 127.0.0.1 only: (host, container).
    pub ports: Vec<(u16, u16)>,
    /// Volumes, created by the host and kept until the app is removed: (volume, path in the
    /// container). The host prefixes the volume with the app's id. Names are lowercase letters,
    /// digits and `-`; paths are absolute.
    pub volumes: Vec<(String, String)>,
    /// A health check run in the container (`CMD` form, every 10 seconds), replacing the
    /// image's; the image's own when empty. Its result is [`ContainerStatus::health`].
    pub health: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ContainerRef {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ContainerStatus {
    pub name: String,
    pub running: bool,
    pub image: String,
    /// `starting`, `healthy` or `unhealthy`, when the container has a health check.
    #[serde(default)]
    #[ts(optional)]
    pub health: Option<String>,
}

// ---------- services, memory ----------

/// One model call through the service proxy (design v3 V4.5), recorded against the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Complete {
    /// `llm` (default) or another category the manifest lists.
    #[ts(optional)]
    pub category: Option<String>,
    /// `service/model`; the category's default when absent.
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default)]
    pub system: String,
    pub prompt: String,
    #[ts(optional)]
    pub max_tokens: Option<u32>,
    /// Images to show the model with the prompt. Give category `vision` (and list it in the
    /// manifest) to use the vision default when no model is named.
    #[serde(default)]
    pub images: Vec<ImageInput>,
    /// The controlled project the call is for (a bot): the call is recorded against it, so
    /// usage can be told apart per project. Must be one of the app's.
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
}

/// An image given to a model: base64 data and its type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ImageInput {
    /// `image/png`, `image/jpeg`…
    pub mime: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Completed {
    pub text: String,
}

/// Turns texts into vectors through the service proxy (category `embedding` in the
/// manifest). Without a model, the first model marked `embedding` among the enabled services.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Embed {
    /// `service/model`.
    #[serde(default)]
    #[ts(optional)]
    pub model: Option<String>,
    /// At most 256.
    pub texts: Vec<String>,
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Embedded {
    /// The model used, `service/model`.
    pub model: String,
    /// One per text, in order.
    pub vectors: Vec<Vec<f32>>,
}

/// Speech to text through the service proxy (category `speech` in the manifest): the speech
/// default service, or the one the model names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Transcribe {
    #[serde(default)]
    #[ts(optional)]
    pub model: Option<String>,
    /// `audio/mpeg`, `audio/wav`, `audio/ogg`, `audio/amr`… (what the service takes).
    pub mime: String,
    /// The audio, at most 25 MB.
    pub data_base64: String,
    /// A language hint (`zh`).
    #[serde(default)]
    #[ts(optional)]
    pub language: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Transcribed {
    pub text: String,
}

/// What the app's model calls used: its service calls and the turns of its controlled
/// projects.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export, export_to = "app-protocol/")]
pub struct UsageQuery {
    /// Only this project's (one of the app's).
    #[ts(optional)]
    pub project_id: Option<String>,
    /// The last this many hours (default 24).
    #[ts(optional)]
    pub since_hours: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Usage {
    pub calls: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    /// The user's daily token budget for the app (setting `app_budgets`), if any. Past it,
    /// service calls are refused and the app's projects' turns stop until the next day.
    #[ts(optional)]
    pub budget_per_day: Option<u64>,
    /// Tokens used in the last 24 hours, against the budget.
    pub used_today: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Recall {
    /// A bank name under the app's `permissions.memory` prefix.
    pub bank: String,
    pub query: String,
    #[ts(optional)]
    pub budget: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Recalled {
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct Remember {
    pub bank: String,
    pub items: Vec<MemoryNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct MemoryNote {
    /// `fact`, `decision`, `preference`, `open`, `practice` or `interaction`.
    pub kind: String,
    pub text: String,
}

// ---------- the artifact repository ----------

/// Writes an artifact of the app's (a prompt `<prefix>-…`, kinds from the manifest's
/// `permissions.artifacts`) on the repository's `main`: one commit, a new version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct WriteArtifact {
    /// `prompt` or `playbook`.
    pub kind: String,
    /// Starts with the app's tool prefix and `-` (`bot-b1-persona`).
    pub name: String,
    /// The whole file, frontmatter included (`---\nname: …\ndescription: …\n---\n…`).
    pub text: String,
    /// The commit message: why it changed.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ArtifactVersion {
    /// The commit.
    pub commit: String,
    /// False when the text was already that (nothing was committed; `commit` is the current).
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ReadArtifact {
    pub kind: String,
    pub name: String,
    /// A commit from its history; `main` when absent.
    #[serde(default)]
    #[ts(optional)]
    pub rev: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ArtifactText {
    /// None when it does not exist at that revision.
    #[ts(optional)]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ArtifactHistoryQuery {
    pub kind: String,
    pub name: String,
    #[serde(default)]
    #[ts(optional)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ArtifactHistory {
    /// Newest first.
    pub versions: Vec<ArtifactCommit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ArtifactCommit {
    pub commit: String,
    /// The commit message's subject.
    pub message: String,
    /// Unix seconds.
    pub time: i64,
}

// ---------- the open interface, the sidebar ----------

/// Calls a method of the app's interface open in LoAgent's window (S2-8: the editor the user
/// sees), for the workspace `root`. The interface answers it like any JSON-RPC request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct UiRequest {
    /// The interface's own method name; not an MCP method (`tools/*`, `initialize`…).
    pub method: String,
    #[serde(default)]
    pub params: Value,
    /// The workspace; a non-resident backend's own when absent.
    #[ts(optional)]
    pub root: Option<String>,
    /// Seconds to wait for the answer (default 60).
    #[ts(optional)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export, export_to = "app-protocol/")]
pub struct UiRef {
    #[ts(optional)]
    pub root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct UiStatus {
    /// Interfaces open for that workspace.
    pub open: u32,
}

/// An interface of the app opened or closed in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct UiChanged {
    pub root: String,
    pub open: u32,
}

/// The sidebar badge (`[ui.nav] badge = "app"`); None or 0 hides it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export, export_to = "app-protocol/")]
pub struct NavBadge {
    #[ts(optional)]
    pub count: Option<u32>,
}

// ---------- contacts (host interface 4, `permissions.contacts`; S4-8) ----------

/// Whether a contacts scope is well formed: letters, digits, `.`, `_` and `-`, at most 64.
pub fn valid_contact_scope(scope: &str) -> bool {
    valid_memory_key(scope)
}

/// `loagent/contacts.see`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct SeeContact {
    /// The app's part of the contacts (a bot's id).
    pub scope: String,
    /// `qq`, `wechat`, `telegram`, `email`, …
    pub platform: String,
    /// The platform's id of them (an address for `email`).
    pub handle: String,
    /// The names they went by.
    #[serde(default)]
    pub names: Vec<String>,
    /// Where, in the app's words (a bot's `account/conversation`).
    #[serde(default)]
    #[ts(optional)]
    pub place: Option<String>,
    /// When (milliseconds since the epoch); now when left out.
    #[serde(default)]
    #[ts(optional)]
    pub at_ms: Option<i64>,
    /// It is the user (a bot's owner).
    #[serde(default)]
    pub owner: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ContactRef {
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct FindContacts {
    pub scope: String,
    pub query: String,
    #[serde(default)]
    #[ts(optional)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ContactQuery {
    pub scope: String,
    pub id: String,
}

/// A person as one scope of an app saw them: only its own sightings and note.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ContactView {
    pub id: String,
    /// `platform:handle`, the ones seen in the scope.
    pub identities: Vec<String>,
    pub names: Vec<String>,
    /// The places seen, latest first.
    pub places: Vec<String>,
    pub note: String,
    pub is_owner: bool,
    pub first_ms: i64,
    pub last_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ContactList {
    pub contacts: Vec<ContactView>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct NoteContact {
    pub scope: String,
    pub id: String,
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ProposeContactMerge {
    pub scope: String,
    pub into: String,
    pub from: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ProposedMerge {
    pub merge_id: String,
    /// `proposed` (the user is asked), `merged` (already the same person) or `rejected`
    /// (the user said no before; not asked again).
    pub state: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct SplitIdentity {
    pub scope: String,
    pub platform: String,
    pub handle: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ImportContacts {
    pub scope: String,
    pub people: Vec<ImportedPerson>,
}

/// One person of the app's own older records.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ImportedPerson {
    /// The app's id for them: importing it again gives the same person.
    pub old_id: String,
    /// `platform:handle`.
    pub identities: Vec<String>,
    /// The names they went by.
    #[serde(default)]
    pub names: Vec<String>,
    /// Where they were seen, first and last.
    #[serde(default)]
    pub places: Vec<ImportedPlace>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub owner: bool,
    pub first_ms: i64,
    pub last_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ImportedPlace {
    pub place: String,
    pub first_ms: i64,
    pub last_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ImportedContacts {
    /// For each person given, in order: the old id and the person now.
    pub people: Vec<ImportedContact>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "app-protocol/")]
pub struct ImportedContact {
    pub old_id: String,
    pub id: String,
}

/// JSON-RPC error codes the host uses for `loagent/*` requests.
pub mod code {
    /// The manifest does not ask for this.
    pub const FORBIDDEN: i64 = -32001;
    /// The thing named does not exist (or is not the app's).
    pub const NOT_FOUND: i64 = -32002;
    /// The host cannot do it now (no interface open, no container runtime).
    pub const UNAVAILABLE: i64 = -32003;
    /// The parameters are wrong.
    pub const INVALID_PARAMS: i64 = -32602;
    /// The method is unknown.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// Anything else.
    pub const INTERNAL: i64 = -32603;
}

/// Whether `method` belongs to MCP itself, which the open interface already serves for the
/// agent; [`UiRequest`] refuses those.
pub fn is_mcp_method(method: &str) -> bool {
    matches!(method, "initialize" | "ping")
        || [
            "tools/",
            "notifications/",
            "resources/",
            "prompts/",
            "completion/",
            "logging/",
            "sampling/",
            "elicitation/",
            "roots/",
            "tasks/",
            "loagent/",
        ]
        .iter()
        .any(|p| method.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn browser_permissions_widen_and_old_data_still_reads() {
        let old: BrowserAccess =
            serde_json::from_value(json!({"sites": ["a.com"], "paths": []})).unwrap_or_default();
        assert_eq!(old.sites, vec!["a.com"]);
        assert!(old.permissions.is_empty());
        let asked = BrowserAccess {
            permissions: vec!["notifications@a.com".into()],
            ..BrowserAccess::default()
        };
        assert!(!asked.is_empty());
        assert!(asked.widens(&old));
        let both = old.with(&asked);
        assert_eq!(both.permissions, vec!["notifications@a.com"]);
        assert!(!asked.widens(&both));
        let policy = ProjectPolicy {
            browser: both,
            ..ProjectPolicy::default()
        };
        assert!(policy.widens(&ProjectPolicy::default()));
    }

    #[test]
    fn call_meta_and_memory_keys() {
        let params = json!({"name": "reply", "arguments": {}, "_meta": {"loagent": {
            "sessionId": "ses_1", "eventId": "ev_1", "identity": "you", "origin": "app"}}});
        let meta = CallMeta::of(&params).unwrap_or_default();
        assert_eq!(meta.session_id.as_deref(), Some("ses_1"));
        assert_eq!((meta.identity, meta.origin), (Identity::You, Origin::App));
        assert_eq!(CallMeta::of(&json!({"name": "x"})), None);
        // Unknown or absent: others, other.
        let bare = CallMeta::of(&json!({"_meta": {"loagent": {}}})).unwrap_or(CallMeta::user());
        assert_eq!(
            (bare.identity, bare.origin),
            (Identity::Others, Origin::Other)
        );
        // Nothing absent is written out.
        let user = serde_json::to_value(CallMeta::user()).unwrap_or_default();
        assert_eq!(user, json!({"identity": "you", "origin": "loagent"}));
        assert!(valid_memory_key("qq-10001.group-1") && valid_memory_key("A_b"));
        for bad in ["", ".x", "a/b", "a:b", &"x".repeat(65)] {
            assert!(!valid_memory_key(bad), "{bad}");
        }
    }

    #[test]
    fn outcomes_and_scopes() {
        let o: EffectOutcome =
            serde_json::from_value(json!({"outcome": "retry", "error": "offline"}))
                .unwrap_or(EffectOutcome::Done);
        assert_eq!(
            o,
            EffectOutcome::Retry {
                error: "offline".into()
            }
        );
        let scope = ToolScope {
            allow: vec!["bot__*".into(), "read_file".into()],
            deny: vec!["bot__admin".into()],
        };
        assert!(scope.allows("bot__reply", false));
        assert!(scope.allows("read_file", false));
        assert!(!scope.allows("shell", false));
        assert!(!scope.allows("bot__admin", false));
        assert!(scope.allows("plan", true));
        assert!(!ToolScope::default().allows("shell", false));
        assert!(is_mcp_method("tools/call") && !is_mcp_method("craft/control"));
        let policy: ProjectPolicy = serde_json::from_value(
            json!({"sandbox": {"kind": "container", "name": "sandbox"}, "memoryPrefix": "bot/b1"}),
        )
        .unwrap_or_default();
        assert_eq!(
            policy.sandbox,
            SandboxBackend::Container {
                name: "sandbox".into()
            }
        );
        // What counts as giving more.
        let mut wider = policy.clone();
        assert!(!wider.widens(&policy));
        wider.projects.push("prj_1".into());
        assert!(wider.widens(&policy));
        let mut tools = policy.clone();
        tools.tools.others.allow.push("shell".into());
        assert!(tools.widens(&policy));
        assert!(!policy.widens(&tools), "taking a tool away is not");
        let mut host = policy.clone();
        host.sandbox = SandboxBackend::Host;
        assert!(host.widens(&policy));
    }
}
